//! Quick settings and "what's busy" as lists on the phone: `pc:wifi`,
//! `pc:bluetooth`, `pc:busy`. Each runs only while it's on a screen and a
//! phone is there.
//!
//! The phone can only tap what the list shows. New Wi-Fi networks can't be
//! joined (no password is typed on the phone), and nothing that would cut
//! off the phone that asked is done.

use crate::dev::while_watched;
use crate::hub::{Hub, placed};
use anyhow::{Result, anyhow, bail};
use mira_platform::procs::{App, Apps};
use mira_platform::radios::{self, Bluetooth, Wifi};
use mira_proto::{Feed, FeedItem};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::Notify;

pub const WIFI: &str = "pc:wifi";
pub const BLUETOOTH: &str = "pc:bluetooth";
pub const BUSY: &str = "pc:busy";

fn row(title: &str, sub: &str, trailing: String, accent: &str, tap: Option<String>) -> FeedItem {
    FeedItem { title: title.into(), sub: sub.into(), trailing, accent: accent.into(), tap, image: None }
}

/// Only networks this PC knows can be tapped.
fn wifi_feed(w: &Wifi) -> Feed {
    let mut items: Vec<FeedItem> = Vec::new();
    for n in w.networks.iter().take(12) {
        let (sub, accent) = match (n.active, n.saved) {
            (true, _) => ("Connected", "green"),
            (_, true) => ("Tap to join", "blue"),
            _ => ("Join it on the PC first", ""),
        };
        items.push(row(&n.name, sub, format!("{} %", n.signal), accent, (n.saved && !n.active).then(|| format!("join:{}", n.name))));
    }
    if w.on {
        items.push(row("Look again", "", String::new(), "", Some("scan".into())));
        items.push(row("Turn Wi-Fi off", "", String::new(), "", Some("off".into())));
    } else {
        items.push(row("Turn Wi-Fi on", "", String::new(), "blue", Some("on".into())));
    }
    let status = match w.networks.iter().find(|n| n.active) {
        _ if !w.on => "off".into(),
        Some(n) => n.name.clone(),
        None => "not connected".into(),
    };
    Feed { title: "Wi-Fi".into(), status, items }
}

fn bt_feed(b: &Bluetooth) -> Feed {
    let mut items: Vec<FeedItem> = Vec::new();
    for d in b.devices.iter().filter(|_| b.on) {
        let sub = match (d.connected, b.can_connect) {
            (true, true) => "Connected · tap to disconnect",
            (true, false) => "Connected",
            (false, true) => "Tap to connect",
            (false, false) => "",
        };
        let tap = b.can_connect.then(|| format!("{}:{}", if d.connected { "disconnect" } else { "connect" }, d.id));
        items.push(row(&d.name, sub, d.battery.map(|b| format!("{b} %")).unwrap_or_default(), if d.connected { "green" } else { "" }, tap));
    }
    items.push(match b.on {
        true => row("Turn Bluetooth off", "", String::new(), "", Some("off".into())),
        false => row("Turn Bluetooth on", "", String::new(), "blue", Some("on".into())),
    });
    let n = b.devices.iter().filter(|d| d.connected).count();
    let status = match (b.on, n) {
        (false, _) => "off".into(),
        (_, 0) => "on".into(),
        (_, n) => format!("{n} connected"),
    };
    Feed { title: "Bluetooth".into(), status, items }
}

fn busy_feed(list: &[App]) -> Feed {
    let mem = |b: u64| if b >= 1 << 30 { format!("{:.1} GB", b as f64 / (1u64 << 30) as f64) } else { format!("{} MB", b >> 20) };
    let items = list.iter().take(12).map(|a| {
        let sub = if a.count > 1 { format!("{} · {} processes", mem(a.memory), a.count) } else { mem(a.memory) };
        row(&a.name, &sub, format!("{:.0} %", a.cpu), if a.cpu >= 50.0 { "red" } else if a.cpu >= 20.0 { "orange" } else { "" }, None)
    });
    Feed { title: "Busiest apps".into(), status: String::new(), items: items.collect() }
}

/// Looked at again at once after something was changed.
static WIFI_NOW: Notify = Notify::const_new();
static BT_NOW: Notify = Notify::const_new();

async fn pause(d: Duration, now: &Notify) {
    let _ = tokio::time::timeout(d, now.notified()).await;
}

/// Leaving the network would leave the phone behind.
fn cuts_off(w: &Wifi, wireless_phone: bool) -> Result<()> {
    if wireless_phone && !w.wired {
        bail!("That would cut your phone off from the PC. Plug in the USB cable first.");
    }
    Ok(())
}

async fn wifi_tap(hub: &Hub, tap: &str) -> Result<()> {
    let cant = |e: String| anyhow!(e);
    let w = radios::wifi(tap == "scan").await.ok_or_else(|| anyhow!("No Wi-Fi on this PC"))?;
    match tap {
        "scan" => hub.set_feed(WIFI, named("wifi", wifi_feed(&w))),
        "on" => radios::wifi_power(true).await.map_err(cant)?,
        "off" => {
            cuts_off(&w, hub.continuity.on_wifi(*crate::dev::phones().borrow()))?;
            radios::wifi_power(false).await.map_err(cant)?;
        }
        _ => {
            let name = tap.strip_prefix("join:").ok_or_else(|| anyhow!("bad tap"))?;
            if !w.networks.iter().any(|n| n.name == name && n.saved) {
                bail!("{name} isn't in reach any more");
            }
            cuts_off(&w, hub.continuity.on_wifi(*crate::dev::phones().borrow()))?;
            hub.toast(format!("Joining {name}…"));
            radios::wifi_join(name).await.map_err(cant)?;
        }
    }
    if tap != "scan" {
        WIFI_NOW.notify_one();
    }
    Ok(())
}

async fn bt_tap(hub: &Hub, tap: &str) -> Result<()> {
    let r = match tap {
        "on" | "off" => radios::bluetooth_power(tap == "on").await,
        _ => {
            let (op, id) = tap.split_once(':').filter(|(o, _)| ["connect", "disconnect"].contains(o)).ok_or_else(|| anyhow!("bad tap"))?;
            if op == "connect" {
                hub.toast("Connecting…");
            }
            radios::bluetooth_connect(id, op == "connect").await
        }
    };
    BT_NOW.notify_one();
    r.map_err(|e| anyhow!(e))
}

pub fn spawn(hub: Arc<Hub>) {
    let h = hub.clone();
    hub.on_feed_tap(
        "pc:",
        Arc::new(move |tap: String| {
            let h = h.clone();
            Box::pin(async move {
                // The handler hears only the tap: which list has that row?
                let shown = |id: &str| h.feeds.borrow().get(id).is_some_and(|f| f.items.iter().any(|i| i.tap.as_deref() == Some(tap.as_str())));
                let (what, tap) = tap.split_once('/').ok_or_else(|| anyhow!("bad tap"))?;
                match what {
                    "wifi" if shown(WIFI) => wifi_tap(&h, tap).await,
                    "bt" if shown(BLUETOOTH) => bt_tap(&h, tap).await,
                    _ => bail!("That isn't in the list any more"),
                }
            })
        }),
    );
    let h = hub.clone();
    tokio::spawn(async move {
        loop {
            while_watched(&h, WIFI, |c| placed(c, WIFI), || {}).await;
            h.set_feed(WIFI, named("wifi", radios::wifi(false).await.map(|w| wifi_feed(&w)).unwrap_or_else(|| none("Wi-Fi", "Mira can't see any Wi-Fi here"))));
            pause(Duration::from_secs(8), &WIFI_NOW).await;
        }
    });
    let h = hub.clone();
    tokio::spawn(async move {
        loop {
            while_watched(&h, BLUETOOTH, |c| placed(c, BLUETOOTH), || {}).await;
            h.set_feed(BLUETOOTH, named("bt", radios::bluetooth().await.map(|b| bt_feed(&b)).unwrap_or_else(|| none("Bluetooth", "Mira can't see any Bluetooth here"))));
            pause(Duration::from_secs(5), &BT_NOW).await;
        }
    });
    tokio::spawn(async move {
        let mut apps = Apps::default();
        // Use is measured since the last look: the first one only starts it.
        let started = AtomicBool::new(false);
        loop {
            while_watched(&hub, BUSY, |c| placed(c, BUSY), || started.store(false, Ordering::Relaxed)).await;
            let (a, list) = tokio::task::spawn_blocking(move || {
                let l = apps.sample();
                (apps, l)
            })
            .await
            .unwrap_or_default();
            apps = a;
            let secs = if started.swap(true, Ordering::Relaxed) {
                hub.set_feed(BUSY, busy_feed(&list));
                3
            } else {
                1
            };
            tokio::time::sleep(Duration::from_secs(secs)).await;
        }
    });
}

fn none(title: &str, status: &str) -> Feed {
    Feed { title: title.into(), status: status.into(), items: Vec::new() }
}

/// Each tap says which list it's from.
fn named(what: &str, mut f: Feed) -> Feed {
    for i in &mut f.items {
        i.tap = i.tap.take().map(|t| format!("{what}/{t}"));
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;
    use mira_platform::radios::{BtDevice, Network};

    #[test]
    fn wifi_rows() {
        let n = |name: &str, signal, active, saved| Network { name: name.into(), signal, active, saved };
        let mut w = Wifi { on: true, wired: false, networks: vec![n("Home", 70, true, true), n("Office: 2", 20, false, true), n("Cafe", 90, false, false)] };
        let f = named("wifi", wifi_feed(&w));
        assert_eq!(f.status, "Home");
        assert_eq!(f.items.iter().map(|i| i.tap.as_deref()).collect::<Vec<_>>(), [None, Some("wifi/join:Office: 2"), None, Some("wifi/scan"), Some("wifi/off")], "an unknown one can't be tapped");
        assert!(cuts_off(&w, true).is_err() && cuts_off(&w, false).is_ok());
        w.wired = true;
        assert!(cuts_off(&w, true).is_ok(), "the PC stays on the network by cable");
        w = Wifi { on: false, ..Default::default() };
        let f = wifi_feed(&w);
        assert_eq!((f.status.as_str(), f.items.len(), f.items[0].tap.as_deref()), ("off", 1, Some("on")));
    }

    #[test]
    fn bluetooth_rows() {
        let d = |id: &str, connected, battery| BtDevice { id: id.into(), name: id.into(), connected, battery };
        let mut b = Bluetooth { on: true, devices: vec![d("Buds", true, Some(80)), d("Amp", false, None)], can_connect: true };
        let f = bt_feed(&b);
        assert_eq!((f.status.as_str(), f.items[0].trailing.as_str()), ("1 connected", "80 %"));
        assert_eq!(f.items.iter().filter_map(|i| i.tap.as_deref()).collect::<Vec<_>>(), ["disconnect:Buds", "connect:Amp", "off"]);
        b.can_connect = false;
        assert_eq!(bt_feed(&b).items.iter().filter_map(|i| i.tap.as_deref()).collect::<Vec<_>>(), ["off"]);
        b.on = false;
        assert_eq!(bt_feed(&b).items.len(), 1);
    }

    #[test]
    fn busy_rows() {
        let f = busy_feed(&[App { name: "zen".into(), count: 24, cpu: 55.2, memory: 1800 << 20 }, App { name: "mpv".into(), count: 1, cpu: 0.4, memory: 90 << 20 }]);
        assert_eq!((f.items[0].sub.as_str(), f.items[0].trailing.as_str(), f.items[0].accent.as_str()), ("1.8 GB · 24 processes", "55 %", "red"));
        assert_eq!((f.items[1].sub.as_str(), f.items[1].trailing.as_str()), ("90 MB", "0 %"));
        assert!(f.items.iter().all(|i| i.tap.is_none()));
    }
}
