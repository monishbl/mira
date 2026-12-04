//! Brightness (laptop backlight via logind, monitors over DDC/CI with
//! ddcutil), power profiles (power-profiles-daemon), keeping the PC awake
//! (logind + ScreenSaver inhibitors) and holding notifications back.
//! Linux only for now; elsewhere everything reports it can't.

#[cfg(not(target_os = "linux"))]
use crate::PlatformError;
use crate::Result;
use tokio::sync::{mpsc, watch};

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Backlight {
    /// sysfs name ("intel_backlight").
    pub name: String,
    pub value: u32,
    pub max: u32,
}

/// Laptop panels (`/sys/class/backlight`).
pub fn backlights() -> Vec<Backlight> {
    #[cfg(target_os = "linux")]
    return crate::linux::power::backlights();
    #[cfg(not(target_os = "linux"))]
    Vec::new()
}

/// Sets a backlight (raw units) through logind: no root needed for the
/// active session.
pub async fn set_backlight(name: &str, value: u32) -> Result<()> {
    #[cfg(target_os = "linux")]
    return crate::linux::power::set_backlight(name, value).await;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (name, value);
        Err(PlatformError::Unsupported("backlight"))
    }
}

/// Wakes when a backlight's value is written (brightness keys through
/// brightnessctl or logind, other apps). Firmware-only changes aren't seen.
pub fn backlight_watch() -> Option<mpsc::Receiver<()>> {
    #[cfg(target_os = "linux")]
    return crate::linux::power::backlight_watch();
    #[cfg(not(target_os = "linux"))]
    None
}

/// A monitor that answers DDC/CI.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct DdcDisplay {
    /// ddcutil's display number.
    pub display: u32,
    pub model: String,
}

/// What DDC/CI needs, for the admin panel's setup guide.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct DdcSetup {
    pub ddcutil: bool,
    /// `/dev/i2c-*` exists (the i2c-dev module is loaded).
    pub i2c_dev: bool,
    /// The user can open them (the `i2c` group or a udev rule).
    pub i2c_access: bool,
}

pub fn ddc_setup() -> DdcSetup {
    #[cfg(target_os = "linux")]
    return crate::linux::power::ddc_setup();
    #[cfg(not(target_os = "linux"))]
    DdcSetup::default()
}

/// Monitors that answer DDC/CI (slow: a second or two).
pub async fn ddc_detect() -> Result<Vec<DdcDisplay>> {
    #[cfg(target_os = "linux")]
    return crate::linux::power::ddc_detect().await;
    #[cfg(not(target_os = "linux"))]
    Err(PlatformError::Unsupported("DDC/CI"))
}

/// (brightness, max) of a DDC monitor.
pub async fn ddc_get(display: u32) -> Result<(u32, u32)> {
    #[cfg(target_os = "linux")]
    return crate::linux::power::ddc_get(display).await;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = display;
        Err(PlatformError::Unsupported("DDC/CI"))
    }
}

pub async fn ddc_set(display: u32, value: u32) -> Result<()> {
    #[cfg(target_os = "linux")]
    return crate::linux::power::ddc_set(display, value).await;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (display, value);
        Err(PlatformError::Unsupported("DDC/CI"))
    }
}

/// power-profiles-daemon's state.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Profiles {
    /// "performance" | "balanced" | "power-saver".
    pub active: String,
    pub available: Vec<String>,
}

/// Live power profile (None inside: the daemon went away). None when
/// there's no power-profiles-daemon. Changes arrive as D-Bus signals.
pub async fn power_profiles() -> Option<watch::Receiver<Option<Profiles>>> {
    #[cfg(target_os = "linux")]
    return crate::linux::power::power_profiles().await;
    #[cfg(not(target_os = "linux"))]
    None
}

pub async fn set_power_profile(name: &str) -> Result<()> {
    #[cfg(target_os = "linux")]
    return crate::linux::power::set_power_profile(name).await;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = name;
        Err(PlatformError::Unsupported("power profiles"))
    }
}

/// Something held while it lives: a profile hold, an inhibitor. Dropping
/// it lets go (the D-Bus connection closes, which releases it).
pub struct Hold {
    #[cfg(target_os = "linux")]
    pub(crate) _inner: crate::linux::power::Held,
}

/// Holds a power profile ("performance" or "power-saver") until dropped;
/// the one before comes back by itself.
pub async fn hold_power_profile(name: &str, reason: &str) -> Result<Hold> {
    #[cfg(target_os = "linux")]
    return crate::linux::power::hold_profile(name, reason).await.map(|h| Hold { _inner: h });
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (name, reason);
        Err(PlatformError::Unsupported("power profiles"))
    }
}

/// Keeps the screen on and the PC awake until dropped (logind's idle and
/// sleep inhibitor, plus the session's ScreenSaver inhibit, which
/// hypridle, KDE and GNOME honour).
pub async fn keep_awake(reason: &str) -> Result<Hold> {
    #[cfg(target_os = "linux")]
    return crate::linux::power::keep_awake(reason).await.map(|h| Hold { _inner: h });
    #[cfg(not(target_os = "linux"))]
    {
        let _ = reason;
        Err(PlatformError::Unsupported("keep awake"))
    }
}

/// Holds notification banners back until dropped, where the notification
/// server supports the freedesktop `Inhibit` call (KDE Plasma).
pub async fn inhibit_notifications(reason: &str) -> Result<Hold> {
    #[cfg(target_os = "linux")]
    return crate::linux::power::inhibit_notifications(reason).await.map(|h| Hold { _inner: h });
    #[cfg(not(target_os = "linux"))]
    {
        let _ = reason;
        Err(PlatformError::Unsupported("notification inhibit"))
    }
}

/// Suspends the PC now (Linux: `systemctl suspend`; Windows:
/// `SetSuspendState`).
pub async fn suspend() -> Result<()> {
    #[cfg(windows)]
    return crate::windows::power::suspend();
    #[cfg(not(windows))]
    {
        let st = tokio::process::Command::new("systemctl").arg("suspend").status().await?;
        if st.success() { Ok(()) } else { Err(crate::PlatformError::Other("systemctl suspend failed".into())) }
    }
}
