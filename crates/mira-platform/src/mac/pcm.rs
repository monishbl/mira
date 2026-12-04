//! Plays s16le PCM into one output device through an AudioQueue (the
//! AudioToolbox framework converts the rate and format to the device's).
//! Used for the phone's mic: played into BlackHole's output, it comes out
//! of BlackHole's input, which Zoom, Discord, OBS… pick as a microphone.

use super::audio::{SCOPE_OUTPUT, device_name, device_uid, devices, has_streams};
use crate::pcm::Playback;
use crate::{PlatformError, Result};
use core_foundation::base::TCFType;
use core_foundation::string::{CFString, CFStringRef};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

#[repr(C)]
struct Asbd {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels_per_frame: u32,
    bits_per_channel: u32,
    reserved: u32,
}

#[repr(C)]
struct AqBuffer {
    capacity: u32,
    data: *mut c_void,
    size: u32,
    user: *mut c_void,
    packet_desc_capacity: u32,
    packet_descs: *mut c_void,
    packet_desc_count: u32,
}

type Queue = *mut c_void;
type OutputCallback = extern "C" fn(user: *mut c_void, q: Queue, buf: *mut AqBuffer);

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioQueueNewOutput(fmt: *const Asbd, cb: OutputCallback, user: *mut c_void, run_loop: *const c_void, mode: CFStringRef, flags: u32, out: *mut Queue) -> i32;
    fn AudioQueueAllocateBuffer(q: Queue, size: u32, out: *mut *mut AqBuffer) -> i32;
    fn AudioQueueEnqueueBuffer(q: Queue, buf: *mut AqBuffer, n: u32, descs: *const c_void) -> i32;
    fn AudioQueueSetProperty(q: Queue, id: u32, data: *const c_void, size: u32) -> i32;
    fn AudioQueueStart(q: Queue, at: *const c_void) -> i32;
    fn AudioQueueDispose(q: Queue, immediate: u8) -> i32;
}

const LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");
const CURRENT_DEVICE: u32 = u32::from_be_bytes(*b"aqcd");
const SIGNED_PACKED: u32 = (1 << 2) | (1 << 3);

/// Samples waiting to be played, shared with the queue's callback.
type Ring = Mutex<VecDeque<u8>>;

extern "C" fn fill(user: *mut c_void, q: Queue, buf: *mut AqBuffer) {
    // SAFETY: `user` is the `Arc<Ring>` kept alive until the queue is
    // disposed; `buf` is one of this queue's buffers.
    unsafe {
        let ring = &*(user as *const Ring);
        let b = &mut *buf;
        let out = std::slice::from_raw_parts_mut(b.data as *mut u8, b.capacity as usize);
        let mut r = ring.lock().unwrap();
        let n = r.len().min(out.len());
        for (o, s) in out.iter_mut().zip(r.drain(..n)) {
            *o = s;
        }
        out[n..].fill(0); // silence when the phone is late
        b.size = b.capacity;
        AudioQueueEnqueueBuffer(q, buf, 0, std::ptr::null());
    }
}

/// The output device whose name contains `hint`: (UID, name).
fn find_output(hint: &str) -> Result<(String, String)> {
    let want = hint.to_lowercase();
    let mut names = Vec::new();
    for d in devices().into_iter().filter(|&d| has_streams(d, SCOPE_OUTPUT)) {
        let name = device_name(d);
        if name.to_lowercase().contains(&want)
            && let Some(uid) = device_uid(d)
        {
            return Ok((uid, name));
        }
        names.push(name);
    }
    Err(PlatformError::Other(format!(
        "no output device matching “{hint}” (have: {}). Install BlackHole (brew install blackhole-2ch, or existential.audio/blackhole), then pick “BlackHole 2ch” as the microphone in your apps",
        names.join(", ")
    )))
}

pub fn play(hint: &str, rate: u32, channels: u16) -> Result<Playback> {
    let (uid, name) = find_output(hint)?;
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(64);
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();
    std::thread::Builder::new()
        .name("mira-pcm-out".into())
        .spawn(move || {
            let bytes_per_frame = 2 * channels as u32;
            let fmt = Asbd {
                sample_rate: rate as f64,
                format_id: LINEAR_PCM,
                format_flags: SIGNED_PACKED,
                bytes_per_packet: bytes_per_frame,
                frames_per_packet: 1,
                bytes_per_frame,
                channels_per_frame: channels as u32,
                bits_per_channel: 16,
                reserved: 0,
            };
            let ring: Arc<Ring> = Arc::new(Mutex::new(VecDeque::new()));
            let user = Arc::into_raw(ring.clone()) as *mut c_void;
            let mut q: Queue = std::ptr::null_mut();
            // SAFETY: valid format and out-pointer; callbacks run on the
            // queue's own thread (no run loop given).
            let st = unsafe { AudioQueueNewOutput(&fmt, fill, user, std::ptr::null(), std::ptr::null(), 0, &mut q) };
            if st != 0 {
                // SAFETY: give back the reference handed to the queue.
                unsafe { drop(Arc::from_raw(user as *const Ring)) };
                let _ = ready_tx.send(Err(PlatformError::Other(format!("AudioQueue error {st}"))));
                return;
            }
            let cf_uid = CFString::new(&uid);
            let uid_ref = cf_uid.as_concrete_TypeRef();
            // 20 ms buffers, three in flight (~60 ms of queue latency).
            let buf_bytes = (rate / 50) * bytes_per_frame;
            // SAFETY: the queue is valid; the property is a CFStringRef.
            let ok = unsafe {
                AudioQueueSetProperty(q, CURRENT_DEVICE, (&uid_ref as *const CFStringRef).cast(), std::mem::size_of::<CFStringRef>() as u32) == 0
                    && (0..3).all(|_| {
                        let mut b: *mut AqBuffer = std::ptr::null_mut();
                        if AudioQueueAllocateBuffer(q, buf_bytes, &mut b) != 0 {
                            return false;
                        }
                        fill(user, q, b);
                        true
                    })
                    && AudioQueueStart(q, std::ptr::null()) == 0
            };
            if !ok {
                // SAFETY: dispose, then release the callback's reference.
                unsafe {
                    AudioQueueDispose(q, 1);
                    drop(Arc::from_raw(user as *const Ring));
                }
                let _ = ready_tx.send(Err(PlatformError::Other("can't play into that device".into())));
                return;
            }
            let _ = ready_tx.send(Ok(()));
            // Keep at most ~200 ms queued: a late burst shouldn't become delay.
            let cap = (rate as usize / 5) * bytes_per_frame as usize;
            while let Ok(pcm) = rx.recv() {
                let mut r = ring.lock().unwrap();
                r.extend(pcm);
                let bpf = bytes_per_frame as usize;
                let extra = (r.len().saturating_sub(cap).div_ceil(bpf) * bpf).min(r.len());
                r.drain(..extra);
            }
            // SAFETY: stops the callbacks before their data goes away.
            unsafe {
                AudioQueueDispose(q, 1);
                drop(Arc::from_raw(user as *const Ring));
            }
        })
        .map_err(PlatformError::Io)?;
    ready_rx.recv().map_err(|_| PlatformError::Other("audio thread died".into()))??;
    Ok(Playback { tx: Some(tx), device: name, done: None, cut: Arc::new(std::sync::atomic::AtomicBool::new(false)) })
}
