//! Which app is focused on the PC (A6: screens that follow the active app).
//!
//! Linux: per desktop (Hyprland and Sway / i3 IPC events, a KWin script,
//! the optional GNOME extension, `xprop -spy` on X11), see `desktop`.
//! Windows: the foreground window's process, polled every 300 ms.
//! macOS: the frontmost window's app from CoreGraphics, every 750 ms.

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
/// can't (no window list on this desktop).
pub fn focus_process(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    return crate::linux::focus::focus_process(pid);
    #[cfg(target_os = "macos")]
    return crate::mac::desktop::focus_pid(pid);
    #[cfg(windows)]
    return crate::windows::focus::focus_process(pid);
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = pid;
        false
    }
}

/// This process' parent (Unix: `getppid`; Windows: a process snapshot).
pub fn parent_pid() -> Option<u32> {
    #[cfg(unix)]
    return Some(std::os::unix::process::parent_id());
    #[cfg(windows)]
    return crate::windows::focus::parents().get(&std::process::id()).copied();
    #[cfg(not(any(unix, windows)))]
    None
}

/// The name of every running process, lowercase ("chrome"), once per
/// process. Windows only (Linux reads `/proc` itself); empty elsewhere.
pub fn process_names() -> Vec<String> {
    #[cfg(windows)]
    return crate::windows::focus::process_names();
    #[cfg(not(windows))]
    Vec::new()
}

/// A top-level window (for finding and focusing meeting apps).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Window {
    /// Opaque handle for [`focus_window`] (Hyprland address, Windows HWND).
    pub id: String,
    /// Window class / process name, lowercase.
    pub app: String,
    pub title: String,
}

/// Every visible top-level window. Empty where unsupported (the desktop
/// shares no window list). Blocking but quick.
pub fn windows() -> Vec<Window> {
    #[cfg(target_os = "linux")]
    return crate::linux::focus::windows();
    #[cfg(windows)]
    return crate::windows::focus::windows();
    #[cfg(target_os = "macos")]
    return crate::mac::focus::windows();
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    Vec::new()
}

/// Bumped when [`windows`] may have changed (a window opened, closed or
/// was retitled). None where the window list has no events (Windows,
/// Linux desktops without a window list): poll there.
pub fn window_changes() -> Option<watch::Receiver<u64>> {
    #[cfg(target_os = "linux")]
    return crate::linux::focus::window_changes();
    #[cfg(not(target_os = "linux"))]
    None
}

/// The focused window's [`Window::id`].
pub fn active_window() -> Option<String> {
    #[cfg(target_os = "linux")]
    return crate::linux::focus::active_id();
    #[cfg(windows)]
    return crate::windows::focus::active_id();
    #[cfg(target_os = "macos")]
    return crate::mac::focus::active_id();
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    None
}

/// Brings a window from [`windows`] to the front.
pub fn focus_window(id: &str) -> bool {
    #[cfg(target_os = "linux")]
    return crate::linux::focus::focus_id(id);
    #[cfg(windows)]
    return crate::windows::focus::focus_id(id);
    #[cfg(target_os = "macos")]
    return crate::mac::desktop::focus_blocking(id);
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = id;
        false
    }
}

/// One command on Hyprland's request socket (`keyword bind …`), its
/// reply. None without Hyprland. Blocking but quick.
pub fn hyprland_command(cmd: &str) -> Option<String> {
    #[cfg(target_os = "linux")]
    return crate::linux::focus::hypr_command(cmd);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cmd;
        None
    }
}

/// Bumped when Hyprland reloads its config (which drops binds added at
/// runtime). None without Hyprland.
pub fn hyprland_reloads() -> Option<watch::Receiver<u64>> {
    #[cfg(target_os = "linux")]
    return crate::linux::focus::reloads();
    #[cfg(not(target_os = "linux"))]
    None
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
