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
    /// sysfs `type`: "raw" (the GPU driver), "platform" or "firmware"
    /// (ACPI; usually a duplicate of the raw one).
    pub kind: String,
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
    /// Its I2C bus (`/dev/i2c-N`): talking to it by bus skips ddcutil's
    /// own detection (a second or more per call).
    pub bus: Option<u32>,
    /// DRM connector ("card1-DP-1"), when ddcutil says.
    pub connector: String,
}

/// What `ddcutil detect` found: monitors that answer, and connected ones
/// that don't (DDC/CI off in the monitor's menu, a dock or KVM in the way,
/// a laptop panel).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct DdcDetect {
    pub ok: Vec<DdcDisplay>,
    pub without: Vec<DdcDisplay>,
}

/// A display output with something plugged in (or a laptop's panel), from
/// the kernel's DRM connectors.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Monitor {
    /// "card1-DP-1".
    pub connector: String,
    /// "DP-1".
    pub output: String,
    /// The monitor's own name from its EDID ("DELL U2720Q"), if it has one.
    pub name: Option<String>,
    /// A laptop panel (eDP / LVDS / DSI).
    pub internal: bool,
    /// The backlight device driving it ("intel_backlight"), if any.
    pub backlight: Option<String>,
    pub enabled: bool,
}

/// Connected monitors (Linux: `/sys/class/drm`; cached by the kernel, so
/// this is cheap and wakes nothing).
pub fn monitors() -> Vec<Monitor> {
    #[cfg(target_os = "linux")]
    return crate::linux::power::monitors(std::path::Path::new("/sys/class/drm"), std::path::Path::new(BACKLIGHT_DIR));
    #[cfg(not(target_os = "linux"))]
    Vec::new()
}

#[cfg(target_os = "linux")]
const BACKLIGHT_DIR: &str = "/sys/class/backlight";

/// Wakes on monitor hotplug (a display connected or disconnected; Linux:
/// the kernel's uevents, no polling). None where there's no such event.
pub fn hotplug() -> Option<mpsc::Receiver<()>> {
    #[cfg(target_os = "linux")]
    return crate::linux::power::drm_hotplug();
    #[cfg(not(target_os = "linux"))]
    None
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

/// Monitors that answer DDC/CI, and those that don't (slow: a second or
/// two).
pub async fn ddc_detect() -> Result<DdcDetect> {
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

/// Which service answers the power profiles D-Bus API:
/// "power-profiles-daemon", "tuned-ppd", another process name, or None.
pub async fn power_profiles_daemon() -> Option<String> {
    #[cfg(target_os = "linux")]
    return crate::linux::power::profiles_daemon().await;
    #[cfg(not(target_os = "linux"))]
    None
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
