//! Every output and input device, its volume and mute, and the default
//! devices, through CoreAudio's `AudioObject` API (plain C, linked from the
//! CoreAudio framework; no crate needed). Device list and default changes
//! arrive as property listeners; levels are re-read every second in-process
//! (a few microseconds, no helper processes). No per-app volume: macOS has
//! none without a virtual audio driver.
//!
//! Target ids: `out:<device UID>` and `in:<device UID>` (the UID survives
//! replugging and reboots), plus `out:default` / `in:default`.

use crate::{PlatformError, Result};
use core_foundation::string::CFStringRef;
use mira_proto::{AudioState, AudioStream};
use std::ffi::c_void;
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::watch;

pub(crate) type ObjectId = u32;
type OsStatus = i32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

const fn fourcc(s: &[u8; 4]) -> u32 {
    ((s[0] as u32) << 24) | ((s[1] as u32) << 16) | ((s[2] as u32) << 8) | s[3] as u32
}

const SYSTEM_OBJECT: ObjectId = 1;
const SCOPE_GLOBAL: u32 = fourcc(b"glob");
pub(crate) const SCOPE_INPUT: u32 = fourcc(b"inpt");
pub(crate) const SCOPE_OUTPUT: u32 = fourcc(b"outp");
const ELEMENT_MAIN: u32 = 0;
const DEVICES: u32 = fourcc(b"dev#");
const DEFAULT_OUTPUT: u32 = fourcc(b"dOut");
const DEFAULT_INPUT: u32 = fourcc(b"dIn ");
const DEFAULT_SYSTEM_OUTPUT: u32 = fourcc(b"sOut");
const NAME: u32 = fourcc(b"lnam");
const UID: u32 = fourcc(b"uid ");
const STREAMS: u32 = fourcc(b"stm#");
const VOLUME: u32 = fourcc(b"volm");
const MUTE: u32 = fourcc(b"mute");

type Listener = extern "C" fn(ObjectId, u32, *const Address, *mut c_void) -> OsStatus;

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectHasProperty(id: ObjectId, addr: *const Address) -> u8;
    fn AudioObjectIsPropertySettable(id: ObjectId, addr: *const Address, out: *mut u8) -> OsStatus;
    fn AudioObjectGetPropertyDataSize(id: ObjectId, addr: *const Address, qsize: u32, q: *const c_void, size: *mut u32) -> OsStatus;
    fn AudioObjectGetPropertyData(id: ObjectId, addr: *const Address, qsize: u32, q: *const c_void, size: *mut u32, out: *mut c_void) -> OsStatus;
    fn AudioObjectSetPropertyData(id: ObjectId, addr: *const Address, qsize: u32, q: *const c_void, size: u32, data: *const c_void) -> OsStatus;
    fn AudioObjectAddPropertyListener(id: ObjectId, addr: *const Address, f: Listener, client: *mut c_void) -> OsStatus;
}

fn addr(selector: u32, scope: u32, element: u32) -> Address {
    Address { selector, scope, element }
}

fn has(id: ObjectId, a: &Address) -> bool {
    // SAFETY: plain query with a valid address struct.
    unsafe { AudioObjectHasProperty(id, a) != 0 }
}

fn settable(id: ObjectId, a: &Address) -> bool {
    let mut out = 0u8;
    // SAFETY: valid pointers to locals.
    unsafe { AudioObjectIsPropertySettable(id, a, &mut out) == 0 && out != 0 }
}

/// A fixed-size property (u32, f32, an object id).
fn get<T: Copy + Default>(id: ObjectId, a: &Address) -> Option<T> {
    let mut v = T::default();
    let mut size = std::mem::size_of::<T>() as u32;
    // SAFETY: `v` is `size` bytes; CoreAudio writes at most that.
    let st = unsafe { AudioObjectGetPropertyData(id, a, 0, std::ptr::null(), &mut size, (&mut v as *mut T).cast()) };
    (st == 0).then_some(v)
}

fn set<T: Copy>(id: ObjectId, a: &Address, v: T) -> Result<()> {
    // SAFETY: `v` lives on the stack for the call and is `size_of::<T>()` bytes.
    let st = unsafe { AudioObjectSetPropertyData(id, a, 0, std::ptr::null(), std::mem::size_of::<T>() as u32, (&v as *const T).cast()) };
    if st == 0 { Ok(()) } else { Err(PlatformError::Other(format!("CoreAudio error {st}"))) }
}

fn string(id: ObjectId, a: &Address) -> Option<String> {
    let mut s: CFStringRef = std::ptr::null();
    let mut size = std::mem::size_of::<CFStringRef>() as u32;
    // SAFETY: the property is a CFStringRef we then own (create rule).
    let st = unsafe { AudioObjectGetPropertyData(id, a, 0, std::ptr::null(), &mut size, (&mut s as *mut CFStringRef).cast()) };
    if st != 0 {
        return None;
    }
    // SAFETY: an owned (possibly null) CFString.
    unsafe { super::cf::take_string(s) }
}

pub(crate) fn devices() -> Vec<ObjectId> {
    let a = addr(DEVICES, SCOPE_GLOBAL, ELEMENT_MAIN);
    let mut size = 0u32;
    // SAFETY: size query with valid pointers.
    if unsafe { AudioObjectGetPropertyDataSize(SYSTEM_OBJECT, &a, 0, std::ptr::null(), &mut size) } != 0 {
        return vec![];
    }
    let mut ids = vec![0 as ObjectId; size as usize / std::mem::size_of::<ObjectId>()];
    // SAFETY: the buffer holds `size` bytes.
    let st = unsafe { AudioObjectGetPropertyData(SYSTEM_OBJECT, &a, 0, std::ptr::null(), &mut size, ids.as_mut_ptr().cast()) };
    if st != 0 {
        return vec![];
    }
    ids.truncate(size as usize / std::mem::size_of::<ObjectId>());
    ids
}

/// Does the device have streams in this direction?
pub(crate) fn has_streams(id: ObjectId, scope: u32) -> bool {
    let a = addr(STREAMS, scope, ELEMENT_MAIN);
    let mut size = 0u32;
    // SAFETY: size query only.
    unsafe { AudioObjectGetPropertyDataSize(id, &a, 0, std::ptr::null(), &mut size) == 0 && size > 0 }
}

pub(crate) fn device_name(id: ObjectId) -> String {
    string(id, &addr(NAME, SCOPE_GLOBAL, ELEMENT_MAIN)).unwrap_or_else(|| format!("Device {id}"))
}

pub(crate) fn device_uid(id: ObjectId) -> Option<String> {
    string(id, &addr(UID, SCOPE_GLOBAL, ELEMENT_MAIN))
}

fn default_device(input: bool) -> Option<ObjectId> {
    let sel = if input { DEFAULT_INPUT } else { DEFAULT_OUTPUT };
    get::<ObjectId>(SYSTEM_OBJECT, &addr(sel, SCOPE_GLOBAL, ELEMENT_MAIN)).filter(|&d| d != 0)
}

/// The main element if it has a volume, else the first two channels
/// (many USB and Bluetooth devices only have per-channel controls).
fn volume_elements(id: ObjectId, scope: u32) -> Vec<u32> {
    if has(id, &addr(VOLUME, scope, ELEMENT_MAIN)) {
        return vec![ELEMENT_MAIN];
    }
    (1..=2).filter(|&e| has(id, &addr(VOLUME, scope, e))).collect()
}

fn volume(id: ObjectId, scope: u32) -> Option<f32> {
    let els = volume_elements(id, scope);
    let vals: Vec<f32> = els.iter().filter_map(|&e| get::<f32>(id, &addr(VOLUME, scope, e))).collect();
    (!vals.is_empty()).then(|| vals.iter().sum::<f32>() / vals.len() as f32)
}

fn set_volume(id: ObjectId, scope: u32, v: f32) -> Result<()> {
    let els = volume_elements(id, scope);
    if els.is_empty() {
        return Err(PlatformError::Other(format!("{} has no volume control", device_name(id))));
    }
    for e in els {
        set(id, &addr(VOLUME, scope, e), v.clamp(0.0, 1.0))?;
    }
    Ok(())
}

fn mute(id: ObjectId, scope: u32) -> Option<bool> {
    get::<u32>(id, &addr(MUTE, scope, ELEMENT_MAIN)).map(|m| m != 0)
}

fn can_mute(id: ObjectId, scope: u32) -> bool {
    let a = addr(MUTE, scope, ELEMENT_MAIN);
    has(id, &a) && settable(id, &a)
}

/// Every device in one direction.
fn list(scope: u32) -> Vec<AudioStream> {
    let input = scope == SCOPE_INPUT;
    let def = default_device(input);
    let prefix = if input { "in" } else { "out" };
    devices()
        .into_iter()
        .filter(|&d| has_streams(d, scope))
        .filter_map(|d| {
            let uid = device_uid(d)?;
            let vol = volume(d, scope);
            Some(AudioStream {
                id: format!("{prefix}:{uid}"),
                label: device_name(d),
                volume: vol.unwrap_or(1.0),
                mute: mute(d, scope).unwrap_or(false) || (input && vol == Some(0.0) && !can_mute(d, scope)),
                is_default: Some(d) == def,
            })
        })
        .collect()
}

fn read() -> AudioState {
    AudioState { outputs: list(SCOPE_OUTPUT), inputs: list(SCOPE_INPUT), apps: vec![] }
}

/// The device behind `out:…` / `in:…`, and its scope.
fn resolve(target: &str) -> Result<(ObjectId, u32)> {
    let (input, rest) = match target.split_once(':') {
        Some(("out", r)) => (false, r),
        Some(("in", r)) => (true, r),
        _ => return Err(PlatformError::Other(format!("{target}: per-app volume isn't available on macOS"))),
    };
    let scope = if input { SCOPE_INPUT } else { SCOPE_OUTPUT };
    if rest == "default" {
        return default_device(input).map(|d| (d, scope)).ok_or_else(|| PlatformError::Other("no default device".into()));
    }
    devices()
        .into_iter()
        .find(|&d| has_streams(d, scope) && device_uid(d).as_deref() == Some(rest))
        .map(|d| (d, scope))
        .ok_or_else(|| PlatformError::Other(format!("no audio device `{target}`")))
}

/// Wakes the reader thread (property listeners, Mira's own changes).
fn kick_tx() -> &'static Mutex<Option<SyncSender<()>>> {
    static TX: OnceLock<Mutex<Option<SyncSender<()>>>> = OnceLock::new();
    TX.get_or_init(|| Mutex::new(None))
}

fn kick() {
    if let Some(tx) = kick_tx().lock().unwrap().as_ref() {
        let _ = tx.try_send(());
    }
}

extern "C" fn on_change(_: ObjectId, _: u32, _: *const Address, _: *mut c_void) -> OsStatus {
    kick();
    0
}

pub struct CoreAudio {
    state: watch::Receiver<AudioState>,
}

impl CoreAudio {
    pub async fn start() -> Result<Self> {
        let first = tokio::task::spawn_blocking(read).await.map_err(PlatformError::other)?;
        if first.outputs.is_empty() && first.inputs.is_empty() {
            return Err(PlatformError::Other("CoreAudio reports no audio devices".into()));
        }
        let (tx, rx) = watch::channel(first);
        let (ktx, krx) = mpsc::sync_channel::<()>(1);
        *kick_tx().lock().unwrap() = Some(ktx);
        for sel in [DEVICES, DEFAULT_OUTPUT, DEFAULT_INPUT] {
            let a = addr(sel, SCOPE_GLOBAL, ELEMENT_MAIN);
            // SAFETY: a static callback with no client data.
            unsafe { AudioObjectAddPropertyListener(SYSTEM_OBJECT, &a, on_change, std::ptr::null_mut()) };
        }
        std::thread::Builder::new()
            .name("mira-coreaudio".into())
            .spawn(move || {
                while !tx.is_closed() {
                    // Levels have no cheap global event: re-read every second
                    // (in-process, microseconds); device changes come at once.
                    let _ = krx.recv_timeout(Duration::from_secs(1));
                    let st = read();
                    tx.send_if_modified(|c| {
                        let changed = *c != st;
                        *c = st;
                        changed
                    });
                }
            })
            .map_err(PlatformError::Io)?;
        Ok(Self { state: rx })
    }

    pub fn state(&self) -> watch::Receiver<AudioState> {
        self.state.clone()
    }

    pub async fn set_volume(&self, target: &str, volume: f32) -> Result<()> {
        let (d, scope) = resolve(target)?;
        set_volume(d, scope, volume)?;
        kick();
        Ok(())
    }

    pub async fn set_mute(&self, target: &str, want: Option<bool>) -> Result<()> {
        let (d, scope) = resolve(target)?;
        if can_mute(d, scope) {
            let m = want.unwrap_or(!mute(d, scope).unwrap_or(false));
            set(d, &addr(MUTE, scope, ELEMENT_MAIN), u32::from(m))?;
        } else {
            // Many built-in mics have no mute: drop the level instead (and
            // bring it back to 75% when unmuting).
            let cur = volume(d, scope).unwrap_or(0.0);
            let m = want.unwrap_or(cur > 0.0);
            set_volume(d, scope, if m { 0.0 } else { 0.75 })?;
        }
        kick();
        Ok(())
    }

    pub async fn set_default(&self, target: &str) -> Result<()> {
        let (d, scope) = resolve(target)?;
        let input = scope == SCOPE_INPUT;
        let sel = if input { DEFAULT_INPUT } else { DEFAULT_OUTPUT };
        set(SYSTEM_OBJECT, &addr(sel, SCOPE_GLOBAL, ELEMENT_MAIN), d)?;
        if !input {
            // Alerts follow the output, like the Sound settings do.
            let _ = set(SYSTEM_OBJECT, &addr(DEFAULT_SYSTEM_OUTPUT, SCOPE_GLOBAL, ELEMENT_MAIN), d);
        }
        kick();
        Ok(())
    }
}
