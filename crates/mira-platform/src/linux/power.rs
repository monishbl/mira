//! See `crate::power`.

use crate::power::{Backlight, DdcDetect, DdcDisplay, DdcSetup, Monitor, Profiles};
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
                kind: std::fs::read_to_string(p.join("type")).map(|t| t.trim().to_string()).unwrap_or_default(),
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

/// A single ddcutil call never takes longer than this (a monitor that
/// stops answering mid-call can hang it for a long time).
const DDC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

async fn ddcutil(args: &[String]) -> Result<String> {
    let run = tokio::process::Command::new("ddcutil").args(args).stdin(std::process::Stdio::null()).kill_on_drop(true).output();
    let o = tokio::time::timeout(DDC_TIMEOUT, run)
        .await
        .map_err(|_| PlatformError::Other("ddcutil took too long (the monitor stopped answering)".into()))?
        .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { PlatformError::Other("ddcutil isn't installed".into()) } else { e.into() })?;
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        return Err(PlatformError::Other(format!("ddcutil: {}", err.lines().next().unwrap_or("failed"))));
    }
    Ok(out)
}

/// ddcutil display number → I2C bus, from the last detection.
static BUSES: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());

/// `--bus N` when the display's bus is known (fast), else `--display N`.
fn which_display(display: u32) -> [String; 2] {
    let bus = BUSES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(d, _)| *d == display).map(|(_, b)| *b);
    match bus {
        Some(b) => ["--bus".into(), b.to_string()],
        None => ["--display".into(), display.to_string()],
    }
}

pub async fn ddc_detect() -> Result<DdcDetect> {
    let d = parse_detect(&ddcutil(&["detect".into(), "--brief".into()]).await?);
    *BUSES.lock().unwrap_or_else(|e| e.into_inner()) = d.ok.iter().filter_map(|x| Some((x.display, x.bus?))).collect();
    Ok(d)
}

/// `ddcutil detect --brief`: "Display 1" blocks with "I2C bus:", "DRM
/// connector:" and "Monitor: MFG:Model:Serial" lines; "Invalid display"
/// blocks are monitors that don't answer DDC/CI.
pub(crate) fn parse_detect(out: &str) -> DdcDetect {
    let mut d = DdcDetect::default();
    // (display, valid)
    let mut cur: Option<(DdcDisplay, bool)> = None;
    let flush = |d: &mut DdcDetect, c: Option<(DdcDisplay, bool)>| {
        if let Some((mut x, ok)) = c {
            if x.model.is_empty() {
                x.model = if ok { format!("Display {}", x.display) } else { x.connector.split_once('-').map_or(x.connector.clone(), |(_, o)| o.to_string()) };
            }
            if ok { d.ok.push(x) } else { d.without.push(x) }
        }
    };
    for l in out.lines() {
        let t = l.trim();
        if let Some(n) = t.strip_prefix("Display ") {
            flush(&mut d, cur.take());
            cur = n.trim().parse().ok().map(|display| (DdcDisplay { display, ..Default::default() }, true));
        } else if t.starts_with("Invalid display") || t.starts_with("Phantom display") {
            flush(&mut d, cur.take());
            cur = t.starts_with("Invalid").then(|| (DdcDisplay::default(), false));
        } else if let Some((c, _)) = cur.as_mut() {
            if let Some(m) = t.strip_prefix("Monitor:") {
                let parts: Vec<&str> = m.trim().split(':').collect();
                c.model = parts.get(1).filter(|s| !s.is_empty()).or(parts.first()).unwrap_or(&"").trim().to_string();
            } else if let Some(b) = t.strip_prefix("I2C bus:") {
                c.bus = b.trim().trim_start_matches("/dev/i2c-").parse().ok();
            } else if let Some(k) = t.strip_prefix("DRM connector:") {
                c.connector = k.trim().to_string();
            }
        }
    }
    flush(&mut d, cur);
    // A laptop's own panel shows up as "Invalid display" (it has a
    // backlight instead): not a monitor without DDC.
    d.without.retain(|x| !["eDP", "LVDS", "DSI"].iter().any(|k| x.connector.contains(k)));
    d
}

pub async fn ddc_get(display: u32) -> Result<(u32, u32)> {
    let [a, b] = which_display(display);
    let out = ddcutil(&[a, b, "getvcp".into(), "10".into(), "--brief".into()]).await?;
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
    let [a, b] = which_display(display);
    ddcutil(&[a, b, "setvcp".into(), "10".into(), value.to_string(), "--noverify".into()]).await?;
    Ok(())
}

// ---- monitors ---------------------------------------------------------------------

/// The monitor's name from an EDID (display descriptor 0xFC), else its
/// three-letter maker code.
pub(crate) fn edid_name(edid: &[u8]) -> Option<String> {
    if edid.len() < 128 || edid[..8] != [0, 255, 255, 255, 255, 255, 255, 0] {
        return None;
    }
    for off in [54, 72, 90, 108] {
        let d = &edid[off..off + 18];
        if d[0] == 0 && d[1] == 0 && d[3] == 0xFC {
            let name: String = d[5..].iter().take_while(|b| **b != 0x0A && **b != 0).map(|b| *b as char).collect();
            let name = name.trim().to_string();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    let m = u16::from_be_bytes([edid[8], edid[9]]);
    let c = |s: u16| (b'A' - 1 + ((m >> s) & 0x1f) as u8) as char;
    Some(format!("{}{}{}", c(10), c(5), c(0)))
}

/// Connected DRM connectors under `drm` (`card1-DP-1/{status,enabled,edid}`),
/// laptop panels first; `backlights` is `/sys/class/backlight`.
pub fn monitors(drm: &Path, backlights: &Path) -> Vec<Monitor> {
    let mut v: Vec<Monitor> = std::fs::read_dir(drm)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let connector = e.file_name().to_string_lossy().into_owned();
            let (card, output) = connector.split_once('-')?;
            if !card.starts_with("card") {
                return None;
            }
            let p = e.path();
            let status = std::fs::read_to_string(p.join("status")).ok()?;
            if status.trim() != "connected" {
                return None;
            }
            let internal = ["eDP", "LVDS", "DSI"].iter().any(|k| output.starts_with(k));
            // A panel's backlight is a child of its connector (i915, amdgpu
            // with recent kernels); else the only backlight there is.
            let backlight = std::fs::read_dir(&p)
                .into_iter()
                .flatten()
                .flatten()
                .map(|f| f.file_name().to_string_lossy().into_owned())
                .find(|n| backlights.join(n).exists())
                .or_else(|| {
                    if !internal {
                        return None;
                    }
                    let all: Vec<String> = std::fs::read_dir(backlights).into_iter().flatten().flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
                    (all.len() == 1).then(|| all[0].clone())
                });
            Some(Monitor {
                name: std::fs::read(p.join("edid")).ok().and_then(|b| edid_name(&b)),
                enabled: std::fs::read_to_string(p.join("enabled")).map(|s| s.trim() == "enabled").unwrap_or(true),
                output: output.to_string(),
                connector,
                internal,
                backlight,
            })
        })
        .collect();
    v.sort_by(|a, b| (!a.internal, &a.connector).cmp(&(!b.internal, &b.connector)));
    v
}

/// Kernel uevents for DRM hotplug (`SUBSYSTEM=drm`, `HOTPLUG=1`), on a
/// thread blocked in `recv` (no polling). A burst (a dock with two
/// monitors) gives one wake.
pub fn drm_hotplug() -> Option<mpsc::Receiver<()>> {
    // SAFETY: a netlink socket for kernel uevents, owned by the thread.
    let fd = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, libc::NETLINK_KOBJECT_UEVENT) };
    if fd < 0 {
        return None;
    }
    let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    addr.nl_family = libc::AF_NETLINK as u16;
    addr.nl_groups = 1; // kernel uevents
    let ok = unsafe { libc::bind(fd, &addr as *const libc::sockaddr_nl as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_nl>() as u32) } == 0;
    if !ok {
        unsafe { libc::close(fd) };
        return None;
    }
    let (tx, rx) = mpsc::channel(1);
    let spawned = std::thread::Builder::new().name("mira-hotplug".into()).spawn(move || {
        let mut buf = vec![0u8; 8192];
        loop {
            let n = unsafe { libc::recv(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0) };
            if n < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if tx.is_closed() {
                break;
            }
            if is_drm_hotplug(&buf[..n as usize]) {
                let _ = tx.try_send(());
            }
        }
        unsafe { libc::close(fd) };
    });
    if spawned.is_err() {
        unsafe { libc::close(fd) };
        return None;
    }
    Some(rx)
}

/// A uevent message: "change@/devices/…\0ACTION=change\0…SUBSYSTEM=drm\0HOTPLUG=1\0".
pub(crate) fn is_drm_hotplug(msg: &[u8]) -> bool {
    let mut drm = false;
    let mut hot = false;
    for f in msg.split(|b| *b == 0) {
        drm |= f == b"SUBSYSTEM=drm";
        hot |= f == b"HOTPLUG=1";
    }
    drm && hot
}

// ---- power profiles -------------------------------------------------------------

/// power-profiles-daemon's (and tuned-ppd's) names: the original one and
/// the newer UPower one (power-profiles-daemon 0.20+ answers both).
const PPD_NAMES: [(&str, &str); 2] = [("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles"), ("org.freedesktop.UPower.PowerProfiles", "/org/freedesktop/UPower/PowerProfiles")];

async fn proxy_for(c: &Connection, name: &'static str, path: &'static str) -> Result<zbus::Proxy<'static>> {
    zbus::proxy::Builder::<zbus::Proxy>::new(c)
        .destination(name)
        .and_then(|b| b.path(path))
        .and_then(|b| b.interface(name))
        .map_err(PlatformError::other)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
        .map_err(PlatformError::other)
}

/// The first of [PPD_NAMES] that answers, and its object path.
async fn ppd_at(c: &Connection) -> Result<(zbus::Proxy<'static>, &'static str)> {
    let mut last = PlatformError::Other("no power profiles service".into());
    for (name, path) in PPD_NAMES {
        match proxy_for(c, name, path).await {
            Ok(p) => match p.get_property::<String>("ActiveProfile").await {
                Ok(_) => return Ok((p, path)),
                Err(e) => last = PlatformError::other(e),
            },
            Err(e) => last = e,
        }
    }
    Err(last)
}

async fn ppd(c: &Connection) -> Result<zbus::Proxy<'static>> {
    Ok(ppd_at(c).await?.0)
}

pub async fn profiles_daemon() -> Option<String> {
    let c = Connection::system().await.ok()?;
    let (p, _) = ppd_at(&c).await.ok()?;
    let dbus = zbus::fdo::DBusProxy::new(&c).await.ok()?;
    let owner = zbus::names::BusName::try_from(p.destination().to_string()).ok()?;
    let pid = dbus.get_connection_unix_process_id(owner).await.ok()?;
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    let comm = comm.trim();
    Some(if comm.starts_with("power-profiles") { "power-profiles-daemon".into() } else { comm.to_string() })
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
    let (p, path) = ppd_at(&c).await.ok()?;
    let first = read_profiles(&p).await?;
    let tx = watch::Sender::new(Some(first));
    let rx = tx.subscribe();
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.DBus.Properties")
        .and_then(|b| b.member("PropertiesChanged"))
        .and_then(|b| b.path(path))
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
        let out = "Display 1\n   I2C bus:  /dev/i2c-4\n   DRM connector: card1-DP-1\n   Monitor:      DEL:DELL U2720Q:ABC123\n\nInvalid display\n   I2C bus:  /dev/i2c-5\n   DRM connector: card1-HDMI-A-1\n   Monitor:      AUO::\n\nDisplay 2\n   I2C bus:  /dev/i2c-6\n   Monitor:      GSM:LG HDR 4K:\n";
        let d = parse_detect(out);
        assert_eq!(
            d.ok,
            vec![
                DdcDisplay { display: 1, model: "DELL U2720Q".into(), bus: Some(4), connector: "card1-DP-1".into() },
                DdcDisplay { display: 2, model: "LG HDR 4K".into(), bus: Some(6), connector: String::new() },
            ]
        );
        assert_eq!(d.without.len(), 1);
        assert_eq!(d.without[0].model, "AUO", "the maker code when there's no model");
        // The laptop panel isn't "a monitor without DDC".
        let d = parse_detect("Invalid display\n   I2C bus:  /dev/i2c-11\n   DRM connector: card1-eDP-1\n   Monitor: BOE::\n");
        assert!(d.ok.is_empty() && d.without.is_empty());
    }

    fn edid(name: Option<&str>) -> Vec<u8> {
        let mut e = vec![0u8; 128];
        e[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        // "DEL": D=4, E=5, L=12.
        let m: u16 = (4 << 10) | (5 << 5) | 12;
        e[8..10].copy_from_slice(&m.to_be_bytes());
        if let Some(n) = name {
            e[72 + 3] = 0xFC;
            let mut t = n.as_bytes().to_vec();
            t.push(0x0A);
            t.resize(13, b' ');
            e[77..90].copy_from_slice(&t);
        }
        e
    }

    #[test]
    fn edid_names() {
        assert_eq!(edid_name(&edid(Some("DELL U2720Q"))).as_deref(), Some("DELL U2720Q"));
        assert_eq!(edid_name(&edid(None)).as_deref(), Some("DEL"));
        assert_eq!(edid_name(&[0; 10]), None);
    }

    #[test]
    fn connected_monitors() {
        let t = crate::linux::gpu::tests::Tmp::new("drm-mon");
        t.put("drm/card1-eDP-1/status", "connected\n");
        t.put("drm/card1-eDP-1/enabled", "enabled\n");
        t.put("drm/card1-eDP-1/intel_backlight/brightness", "100");
        t.put("drm/card1-DP-1/status", "connected\n");
        t.put("drm/card1-DP-1/enabled", "enabled\n");
        std::fs::write(t.0.join("drm/card1-DP-1/edid"), edid(Some("DELL U2720Q"))).unwrap();
        t.put("drm/card1-HDMI-A-1/status", "disconnected\n");
        t.put("drm/card1/dev", "226:1");
        t.put("backlight/intel_backlight/brightness", "100");
        let m = monitors(&t.0.join("drm"), &t.0.join("backlight"));
        assert_eq!(m.len(), 2);
        assert_eq!((m[0].output.as_str(), m[0].internal, m[0].backlight.as_deref()), ("eDP-1", true, Some("intel_backlight")));
        assert_eq!((m[1].output.as_str(), m[1].name.as_deref(), m[1].backlight.as_deref()), ("DP-1", Some("DELL U2720Q"), None));
    }

    #[test]
    fn hotplug_uevents() {
        assert!(is_drm_hotplug(b"change@/devices/pci0000:00/0000:00:02.0/drm/card1\0ACTION=change\0SUBSYSTEM=drm\0HOTPLUG=1\0"));
        assert!(!is_drm_hotplug(b"change@/x\0ACTION=change\0SUBSYSTEM=power_supply\0"));
        assert!(!is_drm_hotplug(b"add@/x\0SUBSYSTEM=drm\0"));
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
