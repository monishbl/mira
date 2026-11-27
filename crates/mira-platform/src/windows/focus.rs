use ::windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId,
};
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
