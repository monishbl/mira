//! Which app is focused on the PC (A6: screens that follow the active app).
//!
//! Linux: Hyprland's event socket (instant). Other Linux desktops are not
//! supported yet (KDE/GNOME need their own scripting hooks).
//! Windows: the foreground window's process, polled every 300 ms.

use mira_proto::FocusInfo;
use tokio::sync::watch;

/// Live focused app. `None` when unknown or unsupported.
pub fn watch() -> watch::Receiver<Option<FocusInfo>> {
    let (tx, rx) = watch::channel(None);
    #[cfg(target_os = "linux")]
    tokio::spawn(crate::linux::focus::run(tx));
    #[cfg(windows)]
    crate::windows::focus::spawn(tx);
    #[cfg(target_os = "macos")]
    tokio::spawn(crate::mac::focus::run(tx));
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    drop(tx);
    rx
}

/// Brings the window that runs process `pid` (or its nearest parent with a
/// window, e.g. the terminal a CLI runs in) to the front. False when it
/// can't: only Hyprland can do this so far.
pub fn focus_process(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    return crate::linux::focus::focus_process(pid);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        false
    }
}

/// Does `info` match any of the page's app patterns? Case-insensitive
/// substring on the app id, so "code" matches "code-oss".
pub fn matches(info: &FocusInfo, apps: &[String]) -> bool {
    let app = info.app.to_lowercase();
    apps.iter()
        .map(|a| a.trim().to_lowercase())
        .any(|a| !a.is_empty() && app.contains(&a))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matching() {
        let f = FocusInfo {
            app: "Code-OSS".into(),
            title: "x".into(),
        };
        assert!(matches(&f, &["code".into()]));
        assert!(!matches(&f, &["firefox".into(), " ".into()]));
    }
}
