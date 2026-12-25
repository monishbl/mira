//! Lights and plugs on the home network without a hub or a cloud: TP-Link
//! Kasa (its older local protocol) and Govee lights with "LAN Control" on.
//! A tap switches one. Everything else: Home Assistant (crate::ha).

use super::{feed, row};
use crate::hub::Hub;
use anyhow::{Context, Result, bail};
use mira_proto::Feed;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct HomeCfg {
    /// Look for devices on the network by itself.
    pub find: bool,
    /// Addresses of devices it doesn't find.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<IpAddr>,
}

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Plug,
    Bulb,
    Govee,
}

#[derive(Clone, Debug, PartialEq)]
struct Device {
    kind: Kind,
    name: String,
    on: bool,
    /// Percent, where it dims.
    level: Option<u64>,
}

/// Seen lately. One missed answer isn't a device gone.
static SEEN: Mutex<BTreeMap<IpAddr, (Instant, Device)>> = Mutex::new(BTreeMap::new());
const GONE_AFTER: Duration = Duration::from_secs(60);

// ---- Kasa ---------------------------------------------------------------------------

const KASA: u16 = 9999;
const BULB: &str = "smartlife.iot.smartbulb.lightingservice";

/// Each byte is mixed with the one before it, starting at 171.
fn scramble(text: &str) -> Vec<u8> {
    let mut key = 171u8;
    text.bytes().map(|b| { key ^= b; key }).collect()
}

fn unscramble(bytes: &[u8]) -> String {
    let mut key = 171u8;
    let plain: Vec<u8> = bytes.iter().map(|&b| { let p = key ^ b; key = b; p }).collect();
    String::from_utf8_lossy(&plain).into_owned()
}

fn kasa_device(v: &Value) -> Option<Device> {
    let i = &v["system"]["get_sysinfo"];
    let name = i["alias"].as_str().or(i["model"].as_str())?.to_string();
    let light = &i["light_state"];
    if light.is_object() {
        let on = light["on_off"] == 1;
        let level = light["brightness"].as_u64().or(light["dft_on_state"]["brightness"].as_u64()).filter(|_| i["is_dimmable"] == 1);
        return Some(Device { kind: Kind::Bulb, name, on, level });
    }
    Some(Device { kind: Kind::Plug, name, on: i["relay_state"].as_u64()? == 1, level: i["brightness"].as_u64() })
}

async fn kasa_send(ip: IpAddr, ask: &Value) -> Result<Value> {
    let talk = async {
        let mut s = TcpStream::connect((ip, KASA)).await?;
        let body = scramble(&ask.to_string());
        s.write_all(&(body.len() as u32).to_be_bytes()).await?;
        s.write_all(&body).await?;
        let n = s.read_u32().await? as usize;
        if n > 64 * 1024 {
            bail!("an answer that long isn't Kasa's");
        }
        let mut b = vec![0; n];
        s.read_exact(&mut b).await?;
        Ok(serde_json::from_str(&unscramble(&b))?)
    };
    tokio::time::timeout(Duration::from_secs(3), talk).await.context("it didn't answer")?
}

// ---- Govee --------------------------------------------------------------------------

const GOVEE_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
const GOVEE_SCAN: u16 = 4001;
const GOVEE_ANSWER: u16 = 4002;
const GOVEE_COMMAND: u16 = 4003;

fn govee(cmd: &str, data: Value) -> Vec<u8> {
    json!({ "msg": { "cmd": cmd, "data": data } }).to_string().into_bytes()
}

// ---- both ---------------------------------------------------------------------------

fn note(ip: IpAddr, d: Device) {
    SEEN.lock().unwrap().insert(ip, (Instant::now(), d));
}

/// Asks everything at once and listens for a moment. (A Kasa device's
/// answer to "who's there" already says whether it's on.)
async fn look(c: &HomeCfg) -> Result<()> {
    let kasa = UdpSocket::bind("0.0.0.0:0").await?;
    kasa.set_broadcast(true)?;
    let ask = scramble(&json!({ "system": { "get_sysinfo": {} } }).to_string());
    // Taken when another program listens for Govee already.
    let gov = UdpSocket::bind(("0.0.0.0", GOVEE_ANSWER)).await.ok();
    let (scan, status) = (govee("scan", json!({ "account_topic": "reserve" })), govee("devStatus", json!({})));
    if c.find {
        let _ = kasa.send_to(&ask, (Ipv4Addr::BROADCAST, KASA)).await;
        if let Some(g) = &gov {
            let _ = g.send_to(&scan, (GOVEE_GROUP, GOVEE_SCAN)).await;
        }
    }
    for h in &c.hosts {
        let _ = kasa.send_to(&ask, (*h, KASA)).await;
        if let Some(g) = &gov {
            let _ = g.send_to(&scan, (*h, GOVEE_SCAN)).await;
        }
    }
    let until = tokio::time::Instant::now() + Duration::from_millis(1200);
    let (mut a, mut b) = (vec![0u8; 8192], vec![0u8; 8192]);
    let mut names: BTreeMap<IpAddr, String> = BTreeMap::new();
    let ours = |ip: IpAddr| match ip {
        // Only from the home network, whatever the packet says.
        IpAddr::V4(v) => v.is_private() || v.is_link_local() || v.is_loopback(),
        IpAddr::V6(_) => false,
    };
    loop {
        let from_govee = async {
            match &gov {
                Some(g) => g.recv_from(&mut b).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = tokio::time::sleep_until(until) => return Ok(()),
            Ok((n, from)) = kasa.recv_from(&mut a) => {
                let v: Value = serde_json::from_str(&unscramble(&a[..n])).unwrap_or_default();
                if let Some(d) = kasa_device(&v).filter(|_| ours(from.ip())) {
                    note(from.ip(), d);
                }
            }
            Ok((n, from)) = from_govee => {
                let v: Value = serde_json::from_slice(&b[..n]).unwrap_or_default();
                let (msg, ip) = (&v["msg"], from.ip());
                if !ours(ip) {
                    continue;
                }
                if msg["cmd"] == "scan" {
                    names.insert(ip, format!("Govee {}", msg["data"]["sku"].as_str().unwrap_or("light")));
                    if let Some(g) = &gov {
                        let _ = g.send_to(&status, SocketAddr::new(ip, GOVEE_COMMAND)).await;
                    }
                } else if msg["cmd"] == "devStatus" && let Some(name) = names.get(&ip) {
                    let on = msg["data"]["onOff"] == 1 || msg["data"]["onOff"] == true;
                    note(ip, Device { kind: Kind::Govee, name: name.clone(), on, level: msg["data"]["brightness"].as_u64() });
                }
            }
        }
    }
}

fn show(all: &BTreeMap<IpAddr, Device>) -> Feed {
    let on = all.values().filter(|d| d.on).count();
    let mut rows: Vec<_> = all
        .iter()
        .map(|(ip, d)| {
            let state = if d.on { "on" } else { "off" };
            // Two lights of one model: told apart by their address.
            let twin = all.values().filter(|o| o.name == d.name).count() > 1;
            row(&d.name, if twin { ip.to_string() } else { String::new() }, d.level.filter(|_| d.on).map_or(state.into(), |l| format!("{l} %")), if d.on { "orange" } else { "" }, Some(format!("switch:{ip}:{}", if d.on { "off" } else { "on" })))
        })
        .collect();
    rows.sort_by(|a, b| (&a.title, &a.sub).cmp(&(&b.title, &b.sub)));
    feed("Lights & plugs", if rows.is_empty() { "No Kasa or Govee devices found".into() } else { format!("{on} on") }, rows)
}

pub async fn devices(hub: Arc<Hub>) -> Result<Feed> {
    look(&super::cfg(&hub).home.context("Smart home isn't set up")?).await?;
    let mut seen = SEEN.lock().unwrap();
    seen.retain(|_, (at, _)| at.elapsed() < GONE_AFTER);
    Ok(show(&seen.iter().map(|(ip, (_, d))| (*ip, d.clone())).collect()))
}

pub async fn tap(_: Arc<Hub>, tap: String) -> Result<()> {
    let (ip, on) = tap.strip_prefix("switch:").and_then(|t| t.rsplit_once(':')).context("bad tap")?;
    let (ip, on): (IpAddr, bool) = (ip.parse()?, on == "on");
    let d = SEEN.lock().unwrap().get(&ip).map(|(_, d)| d.clone()).context("That device isn't there any more")?;
    let state = u8::from(on);
    let answer = match d.kind {
        Kind::Plug => kasa_send(ip, &json!({ "system": { "set_relay_state": { "state": state } } })).await?["system"]["set_relay_state"]["err_code"].clone(),
        Kind::Bulb => kasa_send(ip, &json!({ BULB: { "transition_light_state": { "on_off": state, "ignore_default": u8::from(!on) } } })).await?[BULB]["transition_light_state"]["err_code"].clone(),
        Kind::Govee => {
            let s = UdpSocket::bind("0.0.0.0:0").await?;
            s.send_to(&govee("turn", json!({ "value": state })), (ip, GOVEE_COMMAND)).await?;
            // It doesn't answer; the next look tells.
            tokio::time::sleep(Duration::from_millis(300)).await;
            json!(0)
        }
    };
    if answer.as_i64().is_some_and(|c| c != 0) {
        bail!("{} refused ({answer})", d.name);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kasa_words() {
        let t = r#"{"system":{"get_sysinfo":{}}}"#;
        assert_eq!(unscramble(&scramble(t)), t);
        assert_eq!(scramble("{\"")[..2], [171 ^ b'{', 171 ^ b'{' ^ b'"']);
        let d = |i: Value| kasa_device(&json!({"system": {"get_sysinfo": i}}));
        assert_eq!(d(json!({"alias": "Lamp", "relay_state": 1})).unwrap(), Device { kind: Kind::Plug, name: "Lamp".into(), on: true, level: None });
        assert_eq!(d(json!({"alias": "Bulb", "is_dimmable": 1, "light_state": {"on_off": 0, "dft_on_state": {"brightness": 40}}})).unwrap(), Device { kind: Kind::Bulb, name: "Bulb".into(), on: false, level: Some(40) });
        assert!(d(json!({"alias": "Strip", "children": []})).is_none());
    }

    #[test]
    fn rows() {
        let d = |on| Device { kind: Kind::Govee, name: "Govee H6".into(), on, level: Some(30) };
        let f = show(&BTreeMap::from([("10.0.0.2".parse().unwrap(), d(true)), ("10.0.0.3".parse().unwrap(), d(false))]));
        assert_eq!((f.status.as_str(), f.items[0].trailing.as_str(), f.items[0].sub.as_str(), f.items[0].tap.as_deref(), f.items[1].trailing.as_str()), ("1 on", "30 %", "10.0.0.2", Some("switch:10.0.0.2:off"), "off"));
    }
}
