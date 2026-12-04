//! The phone's battery on the PC: in the tray, in the admin panel, as
//! desktop notifications (low while unplugged, "you can unplug" while
//! charging), and as rule triggers.
//!
//! Phones send [`mira_proto::ClientMsg::Vitals`] when the percentage or
//! charging changes (and every few minutes). Each notice fires once per
//! crossing: a low one again only after the battery climbed back above its
//! level, the "full" one again only after it dropped back below.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::sync::{LazyLock, Mutex};
use tokio::sync::watch;

/// Settings (config `integrations.phone_battery`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct BatteryCfg {
    /// Desktop notifications at all.
    #[serde(default = "yes")]
    pub notify: bool,
    /// "Low" levels, % (notified while not charging). Empty = none.
    #[serde(default = "low")]
    pub low: Vec<u8>,
    /// "You can unplug" level while charging, %; 0 = off.
    #[serde(default = "full")]
    pub full: u8,
}

fn yes() -> bool {
    true
}
fn low() -> Vec<u8> {
    vec![20, 10]
}
fn full() -> u8 {
    85
}

impl Default for BatteryCfg {
    fn default() -> Self {
        Self { notify: true, low: low(), full: full() }
    }
}

impl BatteryCfg {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// How far the battery must move back past a level before that level's
/// notice can come again (a phone hovering at 20/21% stays quiet).
const SLACK: i32 = 2;

#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    /// Fell to (or below) this level while unplugged.
    Low { at: u8, level: i32 },
    /// Charged up to this level.
    Full { at: u8, level: i32 },
}

impl Notice {
    pub fn text(&self, device: &str) -> (String, String) {
        match self {
            Notice::Low { at, level } => (
                format!("Phone battery at {at}%"),
                format!("{device} is at {level}% and not charging."),
            ),
            Notice::Full { at, level } => (
                format!("Phone at {at}% — you can unplug"),
                format!("{device} is charging ({level}%)."),
            ),
        }
    }
}

/// One phone's notice state.
#[derive(Default, Debug)]
pub struct Watcher {
    /// Low levels already told (until the battery climbs back above them).
    low_told: BTreeSet<u8>,
    full_told: bool,
}

impl Watcher {
    /// The notices this reading calls for (at most one low one: a phone
    /// first seen at 8% gets "10%", not "20%" and "10%").
    pub fn update(&mut self, level: i32, charging: bool, cfg: &BatteryCfg) -> Vec<Notice> {
        if !(0..=100).contains(&level) {
            return vec![];
        }
        let mut out = Vec::new();
        // Climbed back above a level: it may be told again.
        self.low_told.retain(|&t| level <= t as i32 + SLACK);
        if !charging {
            let crossed: Vec<u8> = cfg.low.iter().copied().filter(|&t| t > 0 && level <= t as i32 && !self.low_told.contains(&t)).collect();
            if let Some(&at) = crossed.iter().min() {
                out.push(Notice::Low { at, level });
            }
            self.low_told.extend(crossed);
        }
        if cfg.full > 0 {
            if level < cfg.full as i32 - SLACK {
                self.full_told = false;
            }
            if charging && level >= cfg.full as i32 && !self.full_told {
                self.full_told = true;
                out.push(Notice::Full { at: cfg.full, level });
            }
        }
        if !cfg.notify {
            out.clear();
        }
        out
    }
}

/// A phone's last report.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct PhoneBattery {
    pub device: String,
    /// 0–100, or -1 if the phone doesn't know.
    pub level: i32,
    pub charging: bool,
    pub connected: bool,
    /// When it was reported (unix seconds).
    pub at: u64,
}

impl PhoneBattery {
    /// "64% ⚡"
    pub fn short(&self) -> String {
        format!("{}%{}", self.level, if self.charging { " ⚡" } else { "" })
    }
}

static PHONES: LazyLock<watch::Sender<Vec<PhoneBattery>>> = LazyLock::new(|| watch::Sender::new(Vec::new()));
static WATCHERS: LazyLock<Mutex<HashMap<String, Watcher>>> = LazyLock::new(Default::default);

/// Every phone seen since the start (connected ones first).
pub fn phones() -> Vec<PhoneBattery> {
    PHONES.borrow().clone()
}

/// The tray's line: "Phone 64% ⚡" (one phone) or "Pixel 64% ⚡ · Tab 80%";
/// None when no connected phone has told its battery.
pub fn summary(list: &[PhoneBattery]) -> Option<String> {
    let on: Vec<&PhoneBattery> = list.iter().filter(|p| p.connected && p.level >= 0).collect();
    match on.as_slice() {
        [] => None,
        [one] => Some(format!("Phone {}", one.short())),
        many => Some(many.iter().map(|p| format!("{} {}", p.device, p.short())).collect::<Vec<_>>().join(" · ")),
    }
}

/// A phone reported its battery (`Vitals`).
pub fn report(hub: &crate::hub::Hub, device: &str, level: i32, charging: bool) {
    let mut prev = None;
    PHONES.send_modify(|v| {
        let now = crate::unix_now();
        match v.iter_mut().find(|p| p.device == device) {
            Some(p) => {
                prev = Some((p.level, p.charging));
                *p = PhoneBattery { device: device.into(), level, charging, connected: true, at: now };
            }
            None => v.push(PhoneBattery { device: device.into(), level, charging, connected: true, at: now }),
        }
        v.sort_by_key(|p| !p.connected);
    });
    if level < 0 {
        return;
    }
    let cfg = hub.config.borrow().integrations.phone_battery.clone();
    let notices = WATCHERS.lock().unwrap().entry(device.to_string()).or_default().update(level, charging, &cfg);
    for n in notices {
        let (title, body) = n.text(device);
        tracing::info!(device, level, charging, "{title}");
        tokio::spawn(async move { mira_platform::notify::send(&title, &body).await });
    }
    use crate::rules::{Happening, happen, signal};
    match prev {
        Some((l, c)) if l == level && c == charging => {}
        _ => happen(Happening::PhoneBattery { prev: prev.map(|p| p.0).filter(|l| *l >= 0), level, charging }),
    }
    if let Some((_, c)) = prev
        && c != charging
    {
        signal(if charging { "phone:charging" } else { "phone:unplugged" });
    }
}

/// The phone's link closed: its battery is no longer current.
pub fn disconnected(device: &str) {
    PHONES.send_if_modified(|v| match v.iter_mut().find(|p| p.device == device && p.connected) {
        Some(p) => {
            p.connected = false;
            v.sort_by_key(|p| !p.connected);
            true
        }
        None => false,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(w: &mut Watcher, cfg: &BatteryCfg, steps: &[(i32, bool)]) -> Vec<Notice> {
        steps.iter().flat_map(|&(l, c)| w.update(l, c, cfg)).collect()
    }

    #[test]
    fn low_levels_once_per_crossing() {
        let cfg = BatteryCfg::default();
        let mut w = Watcher::default();
        let n = run(&mut w, &cfg, &[(25, false), (21, false), (20, false), (19, false), (21, false), (20, false), (15, false), (10, false), (9, false)]);
        assert_eq!(n, [Notice::Low { at: 20, level: 20 }, Notice::Low { at: 10, level: 10 }]);
        // Charged back up past both: they come again on the next drain.
        let n = run(&mut w, &cfg, &[(9, true), (30, true), (30, false), (20, false)]);
        assert_eq!(n, [Notice::Low { at: 20, level: 20 }]);
    }

    #[test]
    fn first_seen_low_tells_only_the_lowest() {
        let mut w = Watcher::default();
        assert_eq!(w.update(8, false, &BatteryCfg::default()), [Notice::Low { at: 10, level: 8 }]);
        assert_eq!(w.update(7, false, &BatteryCfg::default()), []);
    }

    #[test]
    fn not_while_charging_and_not_after_unplugging_in_between() {
        let cfg = BatteryCfg::default();
        let mut w = Watcher::default();
        // Plugged in low: nothing; unplugged at 15% after telling 20%: quiet.
        assert_eq!(run(&mut w, &cfg, &[(18, false)]), [Notice::Low { at: 20, level: 18 }]);
        assert_eq!(run(&mut w, &cfg, &[(16, true), (15, false), (12, false)]), []);
    }

    #[test]
    fn full_once_while_charging() {
        let cfg = BatteryCfg::default();
        let mut w = Watcher::default();
        let n = run(&mut w, &cfg, &[(80, true), (84, true), (85, true), (86, true), (85, true), (90, false), (84, true), (85, true)]);
        assert_eq!(n, [Notice::Full { at: 85, level: 85 }]);
        // Dropped well below, charged again: told again.
        let n = run(&mut w, &cfg, &[(60, false), (70, true), (85, true)]);
        assert_eq!(n, [Notice::Full { at: 85, level: 85 }]);
    }

    #[test]
    fn settings() {
        let off = BatteryCfg { notify: false, ..Default::default() };
        assert_eq!(Watcher::default().update(5, false, &off), []);
        let custom = BatteryCfg { notify: true, low: vec![30], full: 0 };
        let mut w = Watcher::default();
        assert_eq!(run(&mut w, &custom, &[(31, false), (30, false), (10, false), (100, true)]), [Notice::Low { at: 30, level: 30 }]);
        // Unknown readings change nothing.
        assert_eq!(Watcher::default().update(-1, false, &BatteryCfg::default()), []);
        let cfg: BatteryCfg = serde_json::from_str("{}").unwrap();
        assert!(cfg.is_default());
    }

    #[test]
    fn tray_line() {
        let p = |d: &str, level, charging, connected| PhoneBattery { device: d.into(), level, charging, connected, at: 0 };
        assert_eq!(summary(&[]), None);
        assert_eq!(summary(&[p("Pixel", 64, true, true)]).as_deref(), Some("Phone 64% ⚡"));
        assert_eq!(summary(&[p("Pixel", 64, false, true), p("Old", 10, false, false)]).as_deref(), Some("Phone 64%"));
        assert_eq!(summary(&[p("Pixel", 64, false, true), p("Tab", 80, true, true)]).as_deref(), Some("Pixel 64% · Tab 80% ⚡"));
        assert_eq!(summary(&[p("Pixel", -1, false, true)]), None);
    }
}
