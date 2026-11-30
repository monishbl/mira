//! Battery levels of wireless mice, keyboards, headsets and controllers.
//!
//! Linux: UPower on the system bus (covers Bluetooth devices, Logitech
//! receivers through the kernel's hid-logitech-hidpp driver, which is what
//! Solaar reads too, PlayStation/Xbox pads, many headsets), plus OpenRazer's
//! session-bus service when it's installed. UPower announces changes, so
//! [`changes`] wakes the caller instead of it polling; OpenRazer has no
//! battery signals and is read when asked.
//!
//! Windows: Logitech G Hub and PowerToys have no public battery API, so
//! nothing is read there yet (an empty list).

/// One battery-powered peripheral.
#[derive(Clone, Debug, PartialEq)]
pub struct Peripheral {
    /// Stable id (UPower object path, or `razer:<serial>`).
    pub id: String,
    pub name: String,
    /// "mouse", "keyboard", "headset", "gamepad", "pen", "phone", "other".
    pub kind: &'static str,
    /// 0..100, if the device reports it.
    pub pct: Option<f32>,
    pub charging: bool,
    /// "upower" or "openrazer".
    pub source: &'static str,
}

/// UPower's device type number as a kind; `None` for what isn't a
/// peripheral (line power, the PC's own battery, UPS, monitors).
pub fn upower_kind(t: u32) -> Option<&'static str> {
    Some(match t {
        5 => "mouse",
        6 => "keyboard",
        12 => "gamepad",
        13 => "pen",
        14 => "mouse", // touchpad
        17 | 19 => "headset",
        18 | 21 => "speaker",
        8 => "phone",
        7 | 9 | 10 | 22 | 26 | 27 | 28 => "other",
        _ => return None,
    })
}

/// A UPower device as a peripheral: `power_supply` devices power the PC
/// itself (its battery), so they're left to the Battery stat.
pub fn from_upower(id: &str, kind: u32, power_supply: bool, present: bool, model: &str, pct: f64, state: u32) -> Option<Peripheral> {
    if power_supply || !present {
        return None;
    }
    let kind = upower_kind(kind)?;
    let name = if model.trim().is_empty() { kind_name(kind).to_string() } else { model.trim().to_string() };
    Some(Peripheral {
        id: id.to_string(),
        name,
        kind,
        // 0 with state "unknown" is how UPower says it has no level.
        pct: (pct > 0.0 || state != 0).then_some(pct.clamp(0.0, 100.0) as f32),
        // 1 charging, 4 fully charged, 5 pending charge.
        charging: matches!(state, 1 | 4 | 5),
        source: "upower",
    })
}

/// OpenRazer's device type string as a kind.
pub fn razer_kind(t: &str) -> &'static str {
    match t.to_ascii_lowercase().as_str() {
        "mouse" | "mousemat" => "mouse",
        "keyboard" | "keypad" => "keyboard",
        "headset" => "headset",
        "gamepad" | "controller" => "gamepad",
        _ => "other",
    }
}

pub fn kind_name(kind: &str) -> &'static str {
    match kind {
        "mouse" => "Mouse",
        "keyboard" => "Keyboard",
        "headset" => "Headset",
        "speaker" => "Speaker",
        "gamepad" => "Controller",
        "pen" => "Pen",
        "phone" => "Phone",
        _ => "Device",
    }
}

/// Every peripheral with a battery now (UPower and OpenRazer together; a
/// Razer device seen by both is listed once, from OpenRazer).
pub async fn list() -> Vec<Peripheral> {
    #[cfg(target_os = "linux")]
    {
        let (up, razer) = tokio::join!(linux::upower(), linux::razer());
        let razer = razer.unwrap_or_default();
        let mut out: Vec<Peripheral> = up
            .unwrap_or_default()
            .into_iter()
            .filter(|p| !razer.iter().any(|r| r.name.eq_ignore_ascii_case(&p.name)))
            .collect();
        out.extend(razer);
        out.sort_by(|a, b| (a.kind, &a.name).cmp(&(b.kind, &b.name)));
        out
    }
    #[cfg(not(target_os = "linux"))]
    {
        Vec::new()
    }
}

/// Wakes (one message per burst) whenever UPower reports a change: a
/// device added or removed, a level or charging state that moved. `None`:
/// no UPower here (the caller falls back to an occasional look).
pub async fn changes() -> Option<tokio::sync::mpsc::Receiver<()>> {
    #[cfg(target_os = "linux")]
    {
        linux::changes().await
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use futures::StreamExt;
    use std::collections::HashMap;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue};
    use zbus::{Connection, MatchRule, MessageStream, Proxy};

    const UPOWER: &str = "org.freedesktop.UPower";

    async fn system() -> Option<Connection> {
        static C: tokio::sync::OnceCell<Option<Connection>> = tokio::sync::OnceCell::const_new();
        C.get_or_init(|| async { Connection::system().await.ok() }).await.clone()
    }

    async fn session() -> Option<Connection> {
        static C: tokio::sync::OnceCell<Option<Connection>> = tokio::sync::OnceCell::const_new();
        C.get_or_init(|| async { Connection::session().await.ok() }).await.clone()
    }

    async fn proxy<'a>(conn: &Connection, dest: &'a str, path: String, iface: &'a str) -> Option<Proxy<'a>> {
        zbus::proxy::Builder::<Proxy>::new(conn)
            .destination(dest)
            .ok()?
            .path(path)
            .ok()?
            .interface(iface)
            .ok()?
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await
            .ok()
    }

    pub async fn upower() -> Option<Vec<Peripheral>> {
        let conn = system().await?;
        let up = proxy(&conn, UPOWER, "/org/freedesktop/UPower".into(), UPOWER).await?;
        let paths: Vec<OwnedObjectPath> = up.call("EnumerateDevices", &()).await.ok()?;
        let mut out = Vec::new();
        for p in paths {
            let props = zbus::fdo::PropertiesProxy::builder(&conn)
                .destination(UPOWER)
                .ok()?
                .path(p.clone())
                .ok()?
                .cache_properties(zbus::proxy::CacheProperties::No)
                .build()
                .await
                .ok()?;
            let Ok(iface) = zbus::names::InterfaceName::try_from("org.freedesktop.UPower.Device") else { continue };
            let Ok(all) = props.get_all(iface).await else { continue };
            let all: HashMap<String, OwnedValue> = all.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
            let u32_of = |k: &str| all.get(k).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
            let bool_of = |k: &str, d: bool| all.get(k).and_then(|v| bool::try_from(v).ok()).unwrap_or(d);
            let model = all.get("Model").and_then(|v| <&str>::try_from(v).ok()).unwrap_or("").to_string();
            let pct = all.get("Percentage").and_then(|v| f64::try_from(v).ok()).unwrap_or(0.0);
            if let Some(d) = from_upower(
                p.as_str(),
                u32_of("Type"),
                bool_of("PowerSupply", true),
                bool_of("IsPresent", true),
                &model,
                pct,
                u32_of("State"),
            ) {
                out.push(d);
            }
        }
        Some(out)
    }

    pub async fn razer() -> Option<Vec<Peripheral>> {
        let conn = session().await?;
        let devices = proxy(&conn, "org.razer", "/org/razer".into(), "razer.devices").await?;
        let serials: Vec<String> = devices.call("getDevices", &()).await.ok()?;
        let mut out = Vec::new();
        for s in serials {
            let path = format!("/org/razer/device/{s}");
            let Some(power) = proxy(&conn, "org.razer", path.clone(), "razer.device.power").await else { continue };
            // Wired-only devices have no battery methods.
            let Ok(pct) = power.call::<_, _, f64>("getBattery", &()).await else { continue };
            let charging = power.call::<_, _, bool>("isCharging", &()).await.unwrap_or(false);
            let misc = proxy(&conn, "org.razer", path, "razer.device.misc").await;
            let (name, kind) = match misc {
                Some(m) => (
                    m.call::<_, _, String>("getDeviceName", &()).await.unwrap_or_default(),
                    m.call::<_, _, String>("getDeviceType", &()).await.unwrap_or_default(),
                ),
                None => (String::new(), String::new()),
            };
            let kind = razer_kind(&kind);
            out.push(Peripheral {
                id: format!("razer:{s}"),
                name: if name.is_empty() { kind_name(kind).into() } else { name },
                kind,
                pct: Some(pct.clamp(0.0, 100.0) as f32),
                charging,
                source: "openrazer",
            });
        }
        Some(out)
    }

    pub async fn changes() -> Option<tokio::sync::mpsc::Receiver<()>> {
        let conn = system().await?;
        let rule = MatchRule::builder().msg_type(zbus::message::Type::Signal).sender(UPOWER).ok()?.build();
        let mut s = MessageStream::for_match_rule(rule, &conn, Some(16)).await.ok()?;
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        tokio::spawn(async move {
            while s.next().await.is_some() {
                // A full channel already holds a wake: bursts coalesce.
                if tx.is_closed() {
                    return;
                }
                let _ = tx.try_send(());
            }
        });
        Some(rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upower_devices() {
        let m = from_upower("/d/mouse", 5, false, true, "MX Master 3", 85.0, 2).unwrap();
        assert_eq!((m.kind, m.name.as_str(), m.pct, m.charging), ("mouse", "MX Master 3", Some(85.0), false));
        let h = from_upower("/d/h", 17, false, true, "", 40.0, 1).unwrap();
        assert_eq!((h.kind, h.name.as_str(), h.charging), ("headset", "Headset", true));
        // The PC's own battery, line power, a monitor: not peripherals.
        assert!(from_upower("/d/bat", 2, true, true, "BAT0", 50.0, 2).is_none());
        assert!(from_upower("/d/ac", 1, true, true, "", 0.0, 0).is_none());
        assert!(from_upower("/d/mon", 4, false, true, "", 0.0, 0).is_none());
        // Gone, or no level known.
        assert!(from_upower("/d/k", 6, false, false, "K380", 50.0, 2).is_none());
        assert_eq!(from_upower("/d/k", 6, false, true, "K380", 0.0, 0).unwrap().pct, None);
    }

    #[test]
    fn razer_kinds() {
        assert_eq!(razer_kind("mouse"), "mouse");
        assert_eq!(razer_kind("Headset"), "headset");
        assert_eq!(razer_kind("mug"), "other");
    }
}
