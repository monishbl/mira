//! See `crate::power`.
//!
//! - Laptop panels: WMI (`root\WMI` `WmiMonitorBrightness` /
//!   `WmiMonitorBrightnessMethods.WmiSetBrightness`), 0..=100.
//! - External monitors: DDC/CI through dxva2 (`GetMonitorBrightness` /
//!   `SetMonitorBrightness` on the physical monitors), numbered from 1 in
//!   `EnumDisplayMonitors` order.
//! - Power profiles: Windows 11's power mode (the overlay schemes in
//!   powrprof, looked up at run time since they're undocumented), or the
//!   classic plans (High performance / Balanced / Power saver) where the
//!   overlays aren't there.
//! - Keep awake: a power request (display + system required) per hold.
//! - Lock, displays off/on and suspend.

use crate::presence;
use crate::{PlatformError, Result};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR, GetPhysicalMonitorsFromHMONITOR,
    PHYSICAL_MONITOR, SetMonitorBrightness,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Power::{
    POWER_REQUEST_TYPE, PowerClearRequest, PowerCreateRequest, PowerGetActiveScheme, PowerRequestDisplayRequired,
    PowerRequestSystemRequired, PowerSetActiveScheme, PowerSetRequest,
};
use windows::Win32::System::Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
    WBEM_GENERIC_FLAG_TYPE, WBEM_INFINITE, WbemLocator,
};
use windows::core::{BOOL, BSTR, GUID, PWSTR, s, w};

// ---- suspend, lock, displays ---------------------------------------------------

pub fn suspend() -> Result<()> {
    // SAFETY: plain call. Hibernate = false, force = false, wake events on.
    let ok = unsafe { windows::Win32::System::Power::SetSuspendState(false, false, false) };
    if ok { Ok(()) } else { Err(windows::core::Error::from_thread().into()) }
}

pub fn lock() -> Result<()> {
    // SAFETY: plain call.
    unsafe { windows::Win32::System::Shutdown::LockWorkStation()? };
    Ok(())
}

/// Turns every display off (`SC_MONITORPOWER` 2) or wakes them (a zero
/// mouse move: `SC_MONITORPOWER` -1 is ignored since Windows 8).
pub fn displays(on: bool) -> Result<()> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput};
    use windows::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, PostMessageW, SC_MONITORPOWER, WM_SYSCOMMAND};
    use windows::Win32::Foundation::WPARAM;
    // SAFETY: plain calls with values on the stack.
    unsafe {
        if on {
            let i = INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: MOUSEEVENTF_MOVE, ..Default::default() } } };
            SendInput(&[i], std::mem::size_of::<INPUT>() as i32);
        } else {
            PostMessageW(Some(HWND_BROADCAST), WM_SYSCOMMAND, WPARAM(SC_MONITORPOWER as usize), LPARAM(2))?;
        }
    }
    presence::recheck();
    Ok(())
}

// ---- WMI (laptop panels) -----------------------------------------------------

fn wmi() -> Result<IWbemServices> {
    // SAFETY: COM calls on this thread (initialised MTA here; a second init is harmless).
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let loc: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let svc = loc.ConnectServer(&BSTR::from("ROOT\\WMI"), &BSTR::new(), &BSTR::new(), &BSTR::new(), 0, &BSTR::new(), None)?;
        CoSetProxyBlanket(&svc, 10, 0, None, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE)?;
        Ok(svc)
    }
}

fn query(svc: &IWbemServices, q: &str) -> Result<Vec<IWbemClassObject>> {
    // SAFETY: COM calls; objects are owned by the returned Vec.
    unsafe {
        let e: IEnumWbemClassObject = svc.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(q),
            WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0),
            None,
        )?;
        let mut out = Vec::new();
        loop {
            let mut row = [None];
            let mut n = 0u32;
            let _ = e.Next(WBEM_INFINITE, &mut row, &mut n);
            match row[0].take() {
                Some(o) if n == 1 => out.push(o),
                _ => break,
            }
        }
        Ok(out)
    }
}

fn prop(o: &IWbemClassObject, name: &str) -> Option<VARIANT> {
    let mut v = VARIANT::default();
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: `name` is NUL-terminated and outlives the call.
    unsafe { o.Get(windows::core::PCWSTR(name.as_ptr()), 0, &mut v, None, None) }.ok()?;
    (!v.is_empty()).then_some(v)
}

fn panels_now() -> Vec<crate::power::Backlight> {
    let Ok(svc) = wmi() else { return Vec::new() };
    let Ok(rows) = query(&svc, "SELECT InstanceName, CurrentBrightness FROM WmiMonitorBrightness WHERE Active=TRUE") else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|o| {
            let name = BSTR::try_from(&prop(o, "InstanceName")?).ok()?.to_string();
            let value = u32::try_from(&prop(o, "CurrentBrightness")?).ok()?;
            Some(crate::power::Backlight { name, value, max: 100, kind: "raw".into() })
        })
        .collect()
}

/// Brightness reads go through WMI (tens of ms); slider drags ask often.
static PANELS: Mutex<Option<(Instant, Vec<crate::power::Backlight>)>> = Mutex::new(None);

pub fn backlights() -> Vec<crate::power::Backlight> {
    let mut c = PANELS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, v)) = c.as_ref()
        && at.elapsed() < Duration::from_secs(2)
    {
        return v.clone();
    }
    // WMI needs COM; run it on a scratch thread so the caller's apartment
    // (a tokio worker) is never changed.
    let v = std::thread::spawn(panels_now).join().unwrap_or_default();
    *c = Some((Instant::now(), v.clone()));
    v
}

fn set_panel(name: &str, value: u32) -> Result<()> {
    let svc = wmi()?;
    // SAFETY: COM calls on this thread; everything is owned here.
    unsafe {
        let mut class = None;
        svc.GetObject(&BSTR::from("WmiMonitorBrightnessMethods"), WBEM_GENERIC_FLAG_TYPE(0), None, Some(&mut class), None)?;
        let class = class.ok_or_else(|| PlatformError::Other("no WmiMonitorBrightnessMethods".into()))?;
        let mut sig = None;
        class.GetMethod(w!("WmiSetBrightness"), 0, &mut sig, std::ptr::null_mut())?;
        let params = sig.ok_or_else(|| PlatformError::Other("no WmiSetBrightness".into()))?.SpawnInstance(0)?;
        params.Put(w!("Timeout"), 0, &VARIANT::from(0i32), 0)?;
        params.Put(w!("Brightness"), 0, &VARIANT::from(value.min(100) as u8), 0)?;
        let path = format!("WmiMonitorBrightnessMethods.InstanceName=\"{}\"", name.replace('\\', "\\\\"));
        svc.ExecMethod(&BSTR::from(path), &BSTR::from("WmiSetBrightness"), WBEM_GENERIC_FLAG_TYPE(0), None, &params, None, None)?;
    }
    Ok(())
}

pub async fn set_backlight(name: &str, value: u32) -> Result<()> {
    let name = name.to_string();
    let r = tokio::task::spawn_blocking(move || set_panel(&name, value)).await.map_err(PlatformError::other)?;
    *PANELS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    r
}

/// Brightness keys and Settings change the panel without telling us; a
/// cheap 3 s poll that only wakes the daemon on a change.
pub fn backlight_watch() -> Option<tokio::sync::mpsc::Receiver<()>> {
    if backlights().is_empty() {
        return None;
    }
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    tokio::spawn(async move {
        let mut last = tokio::task::spawn_blocking(backlights).await.unwrap_or_default();
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            if tx.is_closed() {
                return;
            }
            let now = tokio::task::spawn_blocking(backlights).await.unwrap_or_default();
            if now != last {
                last = now;
                let _ = tx.try_send(());
            }
        }
    });
    Some(rx)
}

// ---- DDC/CI (external monitors) ----------------------------------------------

/// Every physical monitor, in display order. Destroyed by the caller.
fn physical_monitors() -> Vec<PHYSICAL_MONITOR> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        // SAFETY: `out` is the Vec passed below, alive for the enumeration.
        unsafe {
            let out = &mut *(out.0 as *mut Vec<PHYSICAL_MONITOR>);
            let mut n = 0u32;
            if GetNumberOfPhysicalMonitorsFromHMONITOR(m, &mut n).is_ok() && n > 0 {
                let mut v = vec![PHYSICAL_MONITOR::default(); n as usize];
                if GetPhysicalMonitorsFromHMONITOR(m, &mut v).is_ok() {
                    out.extend(v);
                }
            }
        }
        BOOL(1)
    }
    let mut out: Vec<PHYSICAL_MONITOR> = Vec::new();
    // SAFETY: the callback only touches `out`.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

fn with_monitor<T>(display: u32, f: impl FnOnce(HANDLE) -> Result<T>) -> Result<T> {
    let mons = physical_monitors();
    let r = match mons.get(display.wrapping_sub(1) as usize) {
        Some(m) => f(m.hPhysicalMonitor),
        None => Err(PlatformError::Other(format!("no monitor {display}"))),
    };
    // SAFETY: handles from GetPhysicalMonitorsFromHMONITOR.
    unsafe {
        let _ = DestroyPhysicalMonitors(&mons);
    }
    r
}

fn ddc_read(h: HANDLE) -> Result<(u32, u32)> {
    let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
    // SAFETY: valid handle; out-params on the stack.
    if unsafe { GetMonitorBrightness(h, &mut min, &mut cur, &mut max) } == 0 {
        return Err(PlatformError::Other("the monitor doesn't answer DDC/CI".into()));
    }
    Ok((cur.saturating_sub(min), max.saturating_sub(min).max(1)))
}

pub fn ddc_detect() -> Vec<crate::power::DdcDisplay> {
    let mons = physical_monitors();
    let out = mons
        .iter()
        .enumerate()
        .filter(|(_, m)| ddc_read(m.hPhysicalMonitor).is_ok())
        .map(|(i, m)| {
            // Packed struct: copy the field out before borrowing it.
            let desc = m.szPhysicalMonitorDescription;
            let n = desc.iter().position(|&c| c == 0).unwrap_or(desc.len());
            let model = String::from_utf16_lossy(&desc[..n]);
            crate::power::DdcDisplay { display: i as u32 + 1, model: if model.trim().is_empty() { "Monitor".into() } else { model }, ..Default::default() }
        })
        .collect();
    // SAFETY: handles from GetPhysicalMonitorsFromHMONITOR.
    unsafe {
        let _ = DestroyPhysicalMonitors(&mons);
    }
    out
}

pub fn ddc_get(display: u32) -> Result<(u32, u32)> {
    with_monitor(display, ddc_read)
}

pub fn ddc_set(display: u32, value: u32) -> Result<()> {
    with_monitor(display, |h| {
        let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
        // SAFETY: valid handle; out-params on the stack.
        unsafe {
            if GetMonitorBrightness(h, &mut min, &mut cur, &mut max) == 0 {
                return Err(PlatformError::Other("the monitor doesn't answer DDC/CI".into()));
            }
            if SetMonitorBrightness(h, (min + value).min(max)) == 0 {
                return Err(windows::core::Error::from_thread().into());
            }
        }
        Ok(())
    })
}

// ---- power profiles ----------------------------------------------------------

/// Windows 11 power mode overlays.
const OVERLAY_SAVER: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);
const OVERLAY_BALANCED: GUID = GUID::zeroed();
const OVERLAY_PERFORMANCE: GUID = GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);
/// Classic plans.
const PLAN_SAVER: GUID = GUID::from_u128(0xa1841308_3541_4fab_bc81_f71556f20b4a);
const PLAN_BALANCED: GUID = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
const PLAN_PERFORMANCE: GUID = GUID::from_u128(0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c);

type GetOverlay = unsafe extern "system" fn(*mut GUID) -> u32;
type SetOverlay = unsafe extern "system" fn(GUID) -> u32;

fn overlay_fns() -> Option<(GetOverlay, SetOverlay)> {
    // SAFETY: looking up exports of a system DLL; the signatures match
    // powrprof's (DWORD f(GUID*), DWORD f(GUID)).
    unsafe {
        let lib = LoadLibraryW(w!("powrprof.dll")).ok()?;
        let get = GetProcAddress(lib, s!("PowerGetEffectiveOverlayScheme"))?;
        let set = GetProcAddress(lib, s!("PowerSetActiveOverlayScheme"))?;
        type Proc = unsafe extern "system" fn() -> isize;
        Some((std::mem::transmute::<Proc, GetOverlay>(get), std::mem::transmute::<Proc, SetOverlay>(set)))
    }
}

fn active_plan() -> Option<GUID> {
    let mut p: *mut GUID = std::ptr::null_mut();
    // SAFETY: Windows allocates the GUID; freed with LocalFree.
    unsafe {
        if PowerGetActiveScheme(None, &mut p).0 != 0 || p.is_null() {
            return None;
        }
        let g = *p;
        let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(p as _)));
        Some(g)
    }
}

/// The overlays only apply on the Balanced plan.
fn uses_overlays() -> Option<(GetOverlay, SetOverlay)> {
    overlay_fns().filter(|_| active_plan() == Some(PLAN_BALANCED))
}

fn profile_now() -> Option<crate::power::Profiles> {
    let available = vec!["power-saver".to_string(), "balanced".into(), "performance".into()];
    let active = if let Some((get, _)) = uses_overlays() {
        let mut g = GUID::zeroed();
        // SAFETY: out-param on the stack.
        if unsafe { get(&mut g) } != 0 {
            return None;
        }
        match g {
            OVERLAY_SAVER => "power-saver",
            OVERLAY_PERFORMANCE => "performance",
            _ => "balanced",
        }
    } else {
        match active_plan()? {
            PLAN_SAVER => "power-saver",
            PLAN_PERFORMANCE => "performance",
            _ => "balanced",
        }
    };
    Some(crate::power::Profiles { active: active.into(), available })
}

pub fn power_profiles() -> Option<watch::Receiver<Option<crate::power::Profiles>>> {
    let first = profile_now()?;
    let (tx, rx) = watch::channel(Some(first));
    // No change event for the overlay; reading it is a cheap registry read.
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            if tx.is_closed() {
                return;
            }
            let now = tokio::task::spawn_blocking(profile_now).await.ok().flatten();
            tx.send_if_modified(|v| std::mem::replace(v, now.clone()) != now);
        }
    });
    Some(rx)
}

pub fn set_power_profile(name: &str) -> Result<()> {
    if let Some((_, set)) = uses_overlays() {
        let g = match name {
            "power-saver" => OVERLAY_SAVER,
            "performance" => OVERLAY_PERFORMANCE,
            "balanced" => OVERLAY_BALANCED,
            _ => return Err(PlatformError::Other(format!("unknown power profile {name}"))),
        };
        // SAFETY: GUID by value, as powrprof takes it.
        let e = unsafe { set(g) };
        return if e == 0 { Ok(()) } else { Err(PlatformError::Other(format!("setting the power mode failed ({e})"))) };
    }
    let g = match name {
        "power-saver" => PLAN_SAVER,
        "performance" => PLAN_PERFORMANCE,
        "balanced" => PLAN_BALANCED,
        _ => return Err(PlatformError::Other(format!("unknown power profile {name}"))),
    };
    // SAFETY: pointer to a GUID on the stack.
    let e = unsafe { PowerSetActiveScheme(None, Some(&g)) };
    if e.0 == 0 { Ok(()) } else { Err(PlatformError::Other(format!("this PC has no {name} power plan"))) }
}

/// Something held until dropped.
pub(crate) enum Held {
    /// The profile to go back to.
    Profile(String),
    Request(HANDLE, Vec<POWER_REQUEST_TYPE>),
}

// SAFETY: a power request handle can be cleared and closed from any thread.
unsafe impl Send for Held {}
unsafe impl Sync for Held {}

impl Drop for Held {
    fn drop(&mut self) {
        match self {
            Held::Profile(before) => {
                let _ = set_power_profile(before);
            }
            Held::Request(h, kinds) => {
                // SAFETY: our own request handle.
                unsafe {
                    for k in kinds.iter() {
                        let _ = PowerClearRequest(*h, *k);
                    }
                    let _ = CloseHandle(*h);
                }
            }
        }
    }
}

pub fn hold_profile(name: &str) -> Result<Held> {
    let before = profile_now().map(|p| p.active).unwrap_or_else(|| "balanced".into());
    set_power_profile(name)?;
    Ok(Held::Profile(before))
}

pub fn keep_awake(reason: &str) -> Result<Held> {
    let mut text: Vec<u16> = reason.encode_utf16().chain([0]).collect();
    let ctx = REASON_CONTEXT {
        Version: 0, // POWER_REQUEST_CONTEXT_VERSION
        Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
        Reason: REASON_CONTEXT_0 { SimpleReasonString: PWSTR(text.as_mut_ptr()) },
    };
    let kinds = vec![PowerRequestDisplayRequired, PowerRequestSystemRequired];
    // SAFETY: `ctx` and `text` outlive the call (Windows copies the string).
    unsafe {
        let h = PowerCreateRequest(&ctx)?;
        for k in &kinds {
            if let Err(e) = PowerSetRequest(h, *k) {
                let _ = CloseHandle(h);
                return Err(e.into());
            }
        }
        Ok(Held::Request(h, kinds))
    }
}
