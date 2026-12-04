//! Lite mode, for small PCs (a Raspberry Pi, an old netbook, an ARM
//! board): one tokio worker, stats sampled every 3 s instead of every
//! second, no audio visualizer and no lyrics lookups, WASM plugins off
//! unless asked for, and the phone told to draw at a lower frame rate.
//!
//! Config `performance` (admin panel, "This PC"): `lite` true / false, or
//! left out for automatic (on with ≤ 2 CPUs or ≤ 2 GB of memory);
//! `plugins` true / false, or left out for "on unless lite". Everything but
//! the worker count follows the config live; the worker count is read when
//! the daemon starts.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct PerfCfg {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lite: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<bool>,
}

impl PerfCfg {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// The automatic choice: a PC this small runs lite.
pub fn small(cpus: usize, mem_bytes: u64) -> bool {
    cpus <= 2 || (mem_bytes > 0 && mem_bytes <= 2 * 1024 * 1024 * 1024 + 256 * 1024 * 1024)
}

/// Logical CPUs and total memory of this PC.
pub fn machine() -> (usize, u64) {
    static M: std::sync::OnceLock<(usize, u64)> = std::sync::OnceLock::new();
    *M.get_or_init(|| (std::thread::available_parallelism().map_or(1, |n| n.get()), mira_platform::stats::total_memory()))
}

/// (lite, plugins) for a config.
pub fn decide(cfg: &PerfCfg, cpus: usize, mem: u64) -> (bool, bool) {
    let lite = cfg.lite.unwrap_or_else(|| small(cpus, mem));
    (lite, cfg.plugins.unwrap_or(!lite))
}

static LITE: AtomicBool = AtomicBool::new(false);
static PLUGINS: AtomicBool = AtomicBool::new(true);

pub fn lite() -> bool {
    LITE.load(Relaxed)
}

pub fn plugins_on() -> bool {
    PLUGINS.load(Relaxed)
}

/// Takes a config's settings. True when plugins went on or off (they need
/// reloading).
pub fn apply(cfg: &PerfCfg) -> bool {
    let (cpus, mem) = machine();
    let (lite, plugins) = decide(cfg, cpus, mem);
    LITE.store(lite, Relaxed);
    PLUGINS.swap(plugins, Relaxed) != plugins
}

/// Lite mode as the config file on disk says, before the runtime exists
/// (it decides the worker count). A config that can't be read: automatic.
pub fn lite_at_start(config: &std::path::Path) -> bool {
    let cfg: PerfCfg = std::fs::read_to_string(config)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| serde_json::from_value(v.get("performance")?.clone()).ok())
        .unwrap_or_default();
    apply(&cfg);
    lite()
}

/// Follows the config: lite mode and plugins on or off, live.
pub fn spawn(hub: std::sync::Arc<crate::hub::Hub>) {
    tokio::spawn(async move {
        let mut rx = hub.config.subscribe();
        loop {
            let cfg = rx.borrow_and_update().performance.clone();
            if apply(&cfg) {
                hub.reload_plugins();
            }
            let lite = lite();
            hub.hardware.send_if_modified(|h| std::mem::replace(&mut h.lite, lite) != lite);
            if rx.changed().await.is_err() {
                return;
            }
        }
    });
}

/// How often stats are sampled while someone watches.
pub fn stats_every() -> std::time::Duration {
    std::time::Duration::from_secs(if lite() { 3 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1024 * 1024 * 1024;

    #[test]
    fn automatic_by_size() {
        assert!(small(2, 8 * GB), "two cores");
        assert!(small(4, 2 * GB), "a 2 GB Pi 4");
        assert!(!small(4, 4 * GB), "a 4 GB Pi 4");
        assert!(!small(12, 32 * GB));
        assert!(!small(8, 0), "memory unknown: by cores only");
    }

    #[test]
    fn settings_win_over_auto() {
        let auto = PerfCfg::default();
        assert_eq!(decide(&auto, 4, GB), (true, false));
        assert_eq!(decide(&auto, 8, 16 * GB), (false, true));
        let off = PerfCfg { lite: Some(false), plugins: None };
        assert_eq!(decide(&off, 2, GB), (false, true));
        let lite_plugins = PerfCfg { lite: Some(true), plugins: Some(true) };
        assert_eq!(decide(&lite_plugins, 16, 64 * GB), (true, true));
    }

    #[test]
    fn config_key() {
        let c: crate::config::Config = serde_json::from_str(r#"{"layouts":{},"performance":{"lite":true}}"#).unwrap();
        assert_eq!(c.performance.lite, Some(true));
        // Left out when it's the default.
        let c: crate::config::Config = serde_json::from_str(r#"{"layouts":{}}"#).unwrap();
        assert!(!serde_json::to_string(&c).unwrap().contains("performance"));
    }
}
