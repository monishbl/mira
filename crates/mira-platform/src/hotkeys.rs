//! System-wide hotkeys owned by Mira (Windows: `RegisterHotKey`). Linux
//! binds through the compositor instead (Hyprland: see the daemon's
//! soundboard), so here everything reports it can't.

use tokio::sync::broadcast;

/// Can Mira register its own hotkeys here?
pub fn supported() -> bool {
    cfg!(windows)
}

/// Replaces every Mira hotkey with `binds`: (tag, combo like
/// "ctrl+alt+1"). Each comes back with why it couldn't be registered (a
/// combo another app already has…). Blocking, but quick.
pub fn set(binds: Vec<(String, String)>) -> Vec<(String, Result<(), String>)> {
    #[cfg(windows)]
    return crate::windows::hotkeys::set(binds);
    #[cfg(not(windows))]
    binds.into_iter().map(|(t, _)| (t, Err("not supported on this OS".to_string()))).collect()
}

/// The tags of hotkeys as they're pressed. None where unsupported.
pub fn presses() -> Option<broadcast::Receiver<String>> {
    #[cfg(windows)]
    return crate::windows::hotkeys::presses();
    #[cfg(not(windows))]
    None
}
