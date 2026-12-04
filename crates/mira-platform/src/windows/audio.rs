//! WASAPI: endpoint volume/mute for outputs and inputs, per-app session
//! volume on the default output. Polled on a COM thread (500 ms); commands
//! refresh right away.

use crate::{PlatformError, Result};
use ::windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use ::windows::Win32::Foundation::CloseHandle;
use ::windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use ::windows::Win32::Media::Audio::*;
use ::windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use ::windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use ::windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use ::windows::core::{Interface, PWSTR};
use mira_proto::{AudioState, AudioStream};
use std::sync::mpsc as std_mpsc;
use std::time::Duration;
use tokio::sync::{oneshot, watch};

enum Cmd {
    Volume(String, f32, oneshot::Sender<Result<()>>),
    Mute(String, Option<bool>, oneshot::Sender<Result<()>>),
    Default(String, oneshot::Sender<Result<()>>),
}

pub struct Wasapi {
    state: watch::Receiver<AudioState>,
    cmd: std_mpsc::Sender<Cmd>,
}

impl Wasapi {
    pub async fn start() -> Result<Self> {
        let (tx, rx) = watch::channel(AudioState::default());
        let (cmd_tx, cmd_rx) = std_mpsc::channel();
        let (ready_tx, ready_rx) = oneshot::channel();
        super::com_thread("mira-audio", move || run(tx, cmd_rx, ready_tx));
        ready_rx
            .await
            .map_err(|_| PlatformError::Other("audio thread died".into()))??;
        Ok(Self {
            state: rx,
            cmd: cmd_tx,
        })
    }

    pub fn state(&self) -> watch::Receiver<AudioState> {
        self.state.clone()
    }

    pub async fn set_volume(&self, target: &str, volume: f32) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        let _ = self
            .cmd
            .send(Cmd::Volume(target.into(), volume.min(1.0), tx));
        rx.await
            .map_err(|_| PlatformError::Other("audio thread died".into()))?
    }

    /// Makes `out:<id>` / `in:<id>` the default device (all roles).
    pub async fn set_default(&self, target: &str) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        let _ = self.cmd.send(Cmd::Default(target.into(), tx));
        rx.await
            .map_err(|_| PlatformError::Other("audio thread died".into()))?
    }

    pub async fn set_mute(&self, target: &str, mute: Option<bool>) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        let _ = self.cmd.send(Cmd::Mute(target.into(), mute, tx));
        rx.await
            .map_err(|_| PlatformError::Other("audio thread died".into()))?
    }
}

fn run(
    tx: watch::Sender<AudioState>,
    cmds: std_mpsc::Receiver<Cmd>,
    ready: oneshot::Sender<Result<()>>,
) {
    let en: IMMDeviceEnumerator =
        match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
            Ok(e) => e,
            Err(e) => {
                let _ = ready.send(Err(e.into()));
                return;
            }
        };
    let publish = |en: &IMMDeviceEnumerator| match read_state(en) {
        Ok(st) => {
            tx.send_if_modified(|cur| {
                let changed = *cur != st;
                *cur = st;
                changed
            });
        }
        Err(e) => tracing::debug!(%e, "audio refresh failed"),
    };
    publish(&en);
    let _ = ready.send(Ok(()));
    loop {
        match cmds.recv_timeout(Duration::from_millis(500)) {
            Ok(Cmd::Volume(t, v, reply)) => {
                let _ = reply.send(apply(&en, &t, Op::Volume(v)));
            }
            Ok(Cmd::Mute(t, m, reply)) => {
                let _ = reply.send(apply(&en, &t, Op::Mute(m)));
            }
            Ok(Cmd::Default(t, reply)) => {
                let _ = reply.send(match t.split_once(':') {
                    Some(("out" | "in", id)) => set_default_endpoint(id),
                    _ => Err(PlatformError::Other(format!("not a device: `{t}`"))),
                });
            }
            Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            Err(std_mpsc::RecvTimeoutError::Disconnected) => return,
        }
        publish(&en);
    }
}

/// Windows has no public call for "make this the default device"; every
/// switcher (SoundSwitch, EarTrumpet, AudioDeviceCmdlets) uses the
/// undocumented IPolicyConfig behind CPolicyConfigClient, stable since
/// Windows 7. SetDefaultEndpoint is its 11th method (vtable slot 13, after
/// IUnknown's three).
fn set_default_endpoint(id: &str) -> Result<()> {
    use ::windows::core::{GUID, HRESULT, IUnknown, PCWSTR};
    use std::ffi::c_void;
    const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID_POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    type SetDefault = unsafe extern "system" fn(*mut c_void, PCWSTR, ERole) -> HRESULT;
    let wide: Vec<u16> = id.encode_utf16().chain([0]).collect();
    unsafe {
        let unk: IUnknown = CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)?;
        let mut raw: *mut c_void = std::ptr::null_mut();
        unk.query(&IID_POLICY_CONFIG, &mut raw).ok()?;
        let policy = IUnknown::from_raw(raw); // released on drop
        let vtbl = *(raw as *const *const usize);
        let set: SetDefault = std::mem::transmute(*vtbl.add(13));
        for role in [eConsole, eMultimedia, eCommunications] {
            set(raw, PCWSTR(wide.as_ptr()), role).ok()?;
        }
        drop(policy);
    }
    Ok(())
}

enum Op {
    Volume(f32),
    Mute(Option<bool>),
}

fn apply(en: &IMMDeviceEnumerator, target: &str, op: Op) -> Result<()> {
    unsafe {
        let endpoint = |dev: IMMDevice| -> Result<()> {
            let ep: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None)?;
            match op {
                Op::Volume(v) => ep.SetMasterVolumeLevelScalar(v, std::ptr::null())?,
                Op::Mute(m) => {
                    let cur = ep.GetMute()?.as_bool();
                    ep.SetMute(m.unwrap_or(!cur), std::ptr::null())?
                }
            }
            Ok(())
        };
        match target {
            "out:default" => endpoint(en.GetDefaultAudioEndpoint(eRender, eConsole)?),
            "in:default" => endpoint(en.GetDefaultAudioEndpoint(eCapture, eConsole)?),
            t if t.starts_with("out:") || t.starts_with("in:") => {
                let id = t.split_once(':').unwrap().1;
                let wide: Vec<u16> = id.encode_utf16().chain([0]).collect();
                endpoint(en.GetDevice(::windows::core::PCWSTR(wide.as_ptr()))?)
            }
            t if t.starts_with("app:") => {
                let app = &t[4..];
                let mut found = false;
                for (name, vol) in sessions(en)? {
                    if name != app {
                        continue;
                    }
                    found = true;
                    match op {
                        Op::Volume(v) => vol.SetMasterVolume(v, std::ptr::null())?,
                        Op::Mute(m) => {
                            let cur = vol.GetMute()?.as_bool();
                            vol.SetMute(m.unwrap_or(!cur), std::ptr::null())?
                        }
                    }
                }
                if found {
                    Ok(())
                } else {
                    Err(PlatformError::Other(format!(
                        "no audio session for `{app}`"
                    )))
                }
            }
            other => Err(PlatformError::Other(format!(
                "unknown audio target `{other}`"
            ))),
        }
    }
}

fn read_state(en: &IMMDeviceEnumerator) -> Result<AudioState> {
    unsafe {
        let devices = |flow: EDataFlow, prefix: &str| -> Result<Vec<AudioStream>> {
            let default_id = en
                .GetDefaultAudioEndpoint(flow, eConsole)
                .ok()
                .and_then(|d| take_pwstr(d.GetId().ok()?));
            let coll = en.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
            let mut out = Vec::new();
            for i in 0..coll.GetCount()? {
                let dev = coll.Item(i)?;
                let Some(id) = take_pwstr(dev.GetId()?) else {
                    continue;
                };
                let label = dev
                    .OpenPropertyStore(STGM_READ)
                    .and_then(|s| s.GetValue(&PKEY_Device_FriendlyName))
                    .ok()
                    .and_then(|pv| take_pwstr(PropVariantToStringAlloc(&pv).ok()?))
                    .unwrap_or_else(|| id.clone());
                let ep: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None)?;
                out.push(AudioStream {
                    is_default: default_id.as_deref() == Some(id.as_str()),
                    id: format!("{prefix}:{id}"),
                    label,
                    volume: ep.GetMasterVolumeLevelScalar()?,
                    mute: ep.GetMute()?.as_bool(),
                });
            }
            Ok(out)
        };
        let outputs = devices(eRender, "out")?;
        let inputs = devices(eCapture, "in")?;

        let mut apps: Vec<AudioStream> = Vec::new();
        // No default output (no speakers plugged in, a headless box):
        // no app sessions, but the devices there are still count.
        for (name, vol) in sessions(en).unwrap_or_default() {
            if apps.iter().any(|a| a.label == name) {
                continue;
            }
            apps.push(AudioStream {
                id: format!("app:{name}"),
                label: name,
                volume: vol.GetMasterVolume()?,
                mute: vol.GetMute()?.as_bool(),
                is_default: false,
            });
        }
        Ok(AudioState {
            outputs,
            inputs,
            apps,
        })
    }
}

/// Active sessions on the default output: (app name, volume control).
unsafe fn sessions(en: &IMMDeviceEnumerator) -> Result<Vec<(String, ISimpleAudioVolume)>> {
    unsafe {
        let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let mgr: IAudioSessionManager2 = dev.Activate(CLSCTX_ALL, None)?;
        let list = mgr.GetSessionEnumerator()?;
        let mut out = Vec::new();
        for i in 0..list.GetCount()? {
            let ctl = list.GetSession(i)?;
            if ctl.GetState()? == AudioSessionStateExpired {
                continue;
            }
            let ctl2: IAudioSessionControl2 = ctl.cast()?;
            let pid = ctl2.GetProcessId().unwrap_or(0);
            let name = if pid == 0 {
                "System sounds".to_string()
            } else {
                process_name(pid).unwrap_or_else(|| format!("pid {pid}"))
            };
            out.push((name, ctl.cast::<ISimpleAudioVolume>()?));
        }
        Ok(out)
    }
}

pub(crate) fn process_name(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok =
            QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
                .is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        let file = path.rsplit('\\').next()?.to_string();
        Some(file.strip_suffix(".exe").unwrap_or(&file).to_string())
    }
}

/// Converts a COM-allocated string and frees it.
pub(crate) fn take_pwstr(p: PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    unsafe {
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}
