//! Apps and gear the user owns, as feeds for the phone:
//!
//! * `peripherals`: battery levels of mice, keyboards, headsets and pads
//!   (UPower, which also covers Logitech receivers via the kernel driver
//!   Solaar uses; OpenRazer when installed). Event-driven: UPower's signals
//!   wake it; OpenRazer, which has none, is re-read once a minute.
//! * `ets2`: Euro Truck Simulator 2 / American Truck Simulator telemetry
//!   from a local telemetry server (Funbit's ets2-telemetry-server JSON:
//!   `http://127.0.0.1:25555/api/ets2/telemetry`), once a second.
//! * `minecraft`: a Minecraft server's status (Server List Ping over TCP),
//!   every 10 s.
//! * `meeting`: the meeting that's on, with mute / camera / hand / leave
//!   taps (for Smart Stacks; follows [`Hub::meeting`], no polling).
//!
//! Peripherals, telemetry and the server ping run only while one of their
//! widgets is placed on a layout *and* a phone shows a screen with live
//! data (the same signal as PC stats: `WatchStats`). Otherwise they sleep
//! on a wake-up: an idle daemon does nothing here.
//!
//! Logitech G Hub and PowerToys aren't read: they have no public battery
//! API. (HWiNFO's sensors are: see `mira_platform::hwinfo`.)

use crate::config::{Config, MeetingCmd};
use crate::hub::Hub;
use anyhow::{Context, Result, anyhow, bail};
use mira_platform::peripherals::{self, Peripheral};
use mira_proto::{Feed, FeedItem, TileKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const ETS2_DEFAULT: &str = "http://127.0.0.1:25555/api/ets2/telemetry";
pub const MINECRAFT_DEFAULT: &str = "127.0.0.1:25565";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct GamesCfg {
    /// Telemetry server URL (local only); empty: [`ETS2_DEFAULT`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ets2_url: String,
    /// Minecraft server `host[:port]`; empty: [`MINECRAFT_DEFAULT`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub minecraft: String,
}

pub fn spawn(hub: Arc<Hub>) {
    spawn_meeting(hub.clone());
    spawn_peripherals(hub.clone());
    spawn_ets2(hub.clone());
    spawn_minecraft(hub);
}

/// Whether a widget showing `feed` is on any layout (directly or in a
/// Smart Stack).
pub fn placed(cfg: &Config, feed: &str) -> bool {
    fn has(k: &TileKind, feed: &str) -> bool {
        match k {
            TileKind::Feed { feed: f } => f == feed,
            TileKind::Stack { items } => items.iter().any(|i| has(i, feed)),
            _ => false,
        }
    }
    cfg.tiles().any(|t| has(&t.kind, feed))
}

/// A phone (or the admin panel) is looking at live data right now.
fn watched(hub: &Hub) -> bool {
    hub.stats_watchers.load(Relaxed) > 0 || hub.stats_admin.load(Relaxed) + 10 > crate::unix_now()
}

/// `feed`'s widget is placed and someone watches.
pub fn shown(hub: &Hub, feed: &str) -> bool {
    watched(hub) && placed(&hub.config.borrow(), feed)
}

/// Sleeps until `feed`'s widget is placed and someone watches.
async fn wait_for(hub: &Arc<Hub>, feed: &str) {
    let mut cfg = hub.config.subscribe();
    loop {
        let woken = hub.watch_wake.notify.notified();
        tokio::pin!(woken);
        woken.as_mut().enable(); // a wake between the check and the wait counts
        if shown(hub, feed) {
            return;
        }
        tokio::select! {
            _ = woken => {}
            r = cfg.changed() => if r.is_err() { std::future::pending::<()>().await },
        }
    }
}

// ---- meeting -----------------------------------------------------------

fn meeting_feed(s: &crate::meetings::MeetingState) -> Feed {
    let Some(app) = s.app else {
        return Feed { title: "Meeting".into(), status: String::new(), items: vec![] };
    };
    let item = |title: &str, tap: &str, accent: &str| FeedItem {
        title: title.into(),
        tap: Some(tap.into()),
        accent: accent.into(),
        ..Default::default()
    };
    Feed {
        title: app.name().into(),
        status: if s.mic { "In a meeting · mic in use".into() } else { "In a meeting".into() },
        items: vec![
            item("Mute", "mute", ""),
            item("Camera", "camera", ""),
            item("Raise hand", "hand", ""),
            item("Leave", "leave", "red"),
        ],
    }
}

fn spawn_meeting(hub: Arc<Hub>) {
    let h = hub.clone();
    hub.on_feed_tap(
        "meeting",
        Arc::new(move |tap| {
            let h = h.clone();
            Box::pin(async move {
                let cmd = match tap.as_str() {
                    "mute" => MeetingCmd::Mute,
                    "camera" => MeetingCmd::Camera,
                    "hand" => MeetingCmd::Hand,
                    "leave" => MeetingCmd::Leave,
                    _ => bail!("unknown meeting button"),
                };
                crate::meetings::run(&h, cmd, None).await
            })
        }),
    );
    tokio::spawn(async move {
        let mut rx = hub.meeting.subscribe();
        loop {
            let f = meeting_feed(&rx.borrow_and_update());
            hub.set_feed("meeting", f);
            if rx.changed().await.is_err() {
                return;
            }
        }
    });
}

// ---- peripherals ---------------------------------------------------------

pub fn peripherals_feed(list: &[Peripheral]) -> Feed {
    let items: Vec<FeedItem> = list
        .iter()
        .map(|p| {
            let accent = match p.pct {
                _ if p.charging => "green",
                Some(v) if v <= 15.0 => "red",
                Some(v) if v <= 30.0 => "orange",
                _ => "",
            };
            let kind = peripherals::kind_name(p.kind);
            FeedItem {
                title: p.name.clone(),
                sub: if p.charging { format!("{kind} · charging") } else { kind.to_string() },
                trailing: p.pct.map(|v| format!("{v:.0}%")).unwrap_or_default(),
                accent: accent.into(),
                // The kind, for the phone's icon.
                tap: Some(format!("kind:{}", p.kind)),
                image: None,
            }
        })
        .collect();
    let status = match items.len() {
        0 if cfg!(target_os = "linux") => "No wireless devices with a battery".into(),
        0 => "Not available on this PC yet".into(),
        1 => "1 device".into(),
        n => format!("{n} devices"),
    };
    Feed { title: "Batteries".into(), status, items }
}

fn spawn_peripherals(hub: Arc<Hub>) {
    tokio::spawn(async move {
        let mut changes = peripherals::changes().await;
        loop {
            wait_for(&hub, "peripherals").await;
            hub.set_feed("peripherals", peripherals_feed(&peripherals::list().await));
            let signal = async {
                match changes.as_mut() {
                    Some(rx) => rx.recv().await.is_some(),
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                alive = signal => {
                    if !alive {
                        changes = None;
                    }
                    // Devices report a few properties at once: one look.
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                // OpenRazer has no signals; also notices the phone left.
                _ = tokio::time::sleep(Duration::from_secs(60)) => {}
            }
        }
    });
}

// ---- ETS2 / ATS ------------------------------------------------------------

fn ets2_url(cfg: &Config) -> String {
    cfg.integrations.games.as_ref().map(|g| g.ets2_url.trim()).filter(|u| !u.is_empty()).unwrap_or(ETS2_DEFAULT).to_string()
}

/// Only this PC or the LAN: the telemetry server is a local program.
fn local_http(url: &str) -> Result<()> {
    let rest = url.strip_prefix("http://").ok_or_else(|| anyhow!("the telemetry URL must start with http://"))?;
    let ws = format!("ws://{rest}");
    if mira_link::local::may_dial(&ws, false) {
        Ok(())
    } else {
        bail!("the telemetry URL must be this PC or the local network (an IP address)")
    }
}

pub const ETS2_SETUP: &str = "Telemetry server not running";

/// The telemetry server's JSON as the `ets2` feed. Items are keyed by
/// title: Speed, Gear, Fuel, Job (the phone draws a dashboard from them).
pub fn ets2_feed(v: &Value) -> Feed {
    let game = &v["game"];
    let name = match game["gameName"].as_str().unwrap_or("") {
        "ATS" => "American Truck Simulator",
        _ => "Euro Truck Simulator 2",
    };
    if game["connected"].as_bool() != Some(true) {
        return Feed { title: name.into(), status: "Game not running".into(), items: vec![] };
    }
    let mph = game["gameName"].as_str() == Some("ATS");
    let (speed_unit, dist_unit, k) = if mph { ("mph", "mi", 0.621_371) } else { ("km/h", "km", 1.0) };
    let t = &v["truck"];
    let item = |title: &str, trailing: String, sub: String, accent: &str| FeedItem {
        title: title.into(),
        sub,
        trailing,
        accent: accent.into(),
        ..Default::default()
    };
    let mut items = Vec::new();
    let speed = t["speed"].as_f64().unwrap_or(0.0).abs() * k;
    let limit = v["navigation"]["speedLimit"].as_f64().unwrap_or(0.0) * k;
    let over = limit > 0.0 && speed > limit + 2.0;
    items.push(item(
        "Speed",
        format!("{speed:.0}"),
        if limit > 0.0 { format!("{speed_unit} · limit {limit:.0}") } else { speed_unit.into() },
        if over { "red" } else { "" },
    ));
    let g = t["displayedGear"].as_i64().or_else(|| t["gear"].as_i64()).unwrap_or(0);
    let gear = match g {
        0 => "N".to_string(),
        g if g < 0 => format!("R{}", -g),
        g => g.to_string(),
    };
    items.push(item("Gear", gear, format!("{:.0} rpm", t["engineRpm"].as_f64().unwrap_or(0.0)), ""));
    let (fuel, cap) = (t["fuel"].as_f64().unwrap_or(0.0), t["fuelCapacity"].as_f64().unwrap_or(0.0));
    let pct = if cap > 0.0 { (fuel / cap * 100.0).clamp(0.0, 100.0) } else { 0.0 };
    let (fuel_u, fk) = if mph { ("gal", 0.264_172) } else { ("L", 1.0) };
    items.push(item(
        "Fuel",
        format!("{pct:.0}%"),
        format!("{:.0} / {:.0} {fuel_u}", fuel * fk, cap * fk),
        if pct < 10.0 { "red" } else if pct < 20.0 { "orange" } else { "" },
    ));
    let j = &v["job"];
    let (from, to) = (j["sourceCity"].as_str().unwrap_or(""), j["destinationCity"].as_str().unwrap_or(""));
    if !from.is_empty() || !to.is_empty() {
        let left = v["navigation"]["estimatedDistance"].as_f64().unwrap_or(0.0) / 1000.0 * k;
        let income = j["income"].as_i64().unwrap_or(0);
        let cargo = v["trailer"]["name"].as_str().or_else(|| v["cargo"]["cargo"].as_str()).unwrap_or("");
        let mut sub = Vec::new();
        if !cargo.is_empty() {
            sub.push(cargo.to_string());
        }
        if income > 0 {
            sub.push(format!("{}{income}", if mph { "$" } else { "€" }));
        }
        items.push(item("Job", format!("{left:.0} {dist_unit}"), sub.join(" · "), "blue"));
        items.last_mut().unwrap().title = format!("Job: {from} → {to}");
    }
    let status = if game["paused"].as_bool() == Some(true) { "Paused" } else { "Driving" };
    Feed { title: name.into(), status: status.into(), items }
}

async fn ets2_fetch(hub: &Hub, url: &str) -> Result<Value> {
    local_http(url)?;
    let r = hub.http.get(url).timeout(Duration::from_millis(900)).send().await.context(ETS2_SETUP)?;
    Ok(r.error_for_status()?.json().await?)
}

fn spawn_ets2(hub: Arc<Hub>) {
    tokio::spawn(async move {
        loop {
            wait_for(&hub, "ets2").await;
            let url = ets2_url(&hub.config.borrow());
            let ok = match ets2_fetch(&hub, &url).await {
                Ok(v) => {
                    hub.set_feed("ets2", ets2_feed(&v));
                    true
                }
                Err(e) => {
                    let status = if e.to_string().contains("must") { format!("{e}") } else { format!("{ETS2_SETUP} (see Mira's admin panel → Integrations)") };
                    hub.set_feed("ets2", Feed { title: "Truck telemetry".into(), status, items: vec![] });
                    false
                }
            };
            // ≤ 1 Hz while driving; a server that isn't there is asked less.
            tokio::time::sleep(Duration::from_secs(if ok { 1 } else { 5 })).await;
        }
    });
}

// ---- Minecraft -------------------------------------------------------------

fn put_varint(out: &mut Vec<u8>, v: i32) {
    let mut v = v as u32;
    loop {
        if v & !0x7f == 0 {
            out.push(v as u8);
            return;
        }
        out.push((v & 0x7f | 0x80) as u8);
        v >>= 7;
    }
}

async fn read_varint<R: AsyncReadExt + Unpin>(r: &mut R) -> Result<i32> {
    let mut v = 0u32;
    for i in 0..5 {
        let b = r.read_u8().await?;
        v |= ((b & 0x7f) as u32) << (7 * i);
        if b & 0x80 == 0 {
            return Ok(v as i32);
        }
    }
    bail!("bad varint")
}

/// Server List Ping (the server browser's status request). Returns the
/// status JSON.
pub async fn minecraft_ping(addr: &str) -> Result<Value> {
    let (host, port) = match addr.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') || h.ends_with(']') => (h.trim_matches(['[', ']']), p.parse().context("bad port")?),
        _ => (addr, 25565u16),
    };
    let ip: std::net::IpAddr = if host.eq_ignore_ascii_case("localhost") { [127, 0, 0, 1].into() } else { host.parse().context("use the server's IP address")? };
    let io = async {
        let mut s = tokio::net::TcpStream::connect((ip, port)).await?;
        let mut hs = vec![0x00];
        put_varint(&mut hs, -1); // protocol: "any", for a status request
        put_varint(&mut hs, host.len() as i32);
        hs.extend(host.as_bytes());
        hs.extend(port.to_be_bytes());
        put_varint(&mut hs, 1); // next: status
        let mut pkt = Vec::new();
        put_varint(&mut pkt, hs.len() as i32);
        pkt.extend(hs);
        pkt.extend([1, 0x00]); // status request
        s.write_all(&pkt).await?;
        let len = read_varint(&mut s).await?;
        if !(1..=1 << 20).contains(&len) {
            bail!("bad reply");
        }
        let mut body = vec![0; len as usize];
        s.read_exact(&mut body).await?;
        let mut c = std::io::Cursor::new(body);
        if read_varint(&mut c).await? != 0 {
            bail!("bad reply");
        }
        let n = read_varint(&mut c).await? as usize;
        let at = c.position() as usize;
        let body = c.into_inner();
        let json = body.get(at..at + n).ok_or_else(|| anyhow!("short reply"))?;
        Ok::<_, anyhow::Error>(serde_json::from_slice(json)?)
    };
    tokio::time::timeout(Duration::from_secs(3), io).await.map_err(|_| anyhow!("no answer"))?
}

/// Plain text of a chat component (the MOTD), without § colour codes.
fn chat_text(v: &Value) -> String {
    let mut s = String::new();
    fn walk(v: &Value, s: &mut String) {
        match v {
            Value::String(t) => s.push_str(t),
            Value::Object(o) => {
                if let Some(t) = o.get("text") {
                    walk(t, s);
                }
                if let Some(Value::Array(e)) = o.get("extra") {
                    e.iter().for_each(|x| walk(x, s));
                }
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, s)),
            _ => {}
        }
    }
    walk(v, &mut s);
    let mut out = String::new();
    let mut skip = false;
    for ch in s.chars() {
        if skip {
            skip = false;
        } else if ch == '§' {
            skip = true;
        } else {
            out.push(ch);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Status JSON as the `minecraft` feed: the server (MOTD, version,
/// players) first, then who's online.
pub fn minecraft_feed(addr: &str, v: &Value) -> Feed {
    let (online, max) = (v["players"]["online"].as_i64().unwrap_or(0), v["players"]["max"].as_i64().unwrap_or(0));
    let motd = chat_text(&v["description"]);
    let mut items = vec![FeedItem {
        title: if motd.is_empty() { "Minecraft server".into() } else { motd },
        sub: format!("{} · {addr}", v["version"]["name"].as_str().unwrap_or("")),
        trailing: format!("{online}/{max}"),
        accent: "green".into(),
        ..Default::default()
    }];
    for p in v["players"]["sample"].as_array().into_iter().flatten().take(12) {
        if let Some(n) = p["name"].as_str() {
            items.push(FeedItem { title: n.into(), ..Default::default() });
        }
    }
    Feed { title: "Minecraft".into(), status: format!("Online · {online} playing"), items }
}

fn spawn_minecraft(hub: Arc<Hub>) {
    tokio::spawn(async move {
        loop {
            wait_for(&hub, "minecraft").await;
            let addr = {
                let cfg = hub.config.borrow();
                cfg.integrations.games.as_ref().map(|g| g.minecraft.trim()).filter(|a| !a.is_empty()).unwrap_or(MINECRAFT_DEFAULT).to_string()
            };
            let feed = match minecraft_ping(&addr).await {
                Ok(v) => minecraft_feed(&addr, &v),
                Err(e) => Feed {
                    title: "Minecraft".into(),
                    status: "Offline".into(),
                    items: vec![FeedItem {
                        title: "Server not reachable".into(),
                        sub: format!("{addr} · {e}"),
                        accent: "red".into(),
                        ..Default::default()
                    }],
                },
            };
            hub.set_feed("minecraft", feed);
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ets2_dashboard() {
        let v = json!({
            "game": { "connected": true, "paused": false, "gameName": "ETS2" },
            "truck": { "speed": 83.6, "displayedGear": 11, "engineRpm": 1290.4, "fuel": 63.0, "fuelCapacity": 700.0 },
            "trailer": { "name": "Cement" },
            "job": { "sourceCity": "Berlin", "destinationCity": "Praha", "income": 8420 },
            "navigation": { "estimatedDistance": 241500.0, "speedLimit": 80 }
        });
        let f = ets2_feed(&v);
        assert_eq!(f.title, "Euro Truck Simulator 2");
        let by = |t: &str| f.items.iter().find(|i| i.title.starts_with(t)).unwrap().clone();
        assert_eq!((by("Speed").trailing.as_str(), by("Speed").accent.as_str()), ("84", "red"));
        assert_eq!(by("Gear").trailing, "11");
        assert_eq!((by("Fuel").trailing.as_str(), by("Fuel").accent.as_str()), ("9%", "red"));
        let job = by("Job");
        assert_eq!((job.title.as_str(), job.trailing.as_str(), job.sub.as_str()), ("Job: Berlin → Praha", "242 km", "Cement · €8420"));

        let reverse = ets2_feed(&json!({ "game": { "connected": true, "gameName": "ATS" }, "truck": { "speed": -10.0, "displayedGear": -1 } }));
        assert_eq!(reverse.items[0].trailing, "6"); // mph
        assert_eq!(reverse.items[1].trailing, "R1");
        assert!(ets2_feed(&json!({ "game": { "connected": false } })).items.is_empty());
    }

    #[test]
    fn telemetry_must_be_local() {
        assert!(local_http(ETS2_DEFAULT).is_ok());
        assert!(local_http("http://192.168.1.20:25555/api/ets2/telemetry").is_ok());
        assert!(local_http("http://8.8.8.8/x").is_err());
        assert!(local_http("https://example.com/x").is_err());
    }

    #[test]
    fn motd_text() {
        assert_eq!(chat_text(&json!("§aHello §lworld")), "Hello world");
        assert_eq!(chat_text(&json!({ "text": "A", "extra": [{ "text": " B" }, " C"] })), "A B C");
    }

    #[test]
    fn varints() {
        let mut v = Vec::new();
        put_varint(&mut v, 300);
        assert_eq!(v, [0xac, 0x02]);
        v.clear();
        put_varint(&mut v, -1);
        assert_eq!(v, [0xff, 0xff, 0xff, 0xff, 0x0f]);
    }

    /// A fake server answers the status request like a real one.
    #[tokio::test]
    async fn minecraft_status_round_trip() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 256];
            let _ = s.read(&mut buf).await.unwrap();
            let json = br#"{"version":{"name":"1.21.4"},"players":{"max":20,"online":2,"sample":[{"name":"Steve","id":"x"}]},"description":{"text":"My world"}}"#;
            let mut body = vec![0x00];
            put_varint(&mut body, json.len() as i32);
            body.extend(json);
            let mut pkt = Vec::new();
            put_varint(&mut pkt, body.len() as i32);
            pkt.extend(body);
            s.write_all(&pkt).await.unwrap();
        });
        let addr = format!("127.0.0.1:{port}");
        let f = minecraft_feed(&addr, &minecraft_ping(&addr).await.unwrap());
        assert_eq!(f.items[0].title, "My world");
        assert_eq!(f.items[0].trailing, "2/20");
        assert_eq!(f.items[1].title, "Steve");
        assert!(minecraft_ping("mc.example.com").await.is_err(), "names aren't looked up");
    }

    #[test]
    fn batteries() {
        let p = |name: &str, pct: Option<f32>, charging| Peripheral { id: name.into(), name: name.into(), kind: "mouse", pct, charging, source: "upower" };
        let f = peripherals_feed(&[p("MX", Some(12.0), false), p("K", Some(80.0), true), p("H", None, false)]);
        assert_eq!(f.status, "3 devices");
        assert_eq!((f.items[0].trailing.as_str(), f.items[0].accent.as_str()), ("12%", "red"));
        assert_eq!((f.items[1].sub.as_str(), f.items[1].accent.as_str()), ("Mouse · charging", "green"));
        assert_eq!(f.items[2].trailing, "");
    }

    #[test]
    fn placed_looks_inside_stacks() {
        let mut cfg = Config::starter();
        assert!(!placed(&cfg, "ets2"));
        let page = &mut cfg.layouts.get_mut("phone").unwrap().pages[0];
        let mut t = page.tiles[0].clone();
        t.id = "s".into();
        t.kind = TileKind::Stack { items: vec![TileKind::NowPlaying, TileKind::Feed { feed: "ets2".into() }] };
        page.tiles.push(t);
        assert!(placed(&cfg, "ets2"));
        assert!(!placed(&cfg, "minecraft"));
    }
}
