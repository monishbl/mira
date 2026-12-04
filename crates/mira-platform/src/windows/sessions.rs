//! The `audio::pulse` stream calls on Windows, answered from WASAPI audio
//! sessions in the same JSON shape `pactl -f json` gives, so the daemon's
//! ducking, sleep-timer fade and app routing run unchanged:
//!
//! - outputs (`sinks`): active render endpoints; `name` = endpoint id.
//! - playback streams (`sink-inputs`): audio sessions on every output
//!   (not Mira's own, not system sounds), `index` stable per session.
//! - recording streams (`source-outputs`): active sessions on inputs.
//! - volume: `ISimpleAudioVolume`.
//! - moving a stream: the per-app default output Windows 10 2004+ / 11
//!   keep (Settings → Sound → Volume mixer), set through the undocumented
//!   `IAudioPolicyConfig` that EarTrumpet uses. Where it isn't there the
//!   call says so.

use crate::{PlatformError, Result};
use ::windows::Win32::Media::Audio::*;
use ::windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use ::windows::core::{GUID, HRESULT, HSTRING, Interface};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;
use tokio::sync::watch;

/// The application name Mira's own streams report (as on Linux).
const OWN_APP: &str = "Mira Soundboard";

fn com() {
    // SAFETY: a second init on a thread is harmless.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

/// Stable small numbers for endpoint ids and sessions (the JSON's
/// `index`), for as long as the daemon runs.
static IDS: Mutex<Option<(HashMap<String, u32>, u32)>> = Mutex::new(None);

fn index_of(key: &str) -> u32 {
    let mut g = IDS.lock().unwrap_or_else(|e| e.into_inner());
    let (map, next) = g.get_or_insert_with(|| (HashMap::new(), 1));
    if let Some(i) = map.get(key) {
        return *i;
    }
    let i = *next;
    *next += 1;
    map.insert(key.to_string(), i);
    i
}

/// One session on one endpoint.
struct Session {
    key: String,
    endpoint: String,
    pid: u32,
    app: String,
    title: String,
    active: bool,
    vol: ISimpleAudioVolume,
}

fn sessions(flow: EDataFlow) -> Result<Vec<Session>> {
    com();
    let me = std::process::id();
    let mut out = Vec::new();
    // SAFETY: COM calls on this thread; everything is owned here.
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let coll = en.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        for i in 0..coll.GetCount()? {
            let dev = coll.Item(i)?;
            let Some(endpoint) = super::audio::take_pwstr(dev.GetId()?) else { continue };
            let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let list = mgr.GetSessionEnumerator()?;
            for j in 0..list.GetCount()? {
                let ctl = list.GetSession(j)?;
                let state = ctl.GetState()?;
                if state == AudioSessionStateExpired {
                    continue;
                }
                let ctl2: IAudioSessionControl2 = ctl.cast()?;
                if ctl2.IsSystemSoundsSession() == ::windows::Win32::Foundation::S_OK {
                    continue;
                }
                let pid = ctl2.GetProcessId().unwrap_or(0);
                let inst = ctl2.GetSessionInstanceIdentifier().ok().and_then(super::audio::take_pwstr).unwrap_or_default();
                let exe = super::audio::process_name(pid).unwrap_or_else(|| format!("pid {pid}"));
                let app = if pid == me { OWN_APP.to_string() } else { exe.clone() };
                let shown = ctl.GetDisplayName().ok().and_then(super::audio::take_pwstr).unwrap_or_default();
                // Resource strings ("@%SystemRoot%\…") aren't titles.
                let title = if shown.is_empty() || shown.starts_with('@') { exe } else { shown };
                out.push(Session {
                    key: format!("{endpoint}|{inst}"),
                    endpoint: endpoint.clone(),
                    pid,
                    app,
                    title,
                    active: state == AudioSessionStateActive,
                    vol: ctl.cast()?,
                });
            }
        }
    }
    Ok(out)
}

fn stream_json(s: &Session, endpoint_key: &str) -> Value {
    // SAFETY: plain COM getter.
    let v = unsafe { s.vol.GetMasterVolume() }.unwrap_or(1.0);
    let bin = s.app.to_lowercase();
    let mut o = json!({
        "index": index_of(&s.key),
        "volume": { "mono": { "value": (v * 65536.0).round() as u64 } },
        "properties": {
            "application.name": s.app,
            "application.process.binary": bin,
            "application.process.id": s.pid.to_string(),
            "media.name": s.title,
        },
    });
    o[endpoint_key] = json!(index_of(&s.endpoint));
    o
}

pub fn sink_inputs() -> Result<Vec<Value>> {
    Ok(sessions(eRender)?.iter().map(|s| stream_json(s, "sink")).collect())
}

/// Programs recording right now (inactive capture sessions are apps that
/// opened the mic once, not ones using it).
pub fn source_outputs() -> Result<Vec<Value>> {
    let me = std::process::id();
    Ok(sessions(eCapture)?.iter().filter(|s| s.active && s.pid != me).map(|s| stream_json(s, "source")).collect())
}

fn devices(flow: EDataFlow) -> Result<Vec<Value>> {
    com();
    Ok(super::pcm::endpoints(flow)?
        .into_iter()
        .map(|(id, name)| json!({ "index": index_of(&id), "name": id, "description": name }))
        .collect())
}

pub fn sinks() -> Result<Vec<Value>> {
    devices(eRender)
}

pub fn sources() -> Result<Vec<Value>> {
    devices(eCapture)
}

pub fn defaults() -> Result<(String, String)> {
    com();
    // SAFETY: COM calls on this thread.
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let id = |flow| en.GetDefaultAudioEndpoint(flow, eConsole).ok().and_then(|d| super::audio::take_pwstr(d.GetId().ok()?)).unwrap_or_default();
        Ok((id(eRender), id(eCapture)))
    }
}

fn find(index: u32) -> Result<Session> {
    sessions(eRender)?
        .into_iter()
        .find(|s| index_of(&s.key) == index)
        .ok_or_else(|| PlatformError::Other("that app stopped playing".into()))
}

pub fn set_stream_volume(index: u32, volume: f32) -> Result<()> {
    let s = find(index)?;
    // SAFETY: plain COM setter.
    unsafe { s.vol.SetMasterVolume(volume.clamp(0.0, 1.0), std::ptr::null())? };
    Ok(())
}

/// `sink`: an output's endpoint id, or "@DEFAULT_SINK@" to follow the
/// system default again.
pub fn move_stream(index: u32, sink: &str) -> Result<()> {
    let s = find(index)?;
    if s.pid == 0 {
        return Err(PlatformError::Other("system sounds can't be moved".into()));
    }
    let id = if sink == "@DEFAULT_SINK@" || sink == "default" { None } else { Some(sink) };
    set_app_output(s.pid, id)
}

// ---- IAudioPolicyConfig ------------------------------------------------------------

/// Windows 10 21H2+ / 11, then 1903–21H1.
const POLICY_IIDS: [GUID; 2] = [
    GUID::from_u128(0xab3d4648_e242_459f_b02f_541c70306324),
    GUID::from_u128(0x2a59116d_6c4f_45e0_a74f_707e3fef9258),
];
/// IUnknown (3) + IInspectable (3) + 19 methods Mira doesn't use.
const SLOT_SET_PERSISTED: usize = 25;
/// The render device interface class, as the policy wants device ids.
const DEVINTERFACE_AUDIO_RENDER: &str = "{e6327cad-dcec-4949-ae8a-991e976a79d2}";
const MMDEVAPI: &str = r"\\?\SWD#MMDEVAPI#";

/// `{0.0.0.00000000}.{guid}` → the full device interface path.
pub(crate) fn interface_path(endpoint: &str) -> String {
    if endpoint.starts_with(MMDEVAPI) {
        return endpoint.to_string();
    }
    format!("{MMDEVAPI}{endpoint}#{DEVINTERFACE_AUDIO_RENDER}")
}

type RoGetActivationFactory = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
type SetPersisted = unsafe extern "system" fn(*mut c_void, u32, EDataFlow, ERole, *mut c_void) -> HRESULT;

fn policy_factory() -> Result<*mut c_void> {
    use ::windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use ::windows::core::{s, w};
    // SAFETY: combase.dll's exported function with its documented signature;
    // the class name is a valid HSTRING for the call.
    unsafe {
        let lib = LoadLibraryW(w!("combase.dll"))?;
        let f = GetProcAddress(lib, s!("RoGetActivationFactory"))
            .ok_or(PlatformError::Unsupported("per-app outputs (no WinRT activation on this Windows)"))?;
        let get: RoGetActivationFactory = std::mem::transmute(f);
        let class = HSTRING::from("Windows.Media.Internal.AudioPolicyConfig");
        let raw_class: *mut c_void = std::mem::transmute_copy(&class);
        for iid in &POLICY_IIDS {
            let mut out: *mut c_void = std::ptr::null_mut();
            if get(raw_class, iid, &mut out).is_ok() && !out.is_null() {
                return Ok(out);
            }
        }
    }
    Err(PlatformError::Unsupported("per-app outputs (needs Windows 10 2004 or later)"))
}

/// Makes `pid` play to `endpoint` (None: the default again), for both the
/// console and multimedia roles, like Windows' own volume mixer.
pub fn set_app_output(pid: u32, endpoint: Option<&str>) -> Result<()> {
    com();
    let raw = policy_factory()?;
    // SAFETY: `raw` is an IAudioPolicyConfig (one of the IIDs above), owned
    // here and released through IUnknown at the end; slot 25 is
    // SetPersistedDefaultAudioEndpoint(pid, flow, role, HSTRING).
    unsafe {
        let owner = ::windows::core::IUnknown::from_raw(raw);
        let vtbl = *(raw as *const *const usize);
        let set: SetPersisted = std::mem::transmute(*vtbl.add(SLOT_SET_PERSISTED));
        let id = HSTRING::from(endpoint.map(interface_path).unwrap_or_default());
        let raw_id: *mut c_void = std::mem::transmute_copy(&id);
        for role in [eMultimedia, eConsole] {
            set(raw, pid, eRender, role, raw_id).ok().map_err(|e| PlatformError::Other(format!("Windows refused the move ({e})")))?;
        }
        drop(owner);
    }
    Ok(())
}

// ---- changes -------------------------------------------------------------------------

/// Bumped when playback sessions come, go or move. Polled every 2 s on one
/// thread, started the first time someone asks (WASAPI has a "session
/// created" event but no "gone" event short of one listener per session).
pub fn stream_changes() -> watch::Receiver<u64> {
    static TX: std::sync::OnceLock<watch::Sender<u64>> = std::sync::OnceLock::new();
    TX.get_or_init(|| {
        let tx = watch::Sender::new(0u64);
        let t = tx.clone();
        let _ = std::thread::Builder::new().name("mira-sessions".into()).spawn(move || {
            com();
            let mut last: Option<Vec<(String, String, bool)>> = None;
            loop {
                std::thread::sleep(std::time::Duration::from_secs(2));
                // Nobody listens: look less often.
                if t.receiver_count() == 0 {
                    continue;
                }
                let mut now: Vec<_> = sessions(eRender).unwrap_or_default().into_iter().map(|s| (s.key, s.endpoint, s.active)).collect();
                now.sort();
                if last.as_ref().is_some_and(|l| *l != now) {
                    t.send_modify(|n| *n += 1);
                }
                last = Some(now);
            }
        });
        tx
    })
    .subscribe()
}

#[cfg(test)]
mod tests {
    #[test]
    fn interface_paths() {
        assert_eq!(
            super::interface_path("{0.0.0.00000000}.{abc}"),
            r"\\?\SWD#MMDEVAPI#{0.0.0.00000000}.{abc}#{e6327cad-dcec-4949-ae8a-991e976a79d2}"
        );
    }
}
