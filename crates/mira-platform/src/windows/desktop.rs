//! See `crate::desktop`. Windows: the window list (alt-tab rules), window
//! placement, virtual desktops, monitors and display setups, screenshots.
//!
//! Coordinates are physical pixels: every call runs per-monitor DPI aware
//! on its own thread only ([`dpi`]), so nothing else in the process changes.
//! [`Monitor::scale`] is therefore always 1.0 here.
//!
//! Virtual desktops: Windows documents no API to list or switch them. The
//! list (and names) come from Explorer's registry keys, switching sends
//! Ctrl+Win+Left/Right, and `IVirtualDesktopManager` (documented) tells
//! which desktop a window is on. Moving a window to another desktop only
//! works for Mira's own windows (a documented limit of that interface).

use crate::desktop::{Monitor, MonitorSetup, Shot, Snap, Space, Win, WinOp};
use crate::{PlatformError, Result};
use std::cell::RefCell;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::watch;
use windows::Win32::Foundation::{HGLOBAL, HWND, LPARAM, POINTL, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory,
    WICBitmapEncoderNoCache,
};
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream, IPropertyBag2};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, STREAM_SEEK_CUR};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_LCONTROL, VK_LEFT, VK_LWIN, VK_RIGHT,
};
use windows::Win32::UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, GUID, HSTRING, PCWSTR};

// ---- helpers -------------------------------------------------------------------

/// Runs `f` per-monitor DPI aware (this thread only), so sizes and
/// positions are real pixels whatever the scaling.
fn dpi<T>(f: impl FnOnce() -> T) -> T {
    // SAFETY: thread-local setting, restored after.
    unsafe {
        let old = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let r = f();
        if !old.0.is_null() {
            SetThreadDpiAwarenessContext(old);
        }
        r
    }
}

/// COM on this thread (blocking-pool threads are reused: once each).
pub(crate) fn com() {
    thread_local!(static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    DONE.with(|d| {
        if !d.get() {
            // SAFETY: plain call; an STA already set up stays (still usable).
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            d.set(true);
        }
    });
}

fn vdm() -> Option<IVirtualDesktopManager> {
    com();
    thread_local!(static VDM: RefCell<Option<IVirtualDesktopManager>> = const { RefCell::new(None) });
    VDM.with(|v| {
        let mut v = v.borrow_mut();
        if v.is_none() {
            // SAFETY: documented shell object.
            *v = unsafe { CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_ALL) }.ok();
        }
        v.clone()
    })
}

fn hwnd_of(id: &str) -> Option<HWND> {
    let n = id.parse::<usize>().ok()?;
    let h = HWND(n as *mut _);
    // SAFETY: IsWindow accepts any value.
    unsafe { IsWindow(Some(h)) }.as_bool().then_some(h)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(b: &[u16]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf16_lossy(&b[..n])
}

/// The visible frame (without the invisible resize borders).
fn frame(h: HWND) -> RECT {
    let mut r = RECT::default();
    // SAFETY: out-pointers to locals of the right size.
    unsafe {
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32).is_err() {
            let _ = GetWindowRect(h, &mut r);
        }
    }
    r
}

fn cloaked(h: HWND) -> bool {
    let mut c = 0u32;
    // SAFETY: out-pointer to a u32.
    unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut c as *mut _ as *mut _, 4) }.is_ok() && c != 0
}

// ---- virtual desktops ----------------------------------------------------------

const VD_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops";

fn reg_get(key: &str, value: &str, kind: windows::Win32::System::Registry::REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    let (k, v) = (HSTRING::from(key), HSTRING::from(value));
    let mut len = 0u32;
    // SAFETY: size query, then a read into a buffer of that size.
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, &k, &v, kind, None, None, Some(&mut len)).is_err() || len == 0 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        if RegGetValueW(HKEY_CURRENT_USER, &k, &v, kind, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)).is_err() {
            return None;
        }
        buf.truncate(len as usize);
        Some(buf)
    }
}

fn reg_string(key: &str, value: &str) -> Option<String> {
    let b = reg_get(key, value, RRF_RT_REG_SZ)?;
    let w: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    Some(from_wide(&w)).filter(|s| !s.trim().is_empty())
}

fn guid_at(b: &[u8]) -> GUID {
    GUID::from_values(
        u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        u16::from_le_bytes([b[4], b[5]]),
        u16::from_le_bytes([b[6], b[7]]),
        [b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]],
    )
}

fn guid_str(g: &GUID) -> String {
    let d = g.data4;
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        g.data1, g.data2, g.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
    )
}

/// Explorer's desktops, in order, and the current one.
pub(crate) struct Desktops {
    pub ids: Vec<GUID>,
    pub names: Vec<String>,
    pub current: Option<usize>,
}

pub(crate) fn desktops() -> Desktops {
    let ids: Vec<GUID> = reg_get(VD_KEY, "VirtualDesktopIDs", RRF_RT_REG_BINARY)
        .map(|b| b.as_chunks::<16>().0.iter().map(|g| guid_at(g)).collect())
        .unwrap_or_default();
    // Windows 11 keeps the current one here; Windows 10 per session.
    let cur = reg_get(VD_KEY, "CurrentVirtualDesktop", RRF_RT_REG_BINARY).or_else(|| {
        let mut sid = 0u32;
        // SAFETY: out-pointer to a u32.
        unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut sid) }.ok()?;
        reg_get(&format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\SessionInfo\{sid}\VirtualDesktops"), "CurrentVirtualDesktop", RRF_RT_REG_BINARY)
    });
    let cur = cur.filter(|b| b.len() >= 16).map(|b| guid_at(&b));
    let names = ids
        .iter()
        .enumerate()
        .map(|(i, g)| reg_string(&format!(r"{VD_KEY}\Desktops\{}", guid_str(g)), "Name").unwrap_or_else(|| (i + 1).to_string()))
        .collect();
    let current = cur.and_then(|c| ids.iter().position(|g| *g == c)).or(if ids.is_empty() { None } else { Some(0) });
    Desktops { ids, names, current }
}

fn space_of(d: &Desktops, g: Option<GUID>) -> (String, i64) {
    if d.ids.is_empty() {
        return ("1".into(), 1);
    }
    let i = g.and_then(|g| d.ids.iter().position(|x| *x == g)).or(d.current).unwrap_or(0);
    (d.names[i].clone(), i as i64 + 1)
}

pub async fn spaces() -> Vec<Space> {
    tokio::task::spawn_blocking(|| {
        let d = desktops();
        let wins = windows();
        if d.ids.is_empty() {
            return vec![Space { id: "1".into(), name: "1".into(), active: true, windows: wins.iter().filter(|w| !w.minimized).count() as u32 }];
        }
        d.names
            .iter()
            .enumerate()
            .map(|(i, n)| Space {
                id: (i + 1).to_string(),
                name: n.clone(),
                active: d.current == Some(i),
                windows: wins.iter().filter(|w| w.space_id == i as i64 + 1).count() as u32,
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// Which desktop `target` means ("+1", "-1", a number from [`spaces`] or a
/// name), as an index.
fn resolve_space(d: &Desktops, target: &str) -> Result<usize> {
    let n = d.ids.len().max(1);
    let cur = d.current.unwrap_or(0);
    let t = target.trim();
    let i = match t {
        "+1" => (cur + 1).min(n - 1),
        "-1" => cur.saturating_sub(1),
        _ => match t.parse::<usize>() {
            Ok(k) if (1..=n).contains(&k) => k - 1,
            _ => d
                .names
                .iter()
                .position(|x| x.eq_ignore_ascii_case(t))
                .ok_or_else(|| PlatformError::Other(format!("no desktop `{t}`")))?,
        },
    };
    Ok(i)
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    let mut flags = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
    if matches!(vk, VK_LEFT | VK_RIGHT | VK_LWIN) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

/// Ctrl+Win+Left/Right: Windows' own "next / previous desktop".
fn step(right: bool) -> Result<()> {
    let arrow = if right { VK_RIGHT } else { VK_LEFT };
    let v = [key(VK_LCONTROL, false), key(VK_LWIN, false), key(arrow, false), key(arrow, true), key(VK_LWIN, true), key(VK_LCONTROL, true)];
    // SAFETY: a slice of initialised INPUTs.
    let n = unsafe { SendInput(&v, std::mem::size_of::<INPUT>() as i32) };
    if n as usize == v.len() { Ok(()) } else { Err(PlatformError::Other("Windows blocked the desktop switch keys (an elevated app is focused?)".into())) }
}

pub async fn switch_space(target: &str) -> Result<()> {
    let t = target.to_string();
    let (cur, want) = tokio::task::spawn_blocking(move || {
        let d = desktops();
        if d.ids.len() < 2 {
            return Err(PlatformError::Other("there's only one desktop (add one with Win+Ctrl+D)".into()));
        }
        Ok((d.current.unwrap_or(0), resolve_space(&d, &t)?))
    })
    .await
    .map_err(PlatformError::other)??;
    for i in 0..cur.abs_diff(want) {
        if i > 0 {
            // Each switch animates; keys sent mid-animation can be lost.
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        step(want > cur)?;
    }
    Ok(())
}

// ---- windows -------------------------------------------------------------------

/// Full path of a process's exe.
pub(crate) fn exe_path(pid: u32) -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    // SAFETY: handle closed below; buffer sized by len.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

fn pid_of(h: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: out-pointer to a u32.
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

/// Store apps run inside ApplicationFrameHost: the app is its child's process.
fn uwp_child_pid(h: HWND, host: u32) -> Option<u32> {
    unsafe extern "system" fn each(c: HWND, out: LPARAM) -> BOOL {
        // SAFETY: `out` points at the (host, found) pair below.
        unsafe {
            let out = &mut *(out.0 as *mut (u32, u32));
            let p = pid_of(c);
            if p != out.0 {
                out.1 = p;
                return BOOL(0);
            }
            BOOL(1)
        }
    }
    let mut st = (host, 0u32);
    // SAFETY: the callback only touches `st`, alive for the call.
    unsafe {
        let _ = EnumChildWindows(Some(h), Some(each), LPARAM(&mut st as *mut _ as isize));
    }
    (st.1 != 0).then_some(st.1)
}

/// Would Alt+Tab show it?
fn listed(h: HWND) -> bool {
    // SAFETY: plain queries on a window handle.
    unsafe {
        if !IsWindowVisible(h).as_bool() {
            return false;
        }
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        let app_window = ex & WS_EX_APPWINDOW.0 != 0;
        if ex & WS_EX_TOOLWINDOW.0 != 0 && !app_window {
            return false;
        }
        if !app_window && GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
            return false;
        }
        GetWindowTextLengthW(h) > 0
    }
}

fn monitor_handles() -> Vec<HMONITOR> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        // SAFETY: `out` is the Vec below.
        unsafe { (*(out.0 as *mut Vec<HMONITOR>)).push(m) };
        BOOL(1)
    }
    let mut v: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only pushes into `v`.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

pub fn windows() -> Vec<Win> {
    dpi(|| {
        let d = desktops();
        let vdm = vdm();
        let mons = monitor_handles();
        let mut hwnds: Vec<HWND> = Vec::new();
        unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL {
            // SAFETY: `out` is the Vec below.
            unsafe { (*(out.0 as *mut Vec<HWND>)).push(h) };
            BOOL(1)
        }
        // SAFETY: the callback only pushes into `hwnds`.
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut hwnds as *mut _ as isize));
        }
        // SAFETY: plain call.
        let fg = unsafe { GetForegroundWindow() };
        let cur = d.current.map(|i| d.ids[i]);
        let mut out: Vec<Win> = hwnds
            .into_iter()
            .filter(|&h| listed(h))
            .filter_map(|h| {
                // SAFETY: plain call on a window handle.
                let desk = vdm.as_ref().and_then(|v| unsafe { v.GetWindowDesktopId(h) }.ok()).filter(|g| *g != GUID::zeroed());
                // Cloaked: hidden by the shell. Windows on another desktop
                // are cloaked too, and still listed.
                if cloaked(h) && !(desk.is_some() && desk != cur) {
                    return None;
                }
                let mut pid = pid_of(h);
                let mut app = super::audio::process_name(pid).unwrap_or_default().to_lowercase();
                if app == "applicationframehost"
                    && let Some(p) = uwp_child_pid(h, pid)
                {
                    pid = p;
                    app = super::audio::process_name(p).unwrap_or(app).to_lowercase();
                }
                let mut buf = [0u16; 512];
                // SAFETY: buffer on the stack.
                let n = unsafe { GetWindowTextW(h, &mut buf) };
                let r = frame(h);
                // SAFETY: plain calls on a window handle.
                let (minimized, mon) = unsafe { (IsIconic(h).as_bool(), MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST)) };
                let (space, space_id) = space_of(&d, desk);
                Some(Win {
                    id: (h.0 as usize).to_string(),
                    app,
                    title: String::from_utf16_lossy(&buf[..n.max(0) as usize]),
                    space,
                    space_id,
                    focused: h == fg,
                    minimized,
                    floating: true,
                    pid,
                    at: (r.left, r.top),
                    size: (r.right - r.left, r.bottom - r.top),
                    monitor: mons.iter().position(|m| *m == mon).unwrap_or(0) as i64,
                })
            })
            .collect();
        // Z-order within a desktop; minimized last (like Linux).
        out.sort_by_key(|w| (w.minimized, w.space_id));
        out
    })
}

// ---- changes -------------------------------------------------------------------

static CHANGES: OnceLock<watch::Sender<u64>> = OnceLock::new();

const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
const EVENT_SYSTEM_MINIMIZESTART: u32 = 0x0016;
const EVENT_SYSTEM_MINIMIZEEND: u32 = 0x0017;
const EVENT_OBJECT_CREATE: u32 = 0x8000;
const EVENT_OBJECT_UNCLOAKED: u32 = 0x8018;
const WINEVENT_OUTOFCONTEXT: u32 = 0;
const WINEVENT_SKIPOWNPROCESS: u32 = 2;

unsafe extern "system" fn on_event(_: HWINEVENTHOOK, event: u32, h: HWND, obj: i32, child: i32, _: u32, _: u32) {
    if event >= EVENT_OBJECT_CREATE {
        // Only top-level windows themselves (not their controls or the caret).
        // SAFETY: plain call.
        if obj != 0 || child != 0 || h.is_invalid() || unsafe { GetAncestor(h, GA_ROOT) } != h {
            return;
        }
    }
    if let Some(tx) = CHANGES.get() {
        tx.send_modify(|n| *n = n.wrapping_add(1));
    }
}

pub async fn changes() -> Option<watch::Receiver<u64>> {
    if let Some(tx) = CHANGES.get() {
        return Some(tx.subscribe());
    }
    let tx = CHANGES.get_or_init(|| watch::channel(0).0);
    let rx = tx.subscribe();
    std::thread::Builder::new()
        .name("mira-winevents".into())
        .spawn(|| {
            // SAFETY: out-of-context hooks are called on this thread while it
            // pumps messages; they live as long as the thread.
            unsafe {
                let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
                SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_event), 0, 0, flags);
                SetWinEventHook(EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND, None, Some(on_event), 0, 0, flags);
                // Create, destroy, show, hide, move/resize, title, cloak.
                SetWinEventHook(EVENT_OBJECT_CREATE, EVENT_OBJECT_UNCLOAKED, None, Some(on_event), 0, 0, flags);
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        })
        .ok()?;
    Some(rx)
}

// ---- window ops ----------------------------------------------------------------

fn work_area(h: HWND) -> RECT {
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: correctly sized struct.
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi);
    }
    mi.rcWork
}

/// Puts the window's visible frame over a fraction of its monitor's work area.
fn place(h: HWND, (fx, fy, fw, fh): (f32, f32, f32, f32)) -> Result<()> {
    // SAFETY: plain calls on a window handle; out-pointers to locals.
    unsafe {
        if IsIconic(h).as_bool() || IsZoomed(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let wa = work_area(h);
        let (ww, wh) = ((wa.right - wa.left) as f32, (wa.bottom - wa.top) as f32);
        let x = wa.left + (fx.clamp(0.0, 1.0) * ww).round() as i32;
        let y = wa.top + (fy.clamp(0.0, 1.0) * wh).round() as i32;
        let w = (fw.clamp(0.05, 1.0) * ww).round() as i32;
        let hh = (fh.clamp(0.05, 1.0) * wh).round() as i32;
        // Windows 10/11 frames have invisible resize borders: aim the
        // visible part, not the window rect.
        let mut wr = RECT::default();
        let _ = GetWindowRect(h, &mut wr);
        let f = frame(h);
        let (l, t, r, b) = (f.left - wr.left, f.top - wr.top, wr.right - f.right, wr.bottom - f.bottom);
        SetWindowPos(h, None, x - l, y - t, w + l + r, hh + t + b, SWP_NOZORDER | SWP_NOACTIVATE)?;
    }
    Ok(())
}

fn op_blocking(id: Option<String>, op: WinOp) -> Result<()> {
    let h = match id {
        Some(i) => hwnd_of(&i).ok_or_else(|| PlatformError::Other("that window is gone".into()))?,
        None => {
            // SAFETY: plain call.
            let h = unsafe { GetForegroundWindow() };
            if h.is_invalid() {
                return Err(PlatformError::Other("no window is focused".into()));
            }
            h
        }
    };
    // SAFETY: plain calls on a live window handle.
    unsafe {
        match op {
            WinOp::Focus => {
                if !super::focus::focus_id(&(h.0 as usize).to_string()) {
                    return Err(PlatformError::Other("Windows refused to focus it".into()));
                }
            }
            WinOp::Close => PostMessageW(Some(h), WM_CLOSE, Default::default(), Default::default())?,
            WinOp::Minimize => {
                let _ = ShowWindow(h, SW_MINIMIZE);
            }
            WinOp::Snap(Snap::Maximize | Snap::Fullscreen) => {
                let _ = ShowWindow(h, if IsZoomed(h).as_bool() { SW_RESTORE } else { SW_MAXIMIZE });
            }
            WinOp::Snap(Snap::Tile) => {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            WinOp::Snap(Snap::Float) => place(h, Snap::Center.area().unwrap_or((0.15, 0.1, 0.7, 0.8)))?,
            WinOp::Snap(s) => place(h, s.area().unwrap_or((0.15, 0.1, 0.7, 0.8)))?,
            WinOp::Place { x, y, w, h: hh } => place(h, (x, y, w, hh))?,
            WinOp::ToSpace(t) => {
                let d = desktops();
                let i = resolve_space(&d, &t)?;
                let g = *d.ids.get(i).ok_or_else(|| PlatformError::Other("there's only one desktop".into()))?;
                let v = vdm().ok_or_else(|| PlatformError::Other("virtual desktops aren't available".into()))?;
                if v.MoveWindowToDesktop(h, &g).is_err() {
                    return Err(PlatformError::Unsupported(
                        "moving another app's window to a desktop (Windows only allows it for Mira's own windows; use Win+Tab)",
                    ));
                }
            }
        }
    }
    Ok(())
}

pub async fn window_op(id: Option<&str>, op: WinOp) -> Result<()> {
    let id = id.map(str::to_string);
    tokio::task::spawn_blocking(move || dpi(|| op_blocking(id, op))).await.map_err(PlatformError::other)?
}

// ---- monitors ------------------------------------------------------------------

fn current_mode(device: &[u16]) -> Option<DEVMODEW> {
    let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: NUL-terminated name, correctly sized struct.
    unsafe { EnumDisplaySettingsW(PCWSTR(device.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm) }.as_bool().then_some(dm)
}

/// Friendly monitor name ("DELL U2720Q") for an adapter output.
fn monitor_name(device: &[u16]) -> String {
    let mut dd = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
    // SAFETY: NUL-terminated name, correctly sized struct.
    if unsafe { EnumDisplayDevicesW(PCWSTR(device.as_ptr()), 0, &mut dd, 0) }.as_bool() { from_wide(&dd.DeviceString) } else { String::new() }
}

fn monitors_blocking() -> Vec<Monitor> {
    // SAFETY: plain call.
    let fg_mon = unsafe { MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY) };
    let mut out = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for (i, m) in monitor_handles().into_iter().enumerate() {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: MONITORINFOEXW starts with MONITORINFO; cbSize says which.
        if !unsafe { GetMonitorInfoW(m, &mut mi as *mut _ as *mut MONITORINFO) }.as_bool() {
            continue;
        }
        let (rc, wa) = (mi.monitorInfo.rcMonitor, mi.monitorInfo.rcWork);
        let dm = current_mode(&mi.szDevice);
        // SAFETY: display fields of the union, as EnumDisplaySettings filled them.
        let orient = dm.map(|d| unsafe { d.Anonymous1.Anonymous2.dmDisplayOrientation.0 } as u8).unwrap_or(0) % 4;
        let (mut w, mut h) = ((rc.right - rc.left) as u32, (rc.bottom - rc.top) as u32);
        if orient % 2 == 1 {
            // Native (unrotated) mode, like the other platforms report it.
            std::mem::swap(&mut w, &mut h);
        }
        let name = from_wide(&mi.szDevice);
        seen.push(name.clone());
        out.push(Monitor {
            id: i as i64,
            description: monitor_name(&mi.szDevice),
            name,
            width: w,
            height: h,
            refresh: dm.map(|d| d.dmDisplayFrequency as f32).unwrap_or(60.0),
            x: rc.left,
            y: rc.top,
            scale: 1.0,
            transform: orient,
            enabled: true,
            focused: m == fg_mon,
            reserved: [wa.left - rc.left, wa.top - rc.top, rc.right - wa.right, rc.bottom - wa.bottom],
        });
    }
    // Outputs with a monitor plugged in but turned off in Settings, so a
    // saved setup can turn them back on.
    for n in 0.. {
        let mut dd = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        // SAFETY: correctly sized struct.
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), n, &mut dd, 0) }.as_bool() {
            break;
        }
        let name = from_wide(&dd.DeviceName);
        if dd.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP != DISPLAY_DEVICE_STATE_FLAGS(0) || seen.contains(&name) {
            continue;
        }
        let desc = monitor_name(&dd.DeviceName);
        if desc.is_empty() {
            continue; // nothing connected
        }
        out.push(Monitor { id: out.len() as i64, name, description: desc, scale: 1.0, refresh: 60.0, enabled: false, ..Default::default() });
    }
    out
}

pub async fn monitors() -> Vec<Monitor> {
    tokio::task::spawn_blocking(|| dpi(monitors_blocking)).await.unwrap_or_default()
}

/// "2560x1440@144" → (2560, 1440, Some(144)).
pub(crate) fn parse_mode(s: &str) -> Option<(u32, u32, Option<u32>)> {
    let (res, hz) = match s.split_once('@') {
        Some((r, h)) => (r, Some(h.trim().parse::<f32>().ok()?.round() as u32)),
        None => (s, None),
    };
    let (w, h) = res.trim().split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?, hz))
}

/// "100x-200" → (100, -200).
pub(crate) fn parse_pos(s: &str) -> Option<(i32, i32)> {
    let (x, y) = s.trim().split_once('x')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// The largest mode an output offers (for "preferred").
fn best_mode(device: &[u16]) -> Option<(u32, u32, u32)> {
    let mut best: Option<(u32, u32, u32)> = None;
    for i in 0.. {
        let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
        // SAFETY: NUL-terminated name, correctly sized struct.
        if !unsafe { EnumDisplaySettingsW(PCWSTR(device.as_ptr()), ENUM_DISPLAY_SETTINGS_MODE(i), &mut dm) }.as_bool() {
            break;
        }
        let m = (dm.dmPelsWidth, dm.dmPelsHeight, dm.dmDisplayFrequency);
        if best.is_none_or(|b| (m.0 * m.1, m.2) > (b.0 * b.1, b.2)) {
            best = Some(m);
        }
    }
    best
}

fn apply_blocking(setup: &[MonitorSetup]) -> Result<()> {
    let now = monitors_blocking();
    let mut right_edge = now.iter().filter(|m| m.enabled).map(|m| m.x + if m.transform % 2 == 1 { m.height } else { m.width } as i32).max().unwrap_or(0);
    for s in setup {
        let dev = wide(&s.output);
        let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
        if s.disabled {
            dm.dmFields = DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT;
        } else {
            let (w, h, hz) = match parse_mode(&s.mode) {
                Some(m) => m,
                None if s.mode == "preferred" => {
                    let b = best_mode(&dev).ok_or_else(|| PlatformError::Other(format!("no modes for `{}`", s.output)))?;
                    (b.0, b.1, Some(b.2))
                }
                None => return Err(PlatformError::Other(format!("odd mode `{}` for `{}`", s.mode, s.output))),
            };
            let rot = s.transform % 4;
            let (pw, ph) = if rot % 2 == 1 { (h, w) } else { (w, h) };
            dm.dmPelsWidth = pw;
            dm.dmPelsHeight = ph;
            dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYORIENTATION | DM_POSITION;
            if let Some(hz) = hz {
                dm.dmDisplayFrequency = hz;
                dm.dmFields |= DM_DISPLAYFREQUENCY;
            }
            let (x, y) = match parse_pos(&s.position) {
                Some(p) => p,
                // "auto": keep it where it is, or to the right of the rest.
                None => match now.iter().find(|m| m.name == s.output && m.enabled) {
                    Some(m) => (m.x, m.y),
                    None => {
                        let p = (right_edge, 0);
                        right_edge += pw as i32;
                        p
                    }
                },
            };
            dm.Anonymous1.Anonymous2.dmPosition = POINTL { x, y };
            dm.Anonymous1.Anonymous2.dmDisplayOrientation = DEVMODE_DISPLAY_ORIENTATION(rot as u32);
        }
        // SAFETY: NUL-terminated name, initialised DEVMODEW.
        let r = unsafe { ChangeDisplaySettingsExW(PCWSTR(dev.as_ptr()), Some(&dm), None, CDS_UPDATEREGISTRY | CDS_NORESET, None) };
        if r != DISP_CHANGE_SUCCESSFUL {
            return Err(PlatformError::Other(format!("Windows refused the setting for `{}` (code {})", s.output, r.0)));
        }
    }
    // SAFETY: applies everything staged above.
    let r = unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) };
    if r == DISP_CHANGE_SUCCESSFUL { Ok(()) } else { Err(PlatformError::Other(format!("Windows couldn't apply the display setup (code {})", r.0))) }
}

pub async fn apply_monitors(setup: &[MonitorSetup]) -> Result<()> {
    let s = setup.to_vec();
    tokio::task::spawn_blocking(move || dpi(|| apply_blocking(&s))).await.map_err(PlatformError::other)?
}

// ---- screenshots & PNG ---------------------------------------------------------

/// Encodes top-down BGRA pixels as PNG with WIC.
pub(crate) fn png(w: u32, h: u32, bgra: &[u8]) -> Result<Vec<u8>> {
    com();
    // SAFETY: COM calls on objects created here; the HGLOBAL is read while locked.
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_ALL)?;
        let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
        let enc = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        let mut props: Option<IPropertyBag2> = None;
        enc.CreateNewFrame(&mut frame, &mut props)?;
        let frame = frame.ok_or_else(|| PlatformError::Other("PNG encoder gave no frame".into()))?;
        frame.Initialize(props.as_ref())?;
        frame.SetSize(w, h)?;
        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut fmt)?;
        if fmt != GUID_WICPixelFormat32bppBGRA {
            return Err(PlatformError::Other("PNG encoder wants another pixel format".into()));
        }
        frame.WritePixels(h, w * 4, bgra)?;
        frame.Commit()?;
        enc.Commit()?;
        let mut end = 0u64;
        stream.Seek(0, STREAM_SEEK_CUR, Some(&mut end))?;
        let hg = GetHGlobalFromStream(&stream)?;
        let p = GlobalLock(hg) as *const u8;
        if p.is_null() {
            return Err(PlatformError::Other("PNG buffer unavailable".into()));
        }
        let out = std::slice::from_raw_parts(p, end as usize).to_vec();
        let _ = GlobalUnlock(hg);
        Ok(out)
    }
}

/// BGRA pixels of a screen rectangle (alpha set opaque).
fn grab(x: i32, y: i32, w: i32, h: i32) -> Result<Vec<u8>> {
    if w <= 0 || h <= 0 {
        return Err(PlatformError::Other("nothing to capture".into()));
    }
    // SAFETY: GDI objects created here are released before returning.
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let ok = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY | CAPTUREBLT);
        SelectObject(mem, old);
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let lines = GetDIBits(mem, bmp, 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        ok?;
        if lines != h {
            return Err(PlatformError::Other("couldn't read the screen".into()));
        }
        for p in px.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
        Ok(px)
    }
}

fn shot_blocking(path: &std::path::Path, what: Shot) -> Result<()> {
    let (x, y, w, h) = match what {
        // SAFETY: plain metric queries.
        Shot::Screen => unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        },
        Shot::Window => {
            // SAFETY: plain call.
            let fg = unsafe { GetForegroundWindow() };
            if fg.is_invalid() {
                return Err(PlatformError::Other("no window is focused".into()));
            }
            let r = frame(fg);
            (r.left, r.top, r.right - r.left, r.bottom - r.top)
        }
        Shot::Area => {
            // Windows' own picker; it can't hand the picture back to us.
            let _ = open::that_detached("ms-screenclip:");
            return Err(PlatformError::Other(
                "Pick the area on the PC: the Snipping Tool copies it to the clipboard (and saves it to Pictures\\Screenshots if auto-save is on)".into(),
            ));
        }
    };
    let px = grab(x, y, w, h)?;
    let data = png(w as u32, h as u32, &px)?;
    std::fs::write(path, data)?;
    Ok(())
}

pub async fn screenshot(path: &std::path::Path, what: Shot) -> Result<()> {
    let p = path.to_path_buf();
    tokio::task::spawn_blocking(move || dpi(|| shot_blocking(&p, what))).await.map_err(PlatformError::other)?
}
