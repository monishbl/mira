//! Is anyone at the PC? Lock, displays off (DPMS), suspend and input idle,
//! read from what the desktop already reports. Read-only: nothing here
//! locks, blanks or suspends anything. Phones with "Sleep with the PC" on
//! turn their screen off while nobody is.
//!
//! Linux: logind (the session's `LockedHint`, `PrepareForSleep`), the
//! session's ScreenSaver `ActiveChanged`, a running screen locker
//! (hyprlock, swaylock…), DPMS from Hyprland (or the DRM connectors in
//! sysfs), and input idle from the compositor (Wayland `ext-idle-notify-v1`).
//! Windows: input idle (`GetLastInputInfo`), the lock screen (session
//! notifications, plus the input desktop check), displays off
//! (`GUID_CONSOLE_DISPLAY_STATE`) and suspend (`PBT_APMSUSPEND`, held about
//! a second). macOS: HID idle time, the session's screen-lock flag, display
//! sleep and IOKit sleep notifications. Elsewhere: never changes.

use tokio::sync::watch;

/// What the watchers see right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Signals {
    /// The session is locked.
    pub locked: bool,
    /// Every display is off; the PC still runs.
    pub display_off: bool,
    /// The PC is about to suspend.
    pub sleeping: bool,
    /// No keyboard or mouse input for the asked-for time.
    pub idle: bool,
}

/// Starts watching. `idle_secs`: input idle after this many seconds
/// (0 = never idle); it may change while running.
///
/// Before a suspend the watcher holds it back a moment (a logind "delay"
/// inhibitor, released about a second after [`Signals::sleeping`] turns
/// on), so phones hear about it before the network goes.
pub fn watch(idle_secs: watch::Receiver<u32>) -> watch::Receiver<Signals> {
    #[cfg(target_os = "linux")]
    return crate::linux::presence::watch(idle_secs);
    #[cfg(windows)]
    return crate::windows::presence::watch(idle_secs);
    #[cfg(target_os = "macos")]
    return crate::mac::presence::watch(idle_secs);
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = idle_secs;
        let (tx, rx) = watch::channel(Signals::default());
        // Kept alive so the receiver never reports "closed".
        std::mem::forget(tx);
        rx
    }
}

/// Look again now (Mira itself just locked the PC or turned its displays
/// off), instead of at the next check.
pub fn recheck() {
    #[cfg(target_os = "linux")]
    crate::linux::presence::recheck();
    #[cfg(target_os = "macos")]
    crate::mac::presence::recheck();
    #[cfg(windows)]
    crate::windows::presence::recheck();
}
