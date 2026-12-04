//! See `crate::vcam`. mirad's half of "Mira Phone Camera" on Windows 11:
//!
//! 1. `MFCreateVirtualCamera` (looked up at run time: Windows 10 lacks it,
//!    and a static import would stop mirad from starting there) registers
//!    a session-lifetime camera backed by `mira_vcam.dll`'s media source
//!    (crates/mira-vcam). It stays until mirad exits, like a v4l2loopback
//!    device, so apps keep it selected between phone sessions.
//! 2. The phone's H.264 (Annex B, one access unit per datagram, SPS/PPS
//!    before each keyframe) goes through Media Foundation's H.264 decoder
//!    MFT to NV12, is letterboxed into the source's fixed 1280x720 frame,
//!    and written into the shared section the source reads.
//!
//! The shared layout is `mira_vcam`'s (crates/mira-vcam/src/lib.rs),
//! repeated here: keep the two in step.

use crate::vcam::Status;
use crate::{PlatformError, Result};
use bytes::Bytes;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Memory::{FILE_MAP_READ, FILE_MAP_WRITE, MapViewOfFile, OpenFileMappingW};
use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::{GUID, HRESULT, Interface, PCWSTR, s, w};

// ---- shared layout (see mira_vcam) --------------------------------------------

pub const CLSID_STR: &str = "{5EF0CF6C-C484-469E-A12D-9C286D8797E6}";
const MAPPING: &str = "Global\\MiraPhoneCamera";
const WIDTH: usize = 1280;
const HEIGHT: usize = 720;
const MAGIC: u32 = u32::from_le_bytes(*b"MVC1");
const HEADER: usize = 64;
const OFF_MAGIC: usize = 0;
const OFF_WIDTH: usize = 4;
const OFF_HEIGHT: usize = 8;
const OFF_SEQ: usize = 16;
const OFF_TIME: usize = 24;
const FRAME: usize = WIDTH * HEIGHT * 3 / 2;
const SIZE: usize = HEADER + FRAME;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

// ---- availability --------------------------------------------------------------

type CreateVirtualCamera = unsafe extern "system" fn(
    MFVirtualCameraType,
    MFVirtualCameraLifetime,
    MFVirtualCameraAccess,
    PCWSTR,
    PCWSTR,
    *const GUID,
    u32,
    *mut *mut std::ffi::c_void,
) -> HRESULT;

fn create_fn() -> Option<CreateVirtualCamera> {
    // SAFETY: loading a system DLL and looking up a documented export whose
    // signature is the one above.
    unsafe {
        let lib = LoadLibraryW(w!("mfsensorgroup.dll")).ok()?;
        let f = GetProcAddress(lib, s!("MFCreateVirtualCamera"))?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateVirtualCamera>(f))
    }
}

/// Where the source DLL is registered (HKCR\CLSID\{…}\InprocServer32).
pub fn registered_dll() -> Option<String> {
    let key = wide(&format!("CLSID\\{CLSID_STR}\\InprocServer32"));
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: NUL-terminated key; the buffer and its size in bytes.
    let r = unsafe {
        RegGetValueW(HKEY_CLASSES_ROOT, PCWSTR(key.as_ptr()), PCWSTR::null(), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut len))
    };
    if r != ERROR_SUCCESS {
        return None;
    }
    let n = (len as usize / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..n])).filter(|s| !s.is_empty())
}

pub fn status() -> Status {
    if create_fn().is_none() {
        return Status::Unavailable("needs Windows 11 (MFCreateVirtualCamera is missing)".into());
    }
    match registered_dll() {
        Some(dll) if std::path::Path::new(&dll).is_file() => Status::Ready { dll },
        Some(dll) => Status::Unavailable(format!("the registered camera source {dll} is gone; reinstall Mira")),
        None => Status::NotRegistered,
    }
}

// ---- the camera thread ---------------------------------------------------------

enum Msg {
    Open { session: u64, width: u32, height: u32, fps: u32, reply: SyncSender<Result<()>> },
    Data { session: u64, data: Bytes },
    Close { session: u64 },
}

/// One COM thread for the process' life: it owns the virtual camera (an
/// MTA object that must outlive each phone session) and the decoder.
fn thread() -> &'static Mutex<SyncSender<Msg>> {
    static TX: OnceLock<Mutex<SyncSender<Msg>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = sync_channel(64);
        super::com_thread("mira-vcam", move || run(rx));
        Mutex::new(tx)
    })
}

static SESSION: AtomicU64 = AtomicU64::new(0);

pub struct Feed {
    session: u64,
    tx: SyncSender<Msg>,
}

impl Feed {
    /// Blocks until the camera exists (or can't).
    pub fn open(width: u32, height: u32, fps: u32) -> Result<Self> {
        if let Status::Unavailable(why) = status() {
            return Err(PlatformError::Other(why));
        }
        if status() == Status::NotRegistered {
            return Err(PlatformError::Other(format!(
                "the Mira camera source isn't installed. Run scripts\\build-windows.ps1 -Install (or, as administrator: \
                 regsvr32 \"%ProgramFiles%\\Mira\\mira_vcam.dll\"), then try again. CLSID {CLSID_STR}"
            )));
        }
        let session = SESSION.fetch_add(1, Ordering::Relaxed) + 1;
        let tx = thread().lock().unwrap_or_else(|e| e.into_inner()).clone();
        let (rtx, rrx) = sync_channel(1);
        tx.send(Msg::Open { session, width, height, fps, reply: rtx }).map_err(|_| PlatformError::Other("camera thread is gone".into()))?;
        rrx.recv_timeout(Duration::from_secs(15))
            .map_err(|_| PlatformError::Other("the virtual camera didn't start in time".into()))??;
        Ok(Self { session, tx })
    }

    /// Queues one datagram; dropped when the decoder is behind.
    pub fn push(&self, data: Bytes) {
        let _ = self.tx.try_send(Msg::Data { session: self.session, data });
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Close { session: self.session });
    }
}

fn run(rx: Receiver<Msg>) {
    // SAFETY: once per thread, before any MF call.
    if let Err(e) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) } {
        tracing::warn!(%e, "MFStartup");
    }
    let mut vcam: Option<IMFVirtualCamera> = None;
    let mut cur: Option<(u64, Decoder)> = None;
    let mut out = Shared::default();
    while let Ok(m) = rx.recv() {
        match m {
            Msg::Open { session, width, height, fps, reply } => {
                let r = (|| {
                    if vcam.is_none() {
                        vcam = Some(create_camera()?);
                    }
                    cur = Some((session, Decoder::new(width, height, fps)?));
                    Ok(())
                })();
                let _ = reply.send(r);
            }
            Msg::Data { session, data } => {
                let Some((g, dec)) = cur.as_mut() else { continue };
                if *g != session {
                    continue;
                }
                if let Err(e) = dec.feed(&data, &mut |f| out.write(f)) {
                    tracing::debug!(%e, "camera decode");
                }
            }
            Msg::Close { session } => {
                if cur.as_ref().is_some_and(|(g, _)| *g == session) {
                    cur = None;
                    // Apps now see the idle (black) picture once the last
                    // frame goes stale; the camera itself stays.
                }
            }
        }
    }
    if let Some(v) = vcam {
        // SAFETY: plain calls.
        unsafe {
            let _ = v.Remove();
        }
    }
}

fn create_camera() -> Result<IMFVirtualCamera> {
    let f = create_fn().ok_or(PlatformError::Unsupported("virtual cameras before Windows 11"))?;
    let name = wide(crate::vcam::NAME);
    let clsid = wide(CLSID_STR);
    let mut p = std::ptr::null_mut();
    // SAFETY: the documented signature; strings are NUL-terminated and
    // outlive the call; no categories (the defaults).
    let hr = unsafe {
        f(
            MFVirtualCameraType_SoftwareCameraSource,
            MFVirtualCameraLifetime_Session,
            MFVirtualCameraAccess_CurrentUser,
            PCWSTR(name.as_ptr()),
            PCWSTR(clsid.as_ptr()),
            std::ptr::null(),
            0,
            &mut p,
        )
    };
    hr.ok().map_err(|e| PlatformError::Other(format!("creating the virtual camera: {e}")))?;
    // SAFETY: on success `p` is an owned IMFVirtualCamera.
    let cam = unsafe { IMFVirtualCamera::from_raw(p) };
    // SAFETY: plain call; no callback.
    unsafe { cam.Start(None::<&IMFAsyncCallback>) }.map_err(|e| {
        PlatformError::Other(format!(
            "starting the virtual camera: {e} (is mira_vcam.dll registered, and somewhere the Frame Server can read, like %ProgramFiles%\\Mira?)"
        ))
    })?;
    tracing::info!("virtual camera '{}' registered for this session", crate::vcam::NAME);
    Ok(cam)
}

// ---- decoding -------------------------------------------------------------------

/// A decoded NV12 picture: planes, row pitch and the visible area.
struct Picture<'a> {
    y: &'a [u8],
    uv: &'a [u8],
    pitch: usize,
    /// Visible area: x, y, width, height (even).
    crop: (usize, usize, usize, usize),
}

struct Decoder {
    mft: IMFTransform,
    /// Coded size (rows of the Y plane in the buffer).
    size: (usize, usize),
    crop: (usize, usize, usize, usize),
    stride: usize,
    time: i64,
    period: i64,
}

impl Decoder {
    fn new(width: u32, height: u32, fps: u32) -> Result<Self> {
        let fps = fps.clamp(1, 120);
        // SAFETY: COM/MF calls on objects owned here.
        unsafe {
            let mft: IMFTransform = CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| PlatformError::Other(format!("no H.264 decoder (Media Feature Pack missing?): {e}")))?;
            if let Ok(a) = mft.GetAttributes() {
                let _ = a.SetUINT32(&CODECAPI_AVLowLatencyMode, 1);
            }
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, ((width as u64) << 32) | height as u64)?;
            t.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1)?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            mft.SetInputType(0, &t, 0)?;
            let mut d = Self {
                mft,
                size: (width as usize, height as usize),
                crop: (0, 0, width as usize, height as usize),
                stride: width as usize,
                time: 0,
                period: 10_000_000 / fps as i64,
            };
            d.pick_output()?;
            d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(d)
        }
    }

    /// Chooses NV12 output and reads its geometry (again after a stream change).
    fn pick_output(&mut self) -> Result<()> {
        // SAFETY: MF calls on objects owned here.
        unsafe {
            for i in 0.. {
                let Ok(t) = self.mft.GetOutputAvailableType(0, i) else {
                    return Err(PlatformError::Other("the H.264 decoder offers no NV12 output".into()));
                };
                if t.GetGUID(&MF_MT_SUBTYPE).ok() != Some(MFVideoFormat_NV12) {
                    continue;
                }
                self.mft.SetOutputType(0, &t, 0)?;
                let fs = t.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
                let (w, h) = ((fs >> 32) as usize, (fs & 0xffff_ffff) as usize);
                if w > 0 && h > 0 {
                    self.size = (w, h);
                }
                self.stride = t.GetUINT32(&MF_MT_DEFAULT_STRIDE).map_or(self.size.0, |s| (s as i32).unsigned_abs() as usize).max(self.size.0);
                let mut area = MFVideoArea::default();
                let mut got = 0u32;
                // SAFETY: MFVideoArea is plain old data; the slice covers exactly it.
                let bytes = std::slice::from_raw_parts_mut(std::ptr::addr_of_mut!(area).cast::<u8>(), std::mem::size_of::<MFVideoArea>());
                let have = t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, bytes, Some(&mut got)).is_ok()
                    && got as usize == std::mem::size_of::<MFVideoArea>();
                self.crop = if have && area.Area.cx > 0 && area.Area.cy > 0 {
                    let x = area.OffsetX.value.max(0) as usize & !1;
                    let y = area.OffsetY.value.max(0) as usize & !1;
                    (x, y, (area.Area.cx as usize).min(self.size.0 - x) & !1, (area.Area.cy as usize).min(self.size.1 - y) & !1)
                } else {
                    (0, 0, self.size.0 & !1, self.size.1 & !1)
                };
                return Ok(());
            }
            unreachable!()
        }
    }

    fn feed(&mut self, data: &[u8], out: &mut dyn FnMut(&Picture)) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        // SAFETY: MF calls; the buffer is written within its length.
        let sample = unsafe {
            let b = MFCreateMemoryBuffer(data.len() as u32)?;
            let mut p = std::ptr::null_mut();
            b.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            b.Unlock()?;
            b.SetCurrentLength(data.len() as u32)?;
            let s = MFCreateSample()?;
            s.AddBuffer(&b)?;
            s.SetSampleTime(self.time)?;
            s.SetSampleDuration(self.period)?;
            s
        };
        self.time += self.period;
        // SAFETY: plain call.
        match unsafe { self.mft.ProcessInput(0, &sample, 0) } {
            Err(e) if e.code() == MF_E_NOTACCEPTING => {
                self.drain(out)?;
                // SAFETY: plain call.
                unsafe { self.mft.ProcessInput(0, &sample, 0)? };
            }
            r => r?,
        }
        self.drain(out)
    }

    fn drain(&mut self, out: &mut dyn FnMut(&Picture)) -> Result<()> {
        for _ in 0..8 {
            // SAFETY: MF calls; the output struct's sample and events are
            // taken back out of their ManuallyDrop wrappers below.
            let (r, sample) = unsafe {
                let info = self.mft.GetOutputStreamInfo(0)?;
                let provides = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32) != 0;
                let mine = if provides {
                    None
                } else {
                    let s = MFCreateSample()?;
                    s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max((self.stride * self.size.1 * 3 / 2) as u32))?)?;
                    Some(s)
                };
                let mut buf = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: ManuallyDrop::new(mine),
                    dwStatus: 0,
                    pEvents: ManuallyDrop::new(None),
                }];
                let mut status = 0u32;
                let r = self.mft.ProcessOutput(0, &mut buf, &mut status);
                let sample = ManuallyDrop::take(&mut buf[0].pSample);
                drop(ManuallyDrop::take(&mut buf[0].pEvents));
                (r, sample)
            };
            match r {
                Ok(()) => {
                    if let Some(s) = sample {
                        self.deliver(&s, out)?;
                    }
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.pick_output()?,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    fn deliver(&self, s: &IMFSample, out: &mut dyn FnMut(&Picture)) -> Result<()> {
        let (_, h) = self.size;
        // SAFETY: the buffer stays locked while the slices built over it
        // are used; their lengths are what the lock reports.
        unsafe {
            let b = s.ConvertToContiguousBuffer()?;
            if let Ok(b2) = b.cast::<IMF2DBuffer>() {
                let (mut p, mut pitch) = (std::ptr::null_mut(), 0i32);
                b2.Lock2D(&mut p, &mut pitch)?;
                let pitch = pitch.unsigned_abs() as usize;
                if pitch > 0 && pitch >= self.size.0 {
                    let y = std::slice::from_raw_parts(p, pitch * h);
                    let uv = std::slice::from_raw_parts(p.add(pitch * h), pitch * h / 2);
                    out(&Picture { y, uv, pitch, crop: self.crop });
                }
                b2.Unlock2D()?;
            } else {
                let (mut p, mut len) = (std::ptr::null_mut(), 0u32);
                b.Lock(&mut p, None, Some(&mut len))?;
                let pitch = self.stride;
                if len as usize >= pitch * h * 3 / 2 {
                    let y = std::slice::from_raw_parts(p, pitch * h);
                    let uv = std::slice::from_raw_parts(p.add(pitch * h), pitch * h / 2);
                    out(&Picture { y, uv, pitch, crop: self.crop });
                }
                b.Unlock()?;
            }
        }
        Ok(())
    }
}

// ---- the shared frame -----------------------------------------------------------

#[derive(Default)]
struct Shared {
    view: Option<*mut u8>,
    tried: Option<Instant>,
    /// The section's there but can't be opened (said once).
    refused: bool,
    /// Scratch frame, built here and copied in under the seqlock.
    frame: Vec<u8>,
}

impl Shared {
    /// The section exists once an app has opened the camera (the source
    /// creates it); until then frames are dropped.
    fn view(&mut self) -> Option<*mut u8> {
        if self.view.is_none() && self.tried.is_none_or(|t| t.elapsed() >= Duration::from_millis(500)) {
            self.tried = Some(Instant::now());
            let name = wide(MAPPING);
            // Read and write only: the source's descriptor gives signed-in
            // users GRGW, so asking for all access (an unelevated mirad, the
            // normal case) is refused and no frame would reach the camera.
            let access = FILE_MAP_READ | FILE_MAP_WRITE;
            // SAFETY: NUL-terminated name; the handle stays open for the
            // process' life so the section outlives the source.
            unsafe {
                let opened = OpenFileMappingW(access.0, false, PCWSTR(name.as_ptr()));
                if let Err(e) = &opened
                    && e.code() != windows::Win32::Foundation::ERROR_FILE_NOT_FOUND.to_hresult()
                    && !std::mem::replace(&mut self.refused, true)
                {
                    tracing::warn!(%e, "can't open the camera's shared frame");
                }
                if let Ok(h) = opened {
                    let v = MapViewOfFile(h, access, 0, 0, SIZE);
                    if v.Value.is_null() {
                        let _ = windows::Win32::Foundation::CloseHandle(h);
                    } else {
                        let _: HANDLE = h; // kept open on purpose
                        let p = v.Value.cast::<u8>();
                        (p.add(OFF_MAGIC) as *mut u32).write_volatile(MAGIC);
                        (p.add(OFF_WIDTH) as *mut u32).write_volatile(WIDTH as u32);
                        (p.add(OFF_HEIGHT) as *mut u32).write_volatile(HEIGHT as u32);
                        self.view = Some(p);
                    }
                }
            }
        }
        self.view
    }

    fn write(&mut self, pic: &Picture) {
        let Some(v) = self.view() else { return };
        self.frame.resize(FRAME, 0);
        letterbox(pic, &mut self.frame);
        // SAFETY: the view is SIZE bytes; header fields at aligned offsets.
        unsafe {
            let seq = &*(v.add(OFF_SEQ) as *const AtomicU64);
            let time = &*(v.add(OFF_TIME) as *const AtomicU64);
            seq.fetch_add(1, Ordering::AcqRel);
            std::ptr::copy_nonoverlapping(self.frame.as_ptr(), v.add(HEADER), FRAME);
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
            time.store(now, Ordering::Release);
            seq.fetch_add(1, Ordering::AcqRel);
        }
    }
}

/// Scales `pic`'s visible area into a WIDTH x HEIGHT NV12 frame, keeping
/// its aspect (black bars), nearest neighbour.
fn letterbox(pic: &Picture, out: &mut [u8]) {
    let (cx, cy, cw, ch) = pic.crop;
    let (y_out, uv_out) = out.split_at_mut(WIDTH * HEIGHT);
    y_out.fill(16);
    uv_out.fill(128);
    if cw < 2 || ch < 2 {
        return;
    }
    let scale = (WIDTH as f64 / cw as f64).min(HEIGHT as f64 / ch as f64);
    let dw = (((cw as f64 * scale) as usize) & !1).clamp(2, WIDTH);
    let dh = (((ch as f64 * scale) as usize) & !1).clamp(2, HEIGHT);
    let (ox, oy) = (((WIDTH - dw) / 2) & !1, ((HEIGHT - dh) / 2) & !1);
    for y in 0..dh {
        let sy = cy + y * ch / dh;
        let src = &pic.y[sy * pic.pitch..];
        let dst = &mut y_out[(oy + y) * WIDTH + ox..][..dw];
        for (x, d) in dst.iter_mut().enumerate() {
            *d = src[cx + x * cw / dw];
        }
    }
    let (cw2, ch2, dw2, dh2) = (cw / 2, ch / 2, dw / 2, dh / 2);
    for y in 0..dh2 {
        let sy = cy / 2 + y * ch2 / dh2;
        let src = &pic.uv[sy * pic.pitch..];
        let row = &mut uv_out[(oy / 2 + y) * WIDTH + ox..][..dw];
        for x in 0..dw2 {
            let sx = (cx / 2 + x * cw2 / dw2) * 2;
            row[x * 2] = src[sx];
            row[x * 2 + 1] = src[sx + 1];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letterboxes_portrait() {
        // 4x8 portrait, Y = 200, UV = 60/70.
        let (w, h) = (4usize, 8usize);
        let y = vec![200u8; w * h];
        let uv: Vec<u8> = (0..w * h / 2).map(|i| if i % 2 == 0 { 60 } else { 70 }).collect();
        let pic = Picture { y: &y, uv: &uv, pitch: w, crop: (0, 0, w, h) };
        let mut out = vec![0u8; FRAME];
        letterbox(&pic, &mut out);
        // Bars left and right, picture in the middle.
        assert_eq!(out[HEIGHT / 2 * WIDTH], 16);
        assert_eq!(out[HEIGHT / 2 * WIDTH + WIDTH / 2], 200);
        let uv0 = WIDTH * HEIGHT + (HEIGHT / 4) * WIDTH + WIDTH / 2;
        assert_eq!((out[uv0 & !1], out[(uv0 & !1) + 1]), (60, 70));
    }
}
