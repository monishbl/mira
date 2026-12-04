//! See `crate::presence`.
//!
//! - Displays off: `RegisterPowerSettingNotification(GUID_CONSOLE_DISPLAY_STATE)`
//!   (0 = off, 1 = on, 2 = dimmed, which counts as on).
//! - Suspend: `WM_POWERBROADCAST` / `PBT_APMSUSPEND`, held about a second
//!   (Windows waits for the window procedure, up to ~2 s) so phones hear
//!   "sleeping" before the network goes; `PBT_APMRESUME*` clears it.
//! - Lock: `WTSRegisterSessionNotification` (`WTS_SESSION_LOCK/UNLOCK`),
//!   with the input-desktop check as a backstop.
//! - Input idle: `GetLastInputInfo`, polled every 5 s (its tick only moves
//!   on input, so the time since it last moved is the idle time).
//!
//! The events come to a hidden top-level window on its own thread
//! (message-only windows don't get the suspend broadcast).

use crate::presence::Signals;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, watch};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{POWERBROADCAST_SETTING, RegisterPowerSettingNotification};
use windows::Win32::System::RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification};
use windows::Win32::System::StationsAndDesktops::{CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_SWITCHDESKTOP, OpenInputDesktop};
use windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, PBT_APMRESUMEAUTOMATIC,
    PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE, RegisterClassW, TranslateMessage, WINDOW_EX_STYLE, WM_POWERBROADCAST,
    WM_WTSSESSION_CHANGE, WNDCLASSW, WS_OVERLAPPED, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};
use windows::core::w;

/// What the event window has seen.
struct Shared {
    /// 0 = off, 1 = on, 2 = dimmed (GUID_CONSOLE_DISPLAY_STATE).
    display: AtomicU8,
    sleeping: AtomicBool,
    /// From session events; None-like until the first one (see `locked`).
    locked: AtomicBool,
    wake: Notify,
}

static SHARED: OnceLock<Shared> = OnceLock::new();

fn shared() -> &'static Shared {
    SHARED.get_or_init(|| Shared {
        display: AtomicU8::new(1),
        sleeping: AtomicBool::new(false),
        locked: AtomicBool::new(false),
        wake: Notify::new(),
    })
}

fn last_input_tick() -> Option<u32> {
    let mut i = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: a correctly sized struct on the stack.
    unsafe { GetLastInputInfo(&mut i) }.as_bool().then_some(i.dwTime)
}

/// The input desktop is Winlogon's while the lock screen shows, and a user
/// process can't open it.
fn input_desktop_locked() -> bool {
    // SAFETY: plain calls; the handle is closed right away.
    unsafe {
        match OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_SWITCHDESKTOP) {
            Ok(h) => {
                let _ = CloseDesktop(h);
                false
            }
            Err(_) => true,
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let sh = shared();
    match msg {
        WM_POWERBROADCAST => {
            match wp.0 as u32 {
                PBT_APMSUSPEND => {
                    sh.sleeping.store(true, Ordering::SeqCst);
                    sh.wake.notify_one();
                    // Give the daemon a moment to tell phones.
                    std::thread::sleep(Duration::from_millis(900));
                }
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                    sh.sleeping.store(false, Ordering::SeqCst);
                    sh.wake.notify_one();
                }
                PBT_POWERSETTINGCHANGE if lp.0 != 0 => {
                    // SAFETY: lParam points at a POWERBROADCAST_SETTING for this message.
                    let s = unsafe { &*(lp.0 as *const POWERBROADCAST_SETTING) };
                    if s.PowerSetting == GUID_CONSOLE_DISPLAY_STATE && s.DataLength >= 1 {
                        sh.display.store(s.Data[0], Ordering::SeqCst);
                        sh.wake.notify_one();
                    }
                }
                _ => {}
            }
            LRESULT(1)
        }
        WM_WTSSESSION_CHANGE => {
            match wp.0 as u32 {
                WTS_SESSION_LOCK => sh.locked.store(true, Ordering::SeqCst),
                WTS_SESSION_UNLOCK => sh.locked.store(false, Ordering::SeqCst),
                _ => {}
            }
            sh.wake.notify_one();
            LRESULT(0)
        }
        // SAFETY: forwarding the window's own message.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// The hidden window and its message loop. Runs for the process' life.
fn event_thread() {
    // SAFETY: standard window class / window creation; the window lives
    // as long as this thread's message loop.
    unsafe {
        let Ok(inst) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst.into(), lpszClassName: w!("MiraPresence"), ..Default::default() };
        RegisterClassW(&class);
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("MiraPresence"),
            w!("Mira presence"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(inst.into()),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                tracing::warn!(%e, "presence window");
                return;
            }
        };
        if let Err(e) = RegisterPowerSettingNotification(HANDLE(hwnd.0), &GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_WINDOW_HANDLE) {
            tracing::debug!(%e, "display state notifications");
        }
        if let Err(e) = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) {
            tracing::debug!(%e, "session notifications");
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

pub fn watch(idle_secs: watch::Receiver<u32>) -> watch::Receiver<Signals> {
    let (tx, rx) = watch::channel(Signals::default());
    let sh = shared();
    let _ = std::thread::Builder::new().name("mira-presence".into()).spawn(event_thread);
    tokio::spawn(async move {
        let mut idle_secs = idle_secs;
        let mut tick = last_input_tick();
        let mut since = Instant::now();
        loop {
            let now = last_input_tick();
            if now != tick {
                tick = now;
                since = Instant::now();
            }
            let secs = *idle_secs.borrow_and_update();
            let polled = tokio::task::spawn_blocking(input_desktop_locked).await.unwrap_or(false);
            let s = Signals {
                locked: sh.locked.load(Ordering::SeqCst) || polled,
                display_off: sh.display.load(Ordering::SeqCst) == 0,
                sleeping: sh.sleeping.load(Ordering::SeqCst),
                idle: secs > 0 && since.elapsed() >= Duration::from_secs(secs as u64),
            };
            tx.send_if_modified(|v| std::mem::replace(v, s) != s);
            if tx.is_closed() {
                return;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                _ = sh.wake.notified() => {}
                r = idle_secs.changed() => if r.is_err() { return },
            }
        }
    });
    rx
}

/// Look again now (Mira just locked the PC or turned its displays off).
pub fn recheck() {
    shared().wake.notify_one();
}
