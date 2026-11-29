use ::windows::Win32::Foundation::{HWND, LPARAM};
use ::windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, SW_RESTORE, SetForegroundWindow, ShowWindow,
};
use ::windows::core::BOOL;
use mira_proto::FocusInfo;
use std::time::Duration;
use tokio::sync::watch;

pub fn spawn(tx: watch::Sender<Option<FocusInfo>>) {
    std::thread::Builder::new()
        .name("mira-focus".into())
        .spawn(move || {
            while !tx.is_closed() {
                let info = current();
                tx.send_if_modified(|cur| {
                    let changed = *cur != info;
                    *cur = info;
                    changed
                });
                std::thread::sleep(Duration::from_millis(300));
            }
        })
        .expect("spawn focus thread");
}

fn current() -> Option<FocusInfo> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let app = super::audio::process_name(pid)?.to_lowercase();
        let mut buf = [0u16; 512];
        let n = GetWindowTextW(hwnd, &mut buf);
        Some(FocusInfo {
            app,
            title: String::from_utf16_lossy(&buf[..n.max(0) as usize]),
        })
    }
}

pub fn windows() -> Vec<crate::focus::Window> {
    unsafe extern "system" fn each(hwnd: HWND, out: LPARAM) -> BOOL {
        unsafe {
            let out = &mut *(out.0 as *mut Vec<crate::focus::Window>);
            if IsWindowVisible(hwnd).as_bool() {
                let mut buf = [0u16; 512];
                let n = GetWindowTextW(hwnd, &mut buf);
                if n > 0 {
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    out.push(crate::focus::Window {
                        id: (hwnd.0 as usize).to_string(),
                        app: super::audio::process_name(pid).unwrap_or_default().to_lowercase(),
                        title: String::from_utf16_lossy(&buf[..n as usize]),
                    });
                }
            }
            BOOL(1)
        }
    }
    let mut out: Vec<crate::focus::Window> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

pub fn active_id() -> Option<String> {
    let h = unsafe { GetForegroundWindow() };
    (!h.is_invalid()).then(|| (h.0 as usize).to_string())
}

pub fn focus_id(id: &str) -> bool {
    let Ok(n) = id.parse::<usize>() else { return false };
    let hwnd = HWND(n as *mut _);
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd).as_bool()
    }
}
