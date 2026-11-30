//! See `crate::power`.

use crate::power::{Backlight, DdcDisplay, DdcSetup, Profiles};
use crate::{PlatformError, Result};
use futures::StreamExt;
use std::path::{Path, PathBuf};
use tokio::sync::{mpsc, watch};
use tracing::debug;
use zbus::Connection;
use zbus::zvariant::{OwnedFd, OwnedValue};

const BACKLIGHT: &str = "/sys/class/backlight";

fn read_u32(p: &Path) -> Option<u32> {
    std::fs::read_to_string(p).ok()?.trim().parse().ok()
}

pub fn backlights() -> Vec<Backlight> {
    let Ok(rd) = std::fs::read_dir(BACKLIGHT) else { return Vec::new() };
    let mut v: Vec<Backlight> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            Some(Backlight {
                name: e.file_name().to_string_lossy().to_string(),
                value: read_u32(&p.join("brightness"))?,
                max: read_u32(&p.join("max_brightness")).filter(|m| *m > 0)?,
            })
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

fn sysfs_name_ok(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')) && name != ".."
}

pub async fn set_backlight(name: &str, value: u32) -> Result<()> {
    if !sysfs_name_ok(name) || !Path::new(BACKLIGHT).join(name).exists() {
        return Err(PlatformError::Other(format!("no backlight `{name}`")));
    }
    let c = Connection::system().await.map_err(PlatformError::other)?;
    c.call_method(
        Some("org.freedesktop.login1"),
        "/org/freedesktop/login1/session/auto",
        Some("org.freedesktop.login1.Session"),
        "SetBrightness",
        &("backlight", name, value),
    )
    .await
    .map_err(PlatformError::other)?;
    Ok(())
}

pub fn backlight_watch() -> Option<mpsc::Receiver<()>> {
    let first = backlights().into_iter().next()?;
    // The class entry is a symlink to the device's directory.
    let dir = std::fs::canonicalize(PathBuf::from(BACKLIGHT).join(&first.name)).ok()?;
    crate::fswatch::watch_dir(&dir, &["brightness"])
}

// ---- DDC/CI -------------------------------------------------------------------

pub fn ddc_setup() -> DdcSetup {
    let devs: Vec<PathBuf> = std::fs::read_dir("/dev")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("i2c-")))
        .collect();
    let access = devs.iter().any(|p| std::fs::OpenOptions::new().read(true).write(true).open(p).is_ok());
    DdcSetup { ddcutil: crate::desktop::which("ddcutil"), i2c_dev: !devs.is_empty(), i2c_access: access }
}

async fn ddcutil(args: &[String]) -> Result<String> {
    let o = tokio::process::Command::new("ddcutil")
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { PlatformError::Other("ddcutil isn't installed".into()) } else { e.into() })?;
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        return Err(PlatformError::Other(format!("ddcutil: {}", err.lines().next().unwrap_or("failed"))));
    }
    Ok(out)
}

pub async fn ddc_detect() -> Result<Vec<DdcDisplay>> {
    Ok(parse_detect(&ddcutil(&["detect".into(), "--brief".into()]).await?))
}

/// `ddcutil detect --brief`: "Display 1" blocks with a "Monitor:
/// MFG:Model:Serial" line; "Invalid display" blocks are skipped.
pub(crate) fn parse_detect(out: &str) -> Vec<DdcDisplay> {
    let mut v = Vec::new();
    let mut cur: Option<DdcDisplay> = None;
    for l in out.lines() {
        let t = l.trim();
        if let Some(n) = t.strip_prefix("Display ") {
            v.extend(cur.take());
            cur = n.trim().parse().ok().map(|display| DdcDisplay { display, model: String::new() });
        } else if t.starts_with("Invalid display") || t.is_empty() && l.is_empty() {
            v.extend(cur.take());
        } else if let (Some(c), Some(m)) = (cur.as_mut(), t.strip_prefix("Monitor:")) {
            let parts: Vec<&str> = m.trim().split(':').collect();
            c.model = parts.get(1).filter(|s| !s.is_empty()).or(parts.first()).unwrap_or(&"").trim().to_string();
        }
    }
    v.extend(cur);
    for d in &mut v {
        if d.model.is_empty() {
            d.model = format!("Display {}", d.display);
        }
    }
    v
}

pub async fn ddc_get(display: u32) -> Result<(u32, u32)> {
    let out = ddcutil(&["--display".into(), display.to_string(), "getvcp".into(), "10".into(), "--brief".into()]).await?;
    parse_vcp(&out).ok_or_else(|| PlatformError::Other(format!("odd ddcutil answer: {}", out.trim())))
}

/// "VCP 10 C 50 100" → (50, 100).
pub(crate) fn parse_vcp(out: &str) -> Option<(u32, u32)> {
    let l = out.lines().find(|l| l.trim_start().starts_with("VCP 10"))?;
    let f: Vec<&str> = l.split_whitespace().collect();
    if f.get(2) != Some(&"C") {
        return None;
    }
    Some((f.get(3)?.parse().ok()?, f.get(4)?.parse().ok()?))
}

pub async fn ddc_set(display: u32, value: u32) -> Result<()> {
    ddcutil(&["--display".into(), display.to_string(), "setvcp".into(), "10".into(), value.to_string(), "--noverify".into()]).await?;
    Ok(())
}

// ---- power profiles -------------------------------------------------------------

const PPD: &str = "net.hadess.PowerProfiles";
const PPD_PATH: &str = "/net/hadess/PowerProfiles";

async fn ppd(c: &Connection) -> Result<zbus::Proxy<'static>> {
    zbus::proxy::Builder::<zbus::Proxy>::new(c)
        .destination(PPD)
        .and_then(|b| b.path(PPD_PATH))
        .and_then(|b| b.interface(PPD))
        .map_err(PlatformError::other)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
        .map_err(PlatformError::other)
}

async fn read_profiles(p: &zbus::Proxy<'_>) -> Option<Profiles> {
    let active: String = p.get_property("ActiveProfile").await.ok()?;
    let list: Vec<std::collections::HashMap<String, OwnedValue>> = p.get_property("Profiles").await.ok()?;
    let available = list
        .iter()
        .filter_map(|m| m.get("Profile").and_then(|v| String::try_from(v.clone()).ok()))
        .collect();
    Some(Profiles { active, available })
}

pub async fn power_profiles() -> Option<watch::Receiver<Option<Profiles>>> {
    let c = Connection::system().await.ok()?;
    let p = ppd(&c).await.ok()?;
    let first = read_profiles(&p).await?;
    let tx = watch::Sender::new(Some(first));
    let rx = tx.subscribe();
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.DBus.Properties")
        .and_then(|b| b.member("PropertiesChanged"))
        .and_then(|b| b.path(PPD_PATH))
        .ok()?
        .build();
    let mut s = zbus::MessageStream::for_match_rule(rule, &c, Some(16)).await.ok()?;
    tokio::spawn(async move {
        while s.next().await.is_some() {
            let now = read_profiles(&p).await;
            tx.send_if_modified(|old| std::mem::replace(old, now.clone()) != now);
            if tx.is_closed() {
                return;
            }
        }
        debug!("power profiles: signal stream ended");
    });
    Some(rx)
}

pub async fn set_power_profile(name: &str) -> Result<()> {
    let c = Connection::system().await.map_err(PlatformError::other)?;
    ppd(&c).await?.set_property("ActiveProfile", name).await.map_err(PlatformError::other)?;
    Ok(())
}

/// What a [crate::power::Hold] keeps alive: the connection the hold or
/// inhibit was made on (closing it releases them) and any lock fd.
pub struct Held {
    _conn: Option<Connection>,
    _fd: Option<OwnedFd>,
}

pub async fn hold_profile(name: &str, reason: &str) -> Result<Held> {
    // Its own connection: the hold ends when it closes.
    let c = Connection::system().await.map_err(PlatformError::other)?;
    let _cookie: u32 = ppd(&c).await?.call("HoldProfile", &(name, reason, "mira")).await.map_err(PlatformError::other)?;
    Ok(Held { _conn: Some(c), _fd: None })
}

pub async fn keep_awake(reason: &str) -> Result<Held> {
    let sys = Connection::system().await.map_err(PlatformError::other)?;
    let reply = sys
        .call_method(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1",
            Some("org.freedesktop.login1.Manager"),
            "Inhibit",
            &("idle:sleep", "Mira", reason, "block"),
        )
        .await
        .map_err(PlatformError::other)?;
    let fd: OwnedFd = reply.body().deserialize().map_err(PlatformError::other)?;
    // The session's screensaver too (hypridle, KDE, GNOME listen to it);
    // the inhibit lasts as long as this connection.
    let session = match Connection::session().await {
        Ok(s) => {
            let r = s
                .call_method(
                    Some("org.freedesktop.ScreenSaver"),
                    "/org/freedesktop/ScreenSaver",
                    Some("org.freedesktop.ScreenSaver"),
                    "Inhibit",
                    &("Mira", reason),
                )
                .await;
            if let Err(e) = r {
                debug!(%e, "screensaver inhibit");
            }
            Some(s)
        }
        Err(_) => None,
    };
    Ok(Held { _conn: session, _fd: Some(fd) })
}

pub async fn inhibit_notifications(reason: &str) -> Result<Held> {
    let c = Connection::session().await.map_err(PlatformError::other)?;
    let hints: std::collections::HashMap<&str, zbus::zvariant::Value<'_>> = Default::default();
    c.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "Inhibit",
        &("mira", reason, hints),
    )
    .await
    .map_err(PlatformError::other)?;
    Ok(Held { _conn: Some(c), _fd: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_output() {
        let out = "Display 1\n   I2C bus:  /dev/i2c-4\n   DRM connector: card1-DP-1\n   Monitor:      DEL:DELL U2720Q:ABC123\n\nInvalid display\n   I2C bus:  /dev/i2c-5\n   Monitor:      AUO::\n\nDisplay 2\n   I2C bus:  /dev/i2c-6\n   Monitor:      GSM:LG HDR 4K:\n";
        let d = parse_detect(out);
        assert_eq!(d, vec![DdcDisplay { display: 1, model: "DELL U2720Q".into() }, DdcDisplay { display: 2, model: "LG HDR 4K".into() }]);
    }

    #[test]
    fn vcp_output() {
        assert_eq!(parse_vcp("VCP 10 C 50 100\n"), Some((50, 100)));
        assert_eq!(parse_vcp("VCP 10 ERR\n"), None);
    }

    #[test]
    fn backlight_names() {
        assert!(sysfs_name_ok("intel_backlight"));
        assert!(!sysfs_name_ok("../x"));
    }
}
