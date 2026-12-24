//! "Get started": what this PC still needs for a phone to work with it,
//! each with the way to fix it. Shown on the panel's Overview and by
//! `mirad setup`. Only looks: nothing here changes the PC.

use crate::hub::Hub;
use serde::Serialize;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Check {
    pub id: &'static str,
    pub name: &'static str,
    pub ok: bool,
    /// Works without it (a feature is missing, not Mira).
    pub optional: bool,
    pub detail: String,
    /// Commands to run, or empty.
    pub fix: String,
    /// A panel page that helps, or empty.
    pub page: &'static str,
}

fn check(id: &'static str, name: &'static str, ok: bool, detail: impl Into<String>) -> Check {
    Check { id, name, ok, optional: false, detail: detail.into(), fix: String::new(), page: "" }
}

pub async fn checks(hub: &Hub, port: u16) -> Vec<Check> {
    let paired = hub.security.devices().len();
    let connected = *crate::dev::phones().borrow();
    let mut v = vec![Check {
        page: "/devices",
        ..check(
            "phone",
            "A phone is paired",
            paired > 0,
            match (paired, connected) {
                (0, _) => "Install Mira on your phone, open it on the same Wi-Fi (or plug it in), and type the code it shows here.".into(),
                (n, 0) => format!("{n} paired, none connected right now"),
                (n, c) => format!("{n} paired, {c} connected"),
            },
        )
    }];
    let lan = !hub.lan_urls.is_empty();
    let system = tokio::task::spawn_blocking(move || system(lan, port)).await.unwrap_or_default();
    v.extend(system);
    v
}

fn system(lan: bool, port: u16) -> Vec<Check> {
    let mut v = Vec::new();
    v.push(input());
    v.push(network(lan, port));
    let auto = crate::autostart::enabled();
    v.push(Check {
        optional: true,
        fix: if auto { String::new() } else { "mirad autostart on".into() },
        ..check("autostart", "Starts when you log in", auto, if auto { "on" } else { "Mira has to be opened by hand after each login" })
    });
    v.extend(camera());
    v
}

#[cfg(target_os = "linux")]
fn input() -> Check {
    let c = |ok, detail: &str| check("input", "Can type and move the mouse", ok, detail);
    match std::fs::OpenOptions::new().write(true).open("/dev/uinput") {
        Ok(_) => c(true, "keys, hotkeys and the touchpad work"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Check { fix: "sudo modprobe uinput".into(), ..c(false, "the uinput kernel module isn't loaded: hotkeys and the touchpad don't work") },
        Err(_) => Check { fix: UINPUT_FIX.into(), ..c(false, "this user may not use /dev/uinput: hotkeys and the touchpad don't work") },
    }
}

/// The same rule as packaging/linux/60-mira-uinput.rules.
#[cfg(target_os = "linux")]
const UINPUT_FIX: &str = r#"echo 'KERNEL=="uinput", SUBSYSTEM=="misc", OPTIONS+="static_node=uinput", TAG+="uaccess"' | sudo tee /etc/udev/rules.d/60-mira-uinput.rules
sudo modprobe uinput
sudo udevadm control --reload && sudo udevadm trigger --name-match=uinput"#;

#[cfg(target_os = "macos")]
fn input() -> Check {
    check("input", "Can type and move the mouse", true, "if keys do nothing, allow Mira in System Settings → Privacy & Security → Accessibility")
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn input() -> Check {
    check("input", "Can type and move the mouse", true, "keys, hotkeys and the touchpad work")
}

fn network(lan: bool, port: u16) -> Check {
    let c = |ok, detail: String| check("network", "Reachable over Wi-Fi", ok, detail);
    if !lan {
        return Check { optional: true, ..c(false, "off, or this PC has no network: phones connect by USB cable only".into()) };
    }
    if let Some(w) = crate::winnet::warning() {
        return Check { page: "/devices", ..c(false, w) };
    }
    match firewall(port) {
        // Whether the port is open can't be read without root.
        Some((name, fix)) => Check { optional: true, fix, ..c(true, format!("{name} is on. If a phone can't find this PC, let port {port} through:")) },
        None => c(true, "phones on the same network can connect".into()),
    }
}

#[cfg(target_os = "linux")]
fn firewall(port: u16) -> Option<(&'static str, String)> {
    let active = |unit: &str| std::process::Command::new("systemctl").args(["is-active", "--quiet", unit]).status().is_ok_and(|s| s.success());
    if std::fs::read_to_string("/etc/ufw/ufw.conf").is_ok_and(|s| s.lines().any(|l| l.trim().eq_ignore_ascii_case("ENABLED=yes"))) {
        return Some(("The ufw firewall", format!("sudo ufw allow {port}/tcp")));
    }
    if active("firewalld") {
        return Some(("The firewalld firewall", format!("sudo firewall-cmd --permanent --add-port={port}/tcp && sudo firewall-cmd --reload")));
    }
    None
}

#[cfg(not(target_os = "linux"))]
fn firewall(_: u16) -> Option<(&'static str, String)> {
    None
}

#[cfg(target_os = "linux")]
fn camera() -> Option<Check> {
    let there = std::fs::read_dir("/sys/class/video4linux")
        .into_iter()
        .flatten()
        .flatten()
        .any(|d| std::fs::read_to_string(d.path().join("name")).is_ok_and(|n| n.contains("Mira")));
    Some(Check {
        optional: true,
        fix: if there { String::new() } else { "# install v4l2loopback (v4l2loopback-dkms) from your distribution, then:\nsudo modprobe v4l2loopback exclusive_caps=1 card_label=\"Mira Phone Camera\"".into() },
        ..check("camera", "Phone as a webcam", there, if there { "ready" } else { "needs the v4l2loopback kernel module" })
    })
}

#[cfg(windows)]
fn camera() -> Option<Check> {
    use mira_platform::vcam::Status;
    let (ok, detail, fix) = match mira_platform::vcam::status() {
        Status::Ready { .. } => (true, "ready".to_string(), ""),
        Status::NotRegistered => (false, "the camera isn't registered with Windows yet".into(), "mirad vcam register"),
        Status::Unavailable(why) => (false, why.to_string(), ""),
    };
    Some(Check { optional: true, fix: fix.into(), ..check("camera", "Phone as a webcam", ok, detail) })
}

#[cfg(not(any(target_os = "linux", windows)))]
fn camera() -> Option<Check> {
    None
}

/// `mirad setup`.
pub fn cli(admin: std::net::SocketAddr) -> anyhow::Result<()> {
    let (status, v) = crate::pairing::http(admin, "GET", "/api/setup", None)?;
    if status != 200 {
        anyhow::bail!("{}", v["error"].as_str().unwrap_or("failed"));
    }
    for c in v["checks"].as_array().into_iter().flatten() {
        let (ok, optional) = (c["ok"] == true, c["optional"] == true);
        let mark = if ok { "ok  " } else if optional { "    " } else { "TODO" };
        println!("{mark} {}: {}", c["name"].as_str().unwrap_or(""), c["detail"].as_str().unwrap_or(""));
        for l in c["fix"].as_str().unwrap_or("").lines() {
            println!("       {l}");
        }
    }
    Ok(())
}
