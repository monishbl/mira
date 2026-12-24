//! Home Assistant, live over its WebSocket API: states arrive as they
//! change (nothing is polled). Configured in the admin panel; nothing
//! connects until then.
//!
//! Tiles bind with `ha:<entity_id>`. What they show depends on the tile:
//! a toggle or button is lit while the entity is on (on / open / playing /
//! unlocked…), a slider shows and sets its level (brightness, position,
//! volume, temperature…), a display shows its value with the unit.

use crate::config::{HaCfg, Trigger};
use crate::hub::Hub;
use anyhow::{Context, Result, anyhow, bail};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{Message, protocol::Role};
use tracing::{info, warn};

#[derive(Clone, Debug, PartialEq, Default)]
pub struct HaEntity {
    pub state: String,
    pub name: String,
    /// "°C", "%", "kWh"…
    pub unit: String,
    /// "door", "motion"… (sensors)
    pub class: String,
    /// What a slider shows, 0 to 1; None: nothing to slide.
    pub level: Option<f32>,
    /// The values a slider's ends stand for (number, climate).
    pub range: (f32, f32),
}

/// What the admin panel says about the connection.
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize)]
pub struct HaStatus {
    pub connected: bool,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct HomeAssistant {
    pub entities: watch::Sender<BTreeMap<String, HaEntity>>,
    pub status: watch::Sender<HaStatus>,
    /// Sliders being moved: the newest value not sent yet, while one is
    /// on its way.
    sliding: Mutex<HashMap<String, Option<f32>>>,
}

/// `light.toggle` -> ("light", "toggle")
pub fn split_service(s: &str) -> Option<(&str, &str)> {
    let (d, v) = s.split_once('.')?;
    (!d.is_empty() && !v.is_empty()).then_some((d, v))
}

pub fn ha_on(state: &str) -> bool {
    matches!(state, "on" | "open" | "opening" | "playing" | "unlocked" | "home" | "active")
}

fn gone(state: &str) -> bool {
    matches!(state, "unavailable" | "unknown" | "")
}

fn num(v: &Value) -> Option<f32> {
    v.as_f64().map(|n| n as f32)
}

fn entity(v: &Value) -> Option<(String, HaEntity)> {
    let id = v["entity_id"].as_str()?.to_string();
    let (a, state) = (&v["attributes"], v["state"].as_str().unwrap_or_default().to_string());
    let text = |k: &str| a[k].as_str().unwrap_or_default().to_string();
    let domain = id.split('.').next().unwrap_or_default();
    let mut range = (0.0, 1.0);
    let within = |v: Option<f32>, (lo, hi): (f32, f32)| v.filter(|_| hi > lo).map(|v| ((v - lo) / (hi - lo)).clamp(0.0, 1.0));
    let level = match domain {
        "light" => {
            // A light that only switches has nothing to slide.
            let dims = a["supported_color_modes"].as_array().is_some_and(|m| m.iter().any(|m| m != "onoff"));
            dims.then(|| if state == "on" { num(&a["brightness"]).unwrap_or(255.0) / 255.0 } else { 0.0 })
        }
        "cover" => num(&a["current_position"]).map(|p| p / 100.0),
        "fan" => num(&a["percentage"]).map(|p| if state == "on" { p / 100.0 } else { 0.0 }),
        "media_player" => num(&a["volume_level"]),
        "number" | "input_number" => {
            range = (num(&a["min"]).unwrap_or(0.0), num(&a["max"]).unwrap_or(100.0));
            within(state.parse().ok(), range)
        }
        "climate" => {
            range = (num(&a["min_temp"]).unwrap_or(7.0), num(&a["max_temp"]).unwrap_or(35.0));
            within(num(&a["temperature"]), range)
        }
        _ => None,
    };
    let e = HaEntity {
        name: a["friendly_name"].as_str().unwrap_or(&id).to_string(),
        unit: text("unit_of_measurement"),
        class: text("device_class"),
        state,
        level: level.map(|l| l.clamp(0.0, 1.0)),
        range,
    };
    Some((id, e))
}

/// The service call that moves `id`'s slider to `v` (0 to 1).
fn slide_call(id: &str, e: &HaEntity, v: f32) -> Option<(&'static str, Value)> {
    let v = v.clamp(0.0, 1.0);
    let pct = (v * 100.0).round() as i64;
    let (lo, hi) = e.range;
    let value = |step: f32| ((lo + v * (hi - lo)) / step).round() * step;
    Some(match id.split('.').next()? {
        "light" if pct == 0 => ("light.turn_off", json!({})),
        "light" => ("light.turn_on", json!({ "brightness_pct": pct })),
        "cover" => ("cover.set_cover_position", json!({ "position": pct })),
        "fan" => ("fan.set_percentage", json!({ "percentage": pct })),
        "media_player" => ("media_player.volume_set", json!({ "volume_level": pct as f64 / 100.0 })),
        "number" => ("number.set_value", json!({ "value": value(step(lo, hi)) })),
        "input_number" => ("input_number.set_value", json!({ "value": value(step(lo, hi)) })),
        "climate" => ("climate.set_temperature", json!({ "temperature": value(0.5) })),
        _ => return None,
    })
}

/// Whole numbers, unless the range is too small for them.
fn step(lo: f32, hi: f32) -> f32 {
    if hi - lo > 20.0 { 1.0 } else { 0.1 }
}

impl HaEntity {
    /// What a display tile shows.
    pub fn text(&self, id: &str) -> String {
        let on = self.state == "on";
        if gone(&self.state) {
            return "–".into();
        }
        if id.starts_with("binary_sensor.") {
            return match (self.class.as_str(), on) {
                ("door" | "window" | "garage_door" | "opening", true) => "Open",
                ("door" | "window" | "garage_door" | "opening", false) => "Closed",
                ("motion" | "occupancy" | "presence" | "smoke" | "gas" | "moisture", true) => "Detected",
                ("motion" | "occupancy" | "presence" | "smoke" | "gas" | "moisture", false) => "Clear",
                (_, true) => "On",
                (_, false) => "Off",
            }
            .into();
        }
        let state = match self.state.as_str() {
            "home" => "Home",
            "not_home" => "Away",
            s => s,
        };
        if self.unit.is_empty() { state.to_string() } else { format!("{state} {}", self.unit) }
    }

    /// Worth offering as a display tile: readings, doors, people. (Home
    /// Assistant has hundreds of internal sensors without either.)
    pub fn readable(&self, id: &str) -> bool {
        match id.split('.').next().unwrap_or_default() {
            "sensor" => !self.unit.is_empty(),
            "binary_sensor" => !self.class.is_empty(),
            "person" => true,
            _ => false,
        }
    }
}

/// Does a changed state fire `t`? `from` None = the entity just appeared.
pub fn trigger_matches(t: &Trigger, id: &str, from: &str, to: &str) -> bool {
    let Trigger::HomeAssistant { entity, to: want, above, below } = t else { return false };
    if entity != id || from == to || gone(from) || gone(to) {
        return false;
    }
    if above.is_some() || below.is_some() {
        let (Ok(a), Ok(b)) = (from.parse::<f64>(), to.parse::<f64>()) else { return false };
        return above.is_some_and(|x| a <= x && b > x) || below.is_some_and(|x| a >= x && b < x);
    }
    want.trim().is_empty() || want.trim().eq_ignore_ascii_case(to)
}

impl HomeAssistant {
    pub async fn call(&self, http: &crate::net::Net, cfg: &HaCfg, service: &str, entity: Option<&str>, data: &Value) -> Result<()> {
        let (domain, svc) = split_service(service).ok_or_else(|| anyhow!("service must look like light.toggle"))?;
        let mut body = if data.is_object() { data.clone() } else { json!({}) };
        if let Some(e) = entity {
            body["entity_id"] = json!(e);
        }
        let url = format!("{}/api/services/{domain}/{svc}", cfg.url.trim_end_matches('/'));
        let r = http.post(url).bearer_auth(&cfg.token).json(&body).send().await.map_err(|_| anyhow!("Home Assistant can't be reached"))?;
        match r.status().as_u16() {
            200..=299 => Ok(()),
            401 | 403 => bail!("Home Assistant refused Mira's token: make a new one"),
            400 | 404 => bail!("Home Assistant doesn't know {service}"),
            s => bail!("Home Assistant answered {s}"),
        }
    }

    /// A slider moved. While one value is on its way only the newest waits:
    /// a drag must not queue up dozens of calls.
    pub fn slide(self: &Arc<Self>, hub: &Arc<Hub>, id: &str, v: f32) {
        let mut s = self.sliding.lock().unwrap();
        if let Some(next) = s.get_mut(id) {
            *next = Some(v);
            return;
        }
        s.insert(id.to_string(), Some(v));
        drop(s);
        let (ha, hub, id) = (self.clone(), hub.clone(), id.to_string());
        tokio::spawn(async move {
            loop {
                let v = {
                    let mut s = ha.sliding.lock().unwrap();
                    match s.get_mut(&id).and_then(Option::take) {
                        Some(v) => v,
                        None => {
                            s.remove(&id);
                            return;
                        }
                    }
                };
                let e = ha.entities.borrow().get(&id).cloned().unwrap_or_default();
                let cfg = hub.config.borrow().integrations.home_assistant.clone();
                if let (Some((service, data)), Some(cfg)) = (slide_call(&id, &e, v), cfg)
                    && let Err(e) = ha.call(&hub.http, &cfg, service, Some(&id), &data).await
                {
                    hub.toast(crate::net::explain(&e));
                }
            }
        });
    }

    fn set_status(&self, connected: bool, error: Option<String>) {
        self.status.send_if_modified(|s| {
            let new = HaStatus { connected, error };
            let changed = *s != new;
            *s = new;
            changed
        });
    }

    pub fn spawn(self: Arc<Self>, hub: Arc<Hub>) {
        tokio::spawn(async move {
            let mut cfg_rx = hub.config.subscribe();
            let mut wait = 1;
            loop {
                let cfg = cfg_rx.borrow_and_update().integrations.home_assistant.clone();
                if let Some(c) = &cfg {
                    let started = std::time::Instant::now();
                    if let Err(e) = self.session(&hub, c, &mut cfg_rx).await {
                        let e = crate::net::explain(&e);
                        if self.status.borrow().error.as_deref() != Some(e.as_str()) {
                            warn!("Home Assistant: {e}");
                        }
                        self.set_status(false, Some(e));
                        // The tiles keep their last state for a short drop.
                        wait = if started.elapsed() > Duration::from_secs(60) { 1 } else { (wait * 2).min(60) };
                    } else {
                        wait = 1; // settings changed
                    }
                }
                let current = hub.config.borrow().integrations.home_assistant.clone();
                if current.is_none() {
                    self.set_status(false, None);
                    if !self.entities.borrow().is_empty() {
                        self.entities.send_replace(BTreeMap::new());
                    }
                }
                if current != cfg {
                    continue;
                }
                let retry = if cfg.is_some() { Duration::from_secs(wait) } else { Duration::from_secs(3600) };
                let _ = tokio::time::timeout(retry, async {
                    while cfg_rx.changed().await.is_ok() {
                        if cfg_rx.borrow().integrations.home_assistant != cfg {
                            return;
                        }
                    }
                })
                .await;
            }
        });
    }

    /// One connection, until it breaks (Err) or the settings change (Ok).
    async fn session(&self, hub: &Hub, cfg: &HaCfg, cfg_rx: &mut watch::Receiver<Arc<crate::config::Config>>) -> Result<()> {
        // Through the HTTP client, so https addresses work like http ones.
        let r = hub
            .http
            .get(format!("{}/api/websocket", cfg.url.trim_end_matches('/')))
            .header("connection", "Upgrade")
            .header("upgrade", "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", tokio_tungstenite::tungstenite::handshake::client::generate_key())
            .send()
            .await
            .map_err(|_| anyhow!("can't be reached at this address"))?;
        if r.status().as_u16() != 101 {
            bail!("answered {} instead of opening a live connection", r.status());
        }
        let io = r.upgrade().await.context("opening the live connection")?;
        let mut ws = WebSocketStream::from_raw_socket(io, Role::Client, None).await;

        let soon = Duration::from_secs(10);
        let hello = tokio::time::timeout(soon, next(&mut ws)).await.context("no answer")??;
        if hello["type"] == "auth_required" {
            ws.send(Message::text(json!({ "type": "auth", "access_token": cfg.token }).to_string())).await?;
            let a = tokio::time::timeout(soon, next(&mut ws)).await.context("no answer")??;
            if a["type"] != "auth_ok" {
                bail!("refused the token: make a new one in Home Assistant and paste it here");
            }
        }
        // Changes first, then everything: nothing falls in between.
        ws.send(Message::text(json!({ "id": 1, "type": "subscribe_events", "event_type": "state_changed" }).to_string())).await?;
        ws.send(Message::text(json!({ "id": 2, "type": "get_states" }).to_string())).await?;
        info!("connected to Home Assistant");

        let mut all: Option<BTreeMap<String, HaEntity>> = None;
        let mut early: Vec<Value> = Vec::new();
        let mut dirty = false;
        let mut flush = tokio::time::interval(Duration::from_millis(100));
        flush.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut ping = tokio::time::interval(Duration::from_secs(30));
        ping.tick().await;
        let (mut id, mut heard) = (2u64, true);
        loop {
            tokio::select! {
                m = next(&mut ws) => {
                    let m = m?;
                    heard = true;
                    match (m["type"].as_str(), m["id"].as_u64()) {
                        (Some("event"), Some(1)) => {
                            let d = m["event"]["data"].clone();
                            match &mut all {
                                Some(map) => dirty |= changed(hub, map, &d),
                                None => early.push(d),
                            }
                        }
                        (Some("result"), Some(2)) => {
                            if m["success"] != true {
                                bail!("didn't list its devices");
                            }
                            let mut map: BTreeMap<_, _> = m["result"].as_array().into_iter().flatten().filter_map(entity).collect();
                            for d in early.drain(..) {
                                changed(hub, &mut map, &d);
                            }
                            all = Some(map);
                            dirty = true;
                            self.set_status(true, None);
                        }
                        _ => {}
                    }
                }
                // A busy home changes something many times a second.
                _ = flush.tick(), if dirty => {
                    dirty = false;
                    if let Some(map) = &all {
                        self.entities.send_if_modified(|cur| {
                            let new = cur != map;
                            if new { cur.clone_from(map); }
                            new
                        });
                    }
                }
                _ = ping.tick() => {
                    if !heard {
                        bail!("stopped answering");
                    }
                    heard = false;
                    id += 1;
                    ws.send(Message::text(json!({ "id": id, "type": "ping" }).to_string())).await?;
                }
                r = cfg_rx.changed() => {
                    if r.is_err() || cfg_rx.borrow().integrations.home_assistant.as_ref() != Some(cfg) {
                        let _ = ws.close(None).await;
                        return Ok(());
                    }
                }
            }
        }
    }
}

/// Applies one `state_changed` and tells the automations that wait for it.
fn changed(hub: &Hub, map: &mut BTreeMap<String, HaEntity>, d: &Value) -> bool {
    let Some(id) = d["entity_id"].as_str() else { return false };
    let Some((id, new)) = entity(&d["new_state"]) else { return map.remove(id).is_some() };
    let old = map.insert(id.clone(), new.clone());
    let from = old.as_ref().map(|o| o.state.clone()).unwrap_or_default();
    if hub.config.borrow().rules.iter().any(|r| r.enabled && trigger_matches(&r.trigger, &id, &from, &new.state)) {
        crate::rules::happen(crate::rules::Happening::HomeAssistant { id, name: new.name.clone(), from, to: new.state.clone() });
    }
    old.as_ref() != Some(&new)
}

async fn next<S>(ws: &mut WebSocketStream<S>) -> Result<Value>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(t))) => return Ok(serde_json::from_str(&t)?),
            Some(Ok(Message::Close(_))) | None => bail!("closed the connection"),
            Some(Ok(_)) => continue,
            Some(Err(e)) => return Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(id: &str, state: &str, attributes: Value) -> HaEntity {
        entity(&json!({ "entity_id": id, "state": state, "attributes": attributes })).unwrap().1
    }

    #[test]
    fn levels_and_slider_calls() {
        let modes = json!(["brightness"]);
        assert_eq!(e("light.a", "on", json!({ "supported_color_modes": modes, "brightness": 51 })).level, Some(0.2));
        assert_eq!(e("light.a", "off", json!({ "supported_color_modes": modes })).level, Some(0.0));
        assert_eq!(e("light.b", "on", json!({ "supported_color_modes": ["onoff"] })).level, None);
        let c = e("climate.x", "heat", json!({ "min_temp": 5, "max_temp": 30, "temperature": 17.5 }));
        assert_eq!(c.level, Some(0.5));
        assert_eq!(slide_call("climate.x", &c, 0.5), Some(("climate.set_temperature", json!({ "temperature": 17.5 }))));
        let l = HaEntity::default();
        assert_eq!(slide_call("light.a", &l, 0.0), Some(("light.turn_off", json!({}))));
        assert_eq!(slide_call("light.a", &l, 0.42), Some(("light.turn_on", json!({ "brightness_pct": 42 }))));
        assert_eq!(slide_call("sensor.a", &l, 0.4), None);
    }

    #[test]
    fn services_and_on_states() {
        assert_eq!(split_service("light.toggle"), Some(("light", "toggle")));
        assert_eq!(split_service("toggle"), None);
        assert!(ha_on("on") && ha_on("playing") && !ha_on("off") && !ha_on("unavailable"));
    }

    #[test]
    fn display_text() {
        assert_eq!(e("sensor.t", "21.5", json!({ "unit_of_measurement": "°C" })).text("sensor.t"), "21.5 °C");
        assert_eq!(e("binary_sensor.d", "on", json!({ "device_class": "door" })).text("binary_sensor.d"), "Open");
        assert_eq!(e("sensor.t", "unavailable", json!({})).text("sensor.t"), "–");
    }

    #[test]
    fn triggers_need_a_real_change() {
        let t = |to: &str, above, below| Trigger::HomeAssistant { entity: "sensor.a".into(), to: to.into(), above, below };
        assert!(trigger_matches(&t("on", None, None), "sensor.a", "off", "on"));
        assert!(!trigger_matches(&t("on", None, None), "sensor.b", "off", "on"));
        // Home Assistant restarting isn't somebody opening the door.
        assert!(!trigger_matches(&t("on", None, None), "sensor.a", "unavailable", "on"));
        assert!(!trigger_matches(&t("", None, None), "sensor.a", "on", "unavailable"));
        assert!(trigger_matches(&t("", Some(25.0), None), "sensor.a", "24.9", "25.1"));
        assert!(!trigger_matches(&t("", Some(25.0), None), "sensor.a", "25.1", "26"));
        assert!(trigger_matches(&t("", None, Some(5.0)), "sensor.a", "5", "4.5"));
    }

    /// Against a small fake Home Assistant: sign-in, the full list, then a
    /// change; and a refused token.
    #[tokio::test]
    async fn live_connection() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                let light = |s: &str| json!({ "entity_id": "light.desk", "state": s, "attributes": { "friendly_name": "Desk" } });
                ws.send(Message::text(json!({ "type": "auth_required" }).to_string())).await.unwrap();
                let a = next(&mut ws).await.unwrap();
                if a["access_token"] != "good" {
                    ws.send(Message::text(json!({ "type": "auth_invalid" }).to_string())).await.unwrap();
                    continue;
                }
                ws.send(Message::text(json!({ "type": "auth_ok" }).to_string())).await.unwrap();
                assert_eq!(next(&mut ws).await.unwrap()["type"], "subscribe_events");
                assert_eq!(next(&mut ws).await.unwrap()["type"], "get_states");
                ws.send(Message::text(json!({ "id": 2, "type": "result", "success": true, "result": [light("off")] }).to_string())).await.unwrap();
                tokio::time::sleep(Duration::from_millis(300)).await;
                let ev = json!({ "id": 1, "type": "event", "event": { "data": { "entity_id": "light.desk", "new_state": light("on") } } });
                ws.send(Message::text(ev.to_string())).await.unwrap();
                while next(&mut ws).await.is_ok() {}
            }
        });
        let dir = std::env::temp_dir().join(format!("mira-ha-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let hub = Hub::start(dir.join("config.json"), vec![]).await.unwrap();
        let set = |token: &str| {
            let c = HaCfg { url: format!("http://127.0.0.1:{port}/"), token: token.into() };
            hub.update_config(|cfg| { cfg.integrations.home_assistant = Some(c); true }).unwrap();
        };
        set("bad");
        hub.ha.clone().spawn(hub.clone());
        let soon = Duration::from_secs(5);
        let mut st = hub.ha.status.subscribe();
        tokio::time::timeout(soon, st.wait_for(|s| s.error.as_deref().is_some_and(|e| e.contains("token")))).await.unwrap().unwrap();
        set("good");
        let mut en = hub.ha.entities.subscribe();
        tokio::time::timeout(soon, en.wait_for(|m| m.get("light.desk").is_some_and(|l| l.state == "off"))).await.unwrap().unwrap();
        tokio::time::timeout(soon, en.wait_for(|m| m.get("light.desk").is_some_and(|l| l.state == "on"))).await.unwrap().unwrap();
        assert!(hub.ha.status.borrow().connected);
        hub.update_config(|cfg| { cfg.integrations.home_assistant = None; true }).unwrap();
        tokio::time::timeout(soon, en.wait_for(|m| m.is_empty())).await.unwrap().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
