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
        loop {
            let (cfg, topics) = {
                let c = hub.config.borrow();
                (c.integrations.mqtt.clone(), wanted_topics(&c))
            };
            let Some(cfg) = cfg else {
                *hub.mqtt.client.lock().unwrap() = None;
                hub.mqtt.connected.send_replace(false);
                let _ = cfg_rx.changed().await;
                continue;
            };
            // MQTT is a raw socket, outside the HTTP guard: offline, only a
            // broker whose address is on the LAN.
            // (The config, not hub.offline(): the guard follows the config a
            // moment later, and the cut below fires on the config.)
            let offline = hub.config.borrow().offline || hub.offline();
            if offline && !crate::net::socket_host_ok(&cfg.host).await {
                info!(host = %cfg.host, "offline: MQTT broker is on the internet");
                *hub.mqtt.client.lock().unwrap() = None;
                hub.mqtt.connected.send_replace(false);
                let _ = cfg_rx.changed().await;
                continue;
            }
            let id = format!("mira-{}", std::process::id());
            let mut opts = MqttOptions::new(id, cfg.host.clone(), cfg.port);
            opts.set_keep_alive(Duration::from_secs(30));
            if !cfg.username.is_empty() {
                opts.set_credentials(cfg.username.clone(), cfg.password.clone());
            }
            let (client, mut ev) = AsyncClient::new(opts, 64);
            *hub.mqtt.client.lock().unwrap() = Some(client.clone());
            // Offline turning on ends a session to an internet broker.
            let cut = crate::net::offline_cut(hub.config.subscribe(), &cfg.host);
            tokio::pin!(cut);
            let reconnect = loop {
                tokio::select! {
                    _ = &mut cut => break true,
                    r = ev.poll() => match r {
                        Ok(Event::Incoming(Packet::ConnAck(_))) => {
                            info!(host = %cfg.host, topics = topics.len(), "MQTT connected");
                            hub.mqtt.connected.send_replace(true);
                            for t in &topics {
                                let _ = client.subscribe(t.clone(), QoS::AtMostOnce).await;
                            }
                        }
                        Ok(Event::Incoming(Packet::Publish(p))) => {
                            let payload = String::from_utf8_lossy(&p.payload).into_owned();
                            hub.mqtt.values.send_modify(|m| { m.insert(p.topic.clone(), payload.clone()); });
                            let _ = hub.events.send(HubEvent::Mqtt(p.topic.clone(), payload));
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
                    Ok(()) = cfg_rx.changed() => {
                        let c = hub.config.borrow();
                        if c.integrations.mqtt.as_ref() != Some(&cfg) || wanted_topics(&c) != topics {
                            break true;
                        }
                    }
                }
            };
            if reconnect {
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
