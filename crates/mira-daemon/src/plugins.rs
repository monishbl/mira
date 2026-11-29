//! WASM plugins (G3), run with Extism.
//!
//! A plugin lives in `~/.config/mira/plugins/<id>/`:
//!
//! * `mira-plugin.json`: manifest (see [`Manifest`])
//! * `plugin.wasm`: exports `action` and/or `widget`, JSON in and out
//!
//! Plugins are sandboxed: no files, no network except the hosts their
//! manifest lists, 10 s per call, 64 MiB memory. The only things a plugin can
//! ask of the host are a toast on the phone and opening a URL on the PC.

use anyhow::{Context, Result, anyhow};
use mira_proto::TileState;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(feature = "plugins")]
use std::sync::Mutex;
use tokio::sync::watch;
use tracing::{info, warn};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// Hosts the plugin may reach over HTTP(S), e.g. `api.github.com`.
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub actions: Vec<ActionDef>,
    #[serde(default)]
    pub widgets: Vec<WidgetDef>,
    #[serde(default)]
    pub settings: Vec<SettingDef>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ActionDef {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub icon: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct WidgetDef {
    pub id: String,
    pub name: String,
    #[serde(default = "two")]
    pub w: u8,
    #[serde(default = "one")]
    pub h: u8,
    /// Seconds between refreshes (min 5).
    #[serde(default = "sixty")]
    pub refresh_s: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SettingDef {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub default: String,
}

fn one() -> u8 {
    1
}
fn two() -> u8 {
    2
}
fn sixty() -> u64 {
    60
}

/// What `action` may return.
#[derive(Deserialize, Default, Debug)]
pub struct ActionResult {
    /// Shown as a toast on the phone.
    #[serde(default)]
    pub message: Option<String>,
    /// Opened on the PC with the default handler (http/https only).
    #[serde(default)]
    pub open: Option<String>,
}

/// What `widget` returns.
#[derive(Deserialize, Serialize, Clone, Debug, Default, PartialEq)]
pub struct Card {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub sub: String,
}

pub struct Loaded {
    pub manifest: Manifest,
    pub dir: PathBuf,
    #[cfg(feature = "plugins")]
    plugin: Mutex<extism::Plugin>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Status {
    pub manifest: Manifest,
    pub dir: String,
    pub error: Option<String>,
}

pub struct PluginHost {
    pub dir: PathBuf,
    plugins: BTreeMap<String, Arc<Loaded>>,
    failed: Vec<Status>,
    /// Latest card per (plugin, widget).
    pub cards: watch::Sender<HashMap<(String, String), Card>>,
}

impl PluginHost {
    /// `$MIRA_PLUGINS_DIR`, else `~/.config/mira/plugins`.
    pub fn default_dir() -> PathBuf {
        if let Some(d) = std::env::var_os("MIRA_PLUGINS_DIR") {
            return PathBuf::from(d);
        }
        directories::ProjectDirs::from("", "", "mira")
            .map(|d| d.config_dir().join("plugins"))
            .unwrap_or_else(|| PathBuf::from("plugins"))
    }

    /// `offline`: plugins may only reach LAN hosts (their own HTTP client
    /// bypasses [`crate::net::Net`], so the guard is their host allowlist).
    pub fn load(dir: &Path, cards: watch::Sender<HashMap<(String, String), Card>>, offline: bool) -> Self {
        let mut plugins = BTreeMap::new();
        let mut failed = Vec::new();
        let _ = std::fs::create_dir_all(dir);
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let path = e.path();
            if !path.join("mira-plugin.json").exists() {
                continue;
            }
            match load_one(&path, offline) {
                Ok(l) => {
                    info!(plugin = %l.manifest.id, version = %l.manifest.version, "plugin loaded");
                    plugins.insert(l.manifest.id.clone(), Arc::new(l));
                }
                Err(err) => {
                    warn!(path = %path.display(), "plugin failed to load: {err:#}");
                    let manifest = read_manifest(&path).unwrap_or_else(|_| Manifest {
                        id: e.file_name().to_string_lossy().into_owned(),
                        name: e.file_name().to_string_lossy().into_owned(),
                        version: String::new(),
                        description: String::new(),
                        hosts: vec![],
                        actions: vec![],
                        widgets: vec![],
                        settings: vec![],
                    });
                    failed.push(Status {
                        manifest,
                        dir: path.display().to_string(),
                        error: Some(format!("{err:#}")),
                    });
                }
            }
        }
        Self {
            dir: dir.to_path_buf(),
            plugins,
            failed,
            cards,
        }
    }

    pub fn get(&self, id: &str) -> Option<Arc<Loaded>> {
        self.plugins.get(id).cloned()
    }

    pub fn all(&self) -> impl Iterator<Item = &Arc<Loaded>> {
        self.plugins.values()
    }

    pub fn status(&self) -> Vec<Status> {
        self.plugins
            .values()
            .map(|l| Status {
                manifest: l.manifest.clone(),
                dir: l.dir.display().to_string(),
                error: None,
            })
            .chain(self.failed.iter().cloned())
            .collect()
    }

    pub fn card(&self, plugin: &str, widget: &str) -> Option<TileState> {
        self.cards
            .borrow()
            .get(&(plugin.to_string(), widget.to_string()))
            .map(|c| TileState::Card {
                title: c.title.clone(),
                value: c.value.clone(),
                sub: c.sub.clone(),
            })
    }
}

fn read_manifest(dir: &Path) -> Result<Manifest> {
    let text = std::fs::read_to_string(dir.join("mira-plugin.json"))
        .context("reading mira-plugin.json")?;
    serde_json::from_str(&text).context("parsing mira-plugin.json")
}

/// The hosts a plugin may reach. Offline, only LAN names, judged by the name
/// alone because Extism resolves and dials by itself (our DNS filter never
/// sees it). Extism matches these as globs, so any pattern with a glob
/// character is dropped: `*` or `api*` is dot-less and so looks "local", yet
/// matches api.github.com.
#[cfg_attr(not(feature = "plugins"), allow(dead_code))]
fn allowed_hosts(hosts: &[String], offline: bool) -> Vec<String> {
    hosts
        .iter()
        .filter(|h| !offline || (!h.contains(['*', '?', '[']) && crate::net::local_name(h)))
        .cloned()
        .collect()
}

fn load_one(dir: &Path, offline: bool) -> Result<Loaded> {
    let manifest = read_manifest(dir)?;
    if manifest.id.is_empty()
        || !manifest
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(anyhow!("plugin id must be letters, digits, '-' or '_'"));
    }
    let wasm = dir.join("plugin.wasm");
    if !wasm.exists() {
        return Err(anyhow!("plugin.wasm missing"));
    }
    #[cfg(not(feature = "plugins"))]
    {
        let _ = (manifest, offline);
        Err(anyhow!("this build of mirad has no plugin support"))
    }
    #[cfg(feature = "plugins")]
    {
        let m = extism::Manifest::new([extism::Wasm::file(wasm)])
            .with_allowed_hosts(allowed_hosts(&manifest.hosts, offline).into_iter())
            .with_memory_max(1024) // 64 KiB pages -> 64 MiB
            .with_timeout(std::time::Duration::from_secs(10));
        let plugin = extism::Plugin::new(&m, [], true).context("instantiating plugin")?;
        Ok(Loaded {
            manifest,
            dir: dir.to_path_buf(),
            plugin: Mutex::new(plugin),
        })
    }
}

impl Loaded {
    #[cfg(not(feature = "plugins"))]
    fn call(&self, _func: &str, _input: serde_json::Value) -> Result<String> {
        Err(anyhow!("this build of mirad has no plugin support"))
    }

    #[cfg(feature = "plugins")]
    fn call(&self, func: &str, input: serde_json::Value) -> Result<String> {
        let mut p = self.plugin.lock().unwrap();
        if !p.function_exists(func) {
            return Err(anyhow!(
                "plugin `{}` has no `{func}` function",
                self.manifest.id
            ));
        }
        let out: String = p
            .call(func, input.to_string())
            .map_err(|e| anyhow!(readable(&e)))?;
        Ok(out)
    }

    /// Runs a plugin action (blocking; call from spawn_blocking).
    pub fn action(
        &self,
        action: &str,
        args: &serde_json::Value,
        settings: &BTreeMap<String, String>,
    ) -> Result<ActionResult> {
        let out = self.call(
            "action",
            serde_json::json!({ "action": action, "args": args, "settings": settings }),
        )?;
        if out.trim().is_empty() {
            return Ok(ActionResult::default());
        }
        serde_json::from_str(&out).context("plugin returned invalid JSON from `action`")
    }

    /// Computes a widget card (blocking; call from spawn_blocking).
    pub fn widget(&self, widget: &str, settings: &BTreeMap<String, String>) -> Result<Card> {
        let out = self.call(
            "widget",
            serde_json::json!({ "widget": widget, "settings": settings }),
        )?;
        serde_json::from_str(&out).context("plugin returned invalid JSON from `widget`")
    }

    /// Settings with manifest defaults filled in.
    pub fn settings(&self, saved: Option<&BTreeMap<String, String>>) -> BTreeMap<String, String> {
        self.manifest
            .settings
            .iter()
            .map(|s| {
                let v = saved
                    .and_then(|m| m.get(&s.key))
                    .cloned()
                    .unwrap_or_else(|| s.default.clone());
                (s.key.clone(), v)
            })
            .collect()
    }
}

#[cfg(feature = "plugins")]
/// Turns Extism/wasmtime errors (which lead with a wasm backtrace) into
/// something a person can act on.
fn readable(e: &extism::Error) -> String {
    let full = format!("{e:#}");
    // Extism: "HTTP request to <url> is not allowed" / "request to <url> is not allowed"
    if let Some(i) = full.find("request to ") {
        let url = full[i + 11..].split_whitespace().next().unwrap_or("");
        let host = url
            .split("://")
            .nth(1)
            .and_then(|r| r.split(['/', ':']).next())
            .unwrap_or(url);
        if full[i..].contains("is not allowed") {
            return format!("Blocked: {host} isn't in the plugin's allowed hosts");
        }
    }
    if full.contains("timeout") || full.contains("interrupt") {
        return "Plugin took too long (over 10 s)".into();
    }
    full.lines()
        .map(str::trim)
        .find(|l| {
            !l.is_empty()
                && !l.starts_with("error while executing")
                && !l.starts_with(|c: char| c.is_ascii_digit())
                && !l.contains("wasm backtrace")
        })
        .unwrap_or("plugin error")
        .chars()
        .take(160)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_drops_glob_hosts() {
        let hosts: Vec<String> = ["*", "api*", "api.github.com", "nas", "nas.lan", "192.168.1.?", "[a-z]*", "homeassistant.local"]
            .map(String::from)
            .to_vec();
        assert_eq!(allowed_hosts(&hosts, false), hosts);
        assert_eq!(allowed_hosts(&hosts, true), ["nas", "nas.lan", "homeassistant.local"]);
    }
}
