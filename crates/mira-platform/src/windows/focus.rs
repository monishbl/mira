use ::windows::Win32::Foundation::{HWND, LPARAM};
use ::windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use ::windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VK_MENU,
};
use ::windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId,
    IsGUIThread, IsIconic, IsWindow, IsWindowVisible, SW_RESTORE, SetForegroundWindow, ShowWindow,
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
        if !IsWindow(Some(hwnd)).as_bool() {
            return false;
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        if GetForegroundWindow() == hwnd {
            return true;
        }
        // mirad is a background process, so Windows' foreground lock refuses
        // a plain SetForegroundWindow (it only flashes the taskbar). Sharing
        // the foreground thread's input state for the call lifts the lock.
        if with_foreground_input(|| raise(hwnd)) {
            return true;
        }
        // Still refused (e.g. the foreground app is hung or elevated): holding
        // Alt makes us the process with the last input, which the lock
        // allows. Released only after the switch, so the old window doesn't
        // open its menu bar.
        let held = alt(false);
        let ok = raise(hwnd);
        if held {
            alt(true);
        }
        ok
    }
}

unsafe fn raise(hwnd: HWND) -> bool {
    unsafe {
        let _ = BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd).as_bool() || GetForegroundWindow() == hwnd
    }
}

/// Runs `f` with this thread's input attached to the foreground window's thread.
unsafe fn with_foreground_input(f: impl FnOnce() -> bool) -> bool {
    unsafe {
        // AttachThreadInput needs a thread with a message queue; a tokio
        // worker has none until it is made a GUI thread.
        let _ = IsGUIThread(true);
        let me = GetCurrentThreadId();
        let fg = GetForegroundWindow();
        let other = if fg.is_invalid() { 0 } else { GetWindowThreadProcessId(fg, None) };
        let attached = other != 0 && other != me && AttachThreadInput(me, other, true).as_bool();
        let ok = f();
        if attached {
            let _ = AttachThreadInput(me, other, false);
        }
        ok
    }
}

/// Every process now, from a ToolHelp snapshot.
fn each_process(mut f: impl FnMut(&::windows::Win32::System::Diagnostics::ToolHelp::PROCESSENTRY32W)) {
    use ::windows::Win32::Foundation::CloseHandle;
    use ::windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    // SAFETY: a snapshot handle we close; the entry is sized for the API.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            f(&e);
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
}

/// pid → parent pid, for every process now.
pub fn parents() -> std::collections::HashMap<u32, u32> {
    let mut out = std::collections::HashMap::new();
    each_process(|e| {
        out.insert(e.th32ProcessID, e.th32ParentProcessID);
    });
    out
}

/// The name of every running process ("chrome", lowercase, no ".exe"),
/// once per process.
pub fn process_names() -> Vec<String> {
    let mut out = Vec::new();
    each_process(|e| {
        let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
        let name = String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase();
        let name = name.strip_suffix(".exe").unwrap_or(&name);
        // The idle and system pseudo-processes.
        if e.th32ProcessID > 4 && !name.is_empty() {
            out.push(name.to_string());
        }
    });
    out
}

/// The first visible, unowned, titled top-level window of `pid`.
fn main_window(pid: u32) -> Option<HWND> {
    use ::windows::Win32::UI::WindowsAndMessaging::{GW_OWNER, GetWindow};
    struct Find {
        pid: u32,
        hwnd: Option<HWND>,
    }
    unsafe extern "system" fn each(hwnd: HWND, l: LPARAM) -> BOOL {
        // SAFETY: `l` is the Find below, alive for the enumeration.
        unsafe {
            let f = &mut *(l.0 as *mut Find);
            let mut p = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut p));
            if p == f.pid
                && IsWindowVisible(hwnd).as_bool()
                && GetWindow(hwnd, GW_OWNER).is_err()
                && GetWindowTextW(hwnd, &mut [0u16; 2]) > 0
            {
                f.hwnd = Some(hwnd);
                return BOOL(0);
            }
            BOOL(1)
        }
    }
    let mut f = Find { pid, hwnd: None };
    // SAFETY: the callback only touches `f`.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut f as *mut _ as isize));
    }
    f.hwnd
}

/// Raises the window of `pid` or of its nearest ancestor that has one (a
/// CLI's terminal: Windows Terminal is the shell's parent).
pub fn focus_process(pid: u32) -> bool {
    let parents = parents();
    let mut p = pid;
    for _ in 0..10 {
        if let Some(h) = main_window(p) {
            return focus_id(&(h.0 as usize).to_string());
        }
        match parents.get(&p) {
            Some(&up) if up != 0 && up != p => p = up,
            _ => return false,
        }
    }
    false
}

fn alt(up: bool) -> bool {
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_MENU,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) == 1 }
}
