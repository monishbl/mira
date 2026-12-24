//! MQTT (E8): publish from buttons and rules, bind tiles to topics
//! (`mqtt:<topic>`), and trigger rules on messages.
//!
//! Subscribes only to the topics tiles and rules use, and reconnects
//! whenever those (or the broker settings) change.

use crate::config::{Config, Trigger};
use crate::hub::{Hub, HubEvent};
use anyhow::{Result, anyhow};
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tracing::{info, warn};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MqttCfg {
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    /// Show this PC in Home Assistant (MQTT discovery): phone, meeting and
    /// OBS states, and a switch per mode.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub discovery: bool,
}

fn default_port() -> u16 {
    1883
}

#[derive(Default)]
pub struct Mqtt {
    client: Mutex<Option<AsyncClient>>,
    /// Last payload per topic.
    pub values: watch::Sender<HashMap<String, String>>,
    pub connected: watch::Sender<bool>,
}

/// MQTT topic filter match with `+` and `#`.
pub fn topic_matches(filter: &str, topic: &str) -> bool {
    let mut f = filter.split('/');
    let mut t = topic.split('/');
    loop {
        match (f.next(), t.next()) {
            (Some("#"), _) => return true,
            (Some("+"), Some(_)) => {}
            (Some(a), Some(b)) if a == b => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// "ON"/"true"/"1"/"open" → on; "OFF"/"false"/"0"/"closed" → off.
pub fn truthy(p: &str) -> Option<bool> {
    match p.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "open" | "yes" | "home" => Some(true),
        "off" | "false" | "0" | "closed" | "no" | "not_home" => Some(false),
        _ => None,
    }
}

/// Topics referenced by tiles (`mqtt:` binds) and rules.
pub fn wanted_topics(cfg: &Config) -> BTreeSet<String> {
    let mut s: BTreeSet<String> = cfg
        .tiles()
        .filter_map(|t| t.bind.as_deref()?.strip_prefix("mqtt:").map(String::from))
        .collect();
    for r in &cfg.rules {
        if let Trigger::Mqtt { topic, .. } = &r.trigger {
            s.insert(topic.clone());
        }
    }
    s
}

// ---- this PC in Home Assistant ----------------------------------------------------

/// What Mira tells Home Assistant about: (topic, retained config).
fn discovery(node: &str, name: &str, modes: &[crate::config::Mode]) -> Vec<(String, String)> {
    let base = format!("mira/{node}");
    let device = serde_json::json!({ "identifiers": [format!("mira_{node}")], "name": format!("Mira · {name}"), "manufacturer": "Mira", "sw_version": crate::update::VERSION });
    let one = |kind: &str, id: &str, extra: serde_json::Value| {
        let mut c = serde_json::json!({
            "unique_id": format!("mira_{node}_{id}"),
            "state_topic": format!("{base}/state"),
            "availability_topic": format!("{base}/status"),
            "device": device,
        });
        c.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        (format!("homeassistant/{kind}/mira_{node}/{id}/config"), c.to_string())
    };
    let flag = |id: &str, name: &str, class: Option<&str>| {
        let mut e = serde_json::json!({ "name": name, "value_template": format!("{{{{ value_json.{id} }}}}") });
        if let Some(c) = class {
            e["device_class"] = c.into();
        }
        one("binary_sensor", id, e)
    };
    let mut v = vec![
        flag("phone", "Phone connected", Some("connectivity")),
        flag("charging", "Phone charging", Some("battery_charging")),
        flag("meeting", "In a meeting", None),
        flag("recording", "OBS recording", None),
        flag("streaming", "OBS streaming", None),
        one("sensor", "battery", serde_json::json!({ "name": "Phone battery", "device_class": "battery", "unit_of_measurement": "%", "value_template": "{{ value_json.battery }}" })),
    ];
    for m in modes.iter().filter(|m| plain(&m.id)) {
        v.push(one(
            "switch",
            &format!("mode_{}", m.id),
            serde_json::json!({
                "name": format!("Mode {}", m.name),
                "command_topic": format!("{base}/mode/{}/set", m.id),
                "value_template": format!("{{{{ 'ON' if value_json.mode == '{}' else 'OFF' }}}}", m.id),
            }),
        ));
    }
    v
}

/// Fit for a topic (no `/`, `+`, `#`) and a template.
fn plain(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn node_id(host: &str) -> String {
    let n: String = host.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    if n.is_empty() { "pc".into() } else { n }
}

fn state(hub: &Hub) -> String {
    let on = |b: bool| if b { "ON" } else { "OFF" };
    let phone = crate::battery::phones().into_iter().max_by_key(|p| (p.connected, p.at));
    let obs = hub.obs.state.borrow();
    serde_json::json!({
        "phone": on(*crate::dev::phones().borrow() > 0),
        "charging": on(phone.as_ref().is_some_and(|p| p.charging)),
        "battery": phone.map(|p| p.level),
        "meeting": on(hub.meeting.borrow().app.is_some()),
        "recording": on(obs.recording),
        "streaming": on(obs.streaming),
        "mode": hub.mode().unwrap_or_default(),
    })
    .to_string()
}

impl Mqtt {
    pub async fn publish(&self, topic: &str, payload: &str, retain: bool) -> Result<()> {
        let c = self
            .client
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow!("MQTT isn't connected"))?;
        c.publish(topic, QoS::AtLeastOnce, retain, payload.as_bytes().to_vec())
            .await?;
        Ok(())
    }

    pub fn value(&self, topic: &str) -> Option<String> {
        self.values.borrow().get(topic).cloned()
    }
}

pub fn spawn(hub: Arc<Hub>) {
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        let host = crate::hostname();
        let node = node_id(&host);
        // Told to Home Assistant by this mirad: taken back when not wanted.
        let mut told: BTreeSet<String> = BTreeSet::new();
        loop {
            let (cfg, topics, modes) = {
                let c = hub.config.borrow();
                (c.integrations.mqtt.clone(), wanted_topics(&c), c.modes.clone())
            };
            let Some(cfg) = cfg else {
                *hub.mqtt.client.lock().unwrap() = None;
                hub.mqtt.connected.send_replace(false);
                let _ = cfg_rx.changed().await;
                continue;
            };
            let id = format!("mira-{}", std::process::id());
            let mut opts = MqttOptions::new(id, cfg.host.clone(), cfg.port);
            opts.set_keep_alive(Duration::from_secs(30));
            if !cfg.username.is_empty() {
                opts.set_credentials(cfg.username.clone(), cfg.password.clone());
            }
            let (status, commands) = (format!("mira/{node}/status"), format!("mira/{node}/mode/"));
            if cfg.discovery {
                opts.set_last_will(rumqttc::LastWill::new(&status, "offline", QoS::AtLeastOnce, true));
            }
            let mut last_state = String::new();
            let mut tick = tokio::time::interval(Duration::from_secs(2));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let (client, mut ev) = AsyncClient::new(opts, 64);
            *hub.mqtt.client.lock().unwrap() = Some(client.clone());
            let reconnect = loop {
                tokio::select! {
                    r = ev.poll() => match r {
                        Ok(Event::Incoming(Packet::ConnAck(_))) => {
                            info!(host = %cfg.host, topics = topics.len(), "MQTT connected");
                            hub.mqtt.connected.send_replace(true);
                            for t in &topics {
                                let _ = client.subscribe(t.clone(), QoS::AtMostOnce).await;
                            }
                            // Queued from a task: the queue is only
                            // emptied by this loop.
                            let found = if cfg.discovery { discovery(&node, &host, &modes) } else { vec![] };
                            let keep: BTreeSet<String> = found.iter().map(|f| f.0.clone()).collect();
                            let gone: Vec<String> = told.difference(&keep).cloned().collect();
                            told = keep;
                            let (c, status, commands, on) = (client.clone(), status.clone(), commands.clone(), cfg.discovery);
                            tokio::spawn(async move {
                                for t in gone {
                                    let _ = c.publish(t, QoS::AtLeastOnce, true, "").await;
                                }
                                for (t, p) in found {
                                    let _ = c.publish(t, QoS::AtLeastOnce, true, p).await;
                                }
                                if on {
                                    let _ = c.publish(status, QoS::AtLeastOnce, true, "online").await;
                                    let _ = c.subscribe(format!("{commands}+/set"), QoS::AtLeastOnce).await;
                                }
                            });
                            last_state.clear();
                        }
                        Ok(Event::Incoming(Packet::Publish(p))) => {
                            let payload = String::from_utf8_lossy(&p.payload).into_owned();
                            if let Some(mode) = p.topic.strip_prefix(&commands).and_then(|r| r.strip_suffix("/set")) {
                                if cfg.discovery && !p.retain && let Some(on) = truthy(&payload) {
                                    let (hub, mode) = (hub.clone(), mode.to_string());
                                    tokio::spawn(async move {
                                        let op = if on { "on" } else { "off" }.to_string();
                                        if let Err(e) = hub.run(crate::config::Action::Mode { mode, op }).await {
                                            hub.toast(crate::net::explain(&e));
                                        }
                                    });
                                }
                                continue;
                            }
                            hub.mqtt.values.send_modify(|m| { m.insert(p.topic.clone(), payload.clone()); });
                            // A retained message is the old value the broker
                            // sends to whoever subscribes, not news.
                            if !p.retain {
                                let _ = hub.events.send(HubEvent::Mqtt(p.topic.clone(), payload));
                            }
                        }
                        Ok(_) => {}
                        Err(e) => {
                            if *hub.mqtt.connected.borrow() {
                                warn!("MQTT: {e}");
                            }
                            hub.mqtt.connected.send_replace(false);
                            tokio::time::sleep(Duration::from_secs(5)).await;
                        }
                    },
                    _ = tick.tick(), if cfg.discovery && *hub.mqtt.connected.borrow() => {
                        let now = state(&hub);
                        if now != last_state && client.try_publish(format!("mira/{node}/state"), QoS::AtMostOnce, true, now.clone()).is_ok() {
                            last_state = now;
                        }
                    }
                    Ok(()) = cfg_rx.changed() => {
                        let c = hub.config.borrow();
                        if c.integrations.mqtt.as_ref() != Some(&cfg) || wanted_topics(&c) != topics || (cfg.discovery && c.modes != modes) {
                            break true;
                        }
                    }
                }
            };
            if reconnect {
                // A clean goodbye sends no last will.
                if cfg.discovery {
                    let _ = client.try_publish(&status, QoS::AtLeastOnce, true, "offline");
                }
                let _ = client.disconnect().await;
                hub.mqtt.connected.send_replace(false);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_messages() {
        let m = |id: &str| crate::config::Mode { id: id.into(), name: "Focus".into(), icon: None, on: vec![], off: vec![] };
        let d = discovery("my_pc", "my-pc", &[m("focus"), m("bad/id")]);
        assert_eq!(d.len(), 7, "a mode whose id isn't fit for a topic is left out");
        let (t, c) = d.last().unwrap();
        assert_eq!(t, "homeassistant/switch/mira_my_pc/mode_focus/config");
        let c: serde_json::Value = serde_json::from_str(c).unwrap();
        assert_eq!(c["command_topic"], "mira/my_pc/mode/focus/set");
        assert_eq!(c["value_template"], "{{ 'ON' if value_json.mode == 'focus' else 'OFF' }}");
        assert_eq!(node_id("Büro PC.local"), "b_ro_pc_local");
    }

    #[test]
    fn wildcards() {
        assert!(topic_matches("home/+/light", "home/kitchen/light"));
        assert!(topic_matches("home/#", "home/a/b/c"));
        assert!(topic_matches("a/b", "a/b"));
        assert!(!topic_matches("a/b", "a/b/c"));
        assert!(!topic_matches("home/+/light", "home/kitchen/fan"));
        assert_eq!(truthy("ON"), Some(true));
        assert_eq!(truthy("21.5"), None);
    }
}
