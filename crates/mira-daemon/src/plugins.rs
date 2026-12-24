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
    /// Hosts on this PC or the home network it wants (`localhost`,
    /// `192.168.1.20`, `nas.local`): exact names, any port. `{key}` stands
    /// for the address in the setting `key`. Reached only
    /// once the user allows each one in the admin panel. (Mira's own API
    /// there still needs its token.)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local_hosts: Vec<String>,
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
    /// "list": `widget` returns rows (`items`), shown like a feed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SettingDef {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub default: String,
    /// A key or password: the panel hides it and never reads it back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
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
    /// Rows of a "list" widget.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Row>,
}

/// A row of a "list" widget.
#[derive(Deserialize, Serialize, Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub title: String,
    #[serde(default)]
    pub sub: String,
    #[serde(default)]
    pub trailing: String,
    /// "red", "orange", "green", "blue" or nothing.
    #[serde(default)]
    pub accent: String,
    /// Run this action of the plugin when tapped, with `args`.
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub args: serde_json::Value,
}

/// The feed id a "list" widget shows as.
pub fn feed_id(plugin: &str, widget: &str) -> String {
    format!("plugin:{plugin}/{widget}")
}

impl Card {
    /// As a feed (at most 50 rows; a tap is `<plugin>/<action>/<args>`).
    pub fn feed(&self, plugin: &str, name: &str) -> mira_proto::Feed {
        mira_proto::Feed {
            title: if self.title.is_empty() { name.to_string() } else { self.title.clone() },
            status: self.sub.clone(),
            items: self
                .items
                .iter()
                .take(50)
                .map(|r| mira_proto::FeedItem {
                    title: r.title.clone(),
                    sub: r.sub.clone(),
                    trailing: r.trailing.clone(),
                    accent: r.accent.clone(),
                    tap: r.action.as_ref().filter(|a| !a.contains('/')).map(|a| format!("{plugin}/{a}/{}", r.args)),
                    image: None,
                })
                .collect(),
        }
    }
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

    /// `allowed`: the local addresses the user allowed, per plugin.
    pub fn load(
        dir: &Path,
        allowed: &BTreeMap<String, Vec<String>>,
        settings: &BTreeMap<String, BTreeMap<String, String>>,
        cards: watch::Sender<HashMap<(String, String), Card>>,
    ) -> Self {
        let mut plugins = BTreeMap::new();
        let mut failed = Vec::new();
        let _ = std::fs::create_dir_all(dir);
        // Switched off (lite mode, or in "This PC"): nothing loads, so no
        // wasmtime engine is built either.
        if !crate::perf::plugins_on() {
            info!("plugins are off (This PC → Performance)");
            return Self { dir: dir.to_path_buf(), plugins, failed, cards };
        }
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
            match load_one(&path, allowed, settings) {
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
                        local_hosts: vec![],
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

fn load_one(dir: &Path, allowed: &BTreeMap<String, Vec<String>>, settings: &BTreeMap<String, BTreeMap<String, String>>) -> Result<Loaded> {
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
        let _ = (manifest, allowed, settings);
        Err(anyhow!("this build of mirad has no plugin support"))
    }
    #[cfg(feature = "plugins")]
    {
        let mut hosts = public_hosts(&manifest.id, &manifest.hosts);
        hosts.extend(local_hosts(&wanted_hosts(&manifest, settings.get(&manifest.id)), allowed.get(&manifest.id).map_or(&[], Vec::as_slice)));
        let mut m = extism::Manifest::new([extism::Wasm::file(wasm)])
            .with_allowed_hosts(hosts.into_iter())
            .with_memory_max(1024) // 64 KiB pages -> 64 MiB
            .with_timeout(std::time::Duration::from_secs(10));
        // An HTTP answer is read into host memory before the plugin sees it.
        m.memory.max_http_response_bytes = Some(8 << 20);
        m.memory.max_var_bytes = Some(1 << 20);
        let plugin = extism::Plugin::new(&m, [], true).context("instantiating plugin")?;
        Ok(Loaded {
            manifest,
            dir: dir.to_path_buf(),
            plugin: Mutex::new(plugin),
        })
    }
}

/// The manifest's hosts minus any that would reach this PC or the LAN: the
/// admin API on 127.0.0.1 has no login, so a plugin allowed `localhost`
/// (or `*`) could change the config and run commands outside its
/// sandbox; LAN devices (routers, the phone) aren't a plugin's business
/// either. Patterns are Extism globs, so each is tried against such hosts.
#[cfg_attr(not(feature = "plugins"), allow(dead_code))]
pub fn public_hosts(id: &str, hosts: &[String]) -> Vec<String> {
    const PROBES: &[&str] = &[
        "localhost", "a.localhost", "127.0.0.1", "127.1.2.3", "0.0.0.0", "[::1]", "[::]",
        "[::ffff:127.0.0.1]", "10.0.0.1", "172.16.0.1", "192.168.1.1", "169.254.169.254",
        "100.64.0.1", "[fe80::1]", "[fd00::1]", "[fd7a:115c:a1e0::1]",
    ];
    let local_ip = |s: &str| {
        let s = s.trim_start_matches('[').trim_end_matches(']');
        match s.parse::<std::net::IpAddr>() {
            Ok(std::net::IpAddr::V4(v4)) => {
                v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified()
                    || (v4.octets()[0] == 100 && v4.octets()[1] & 0xc0 == 64)
            }
            Ok(std::net::IpAddr::V6(v6)) => {
                v6.is_loopback() || v6.is_unspecified() || (v6.segments()[0] & 0xfe00) == 0xfc00
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
                    || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback() || v4.is_private())
            }
            Err(_) => false,
        }
    };
    hosts
        .iter()
        .filter(|h| {
            let lower = h.trim().to_ascii_lowercase();
            // Character classes ([…]) aren't needed for a host name and
            // would make the probes below unreliable: refused (so are IPv6
            // literals; plugins use names).
            let bad = lower.is_empty()
                || lower.contains(['[', ']', '{', '}', '!', '\\'])
                || local_ip(&lower)
                || lower.ends_with(".localhost")
                || PROBES.iter().any(|p| glob_match(lower.as_bytes(), p.as_bytes()));
            if bad {
                warn!(plugin = id, host = %h, "plugin host refused: it would reach this PC or the LAN");
            }
            !bad
        })
        .cloned()
        .collect()
}

/// The local hosts a plugin asks for, with `{key}` replaced by the address
/// the user put in that setting ("http://nas.local:8096/" → "nas.local").
pub fn wanted_hosts(m: &Manifest, saved: Option<&BTreeMap<String, String>>) -> Vec<String> {
    m.local_hosts
        .iter()
        .filter_map(|h| {
            let Some(key) = h.strip_prefix('{').and_then(|h| h.strip_suffix('}')) else { return Some(h.clone()) };
            let def = m.settings.iter().find(|s| s.key == key && !s.secret)?;
            let v = saved.and_then(|s| s.get(key)).filter(|v| !v.trim().is_empty()).unwrap_or(&def.default).trim();
            let v = v.split_once("://").map_or(v, |(_, r)| r);
            let host = v.split(['/', '?', '#']).next()?.split(':').next()?;
            (!host.is_empty()).then(|| host.to_ascii_lowercase())
        })
        .collect()
}

/// The local hosts the plugin asks for and the user allowed: plain names
/// or addresses, no patterns.
#[cfg_attr(not(feature = "plugins"), allow(dead_code))]
pub fn local_hosts(wanted: &[String], allowed: &[String]) -> Vec<String> {
    let plain = |h: &str| !h.is_empty() && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    wanted.iter().filter(|h| plain(h) && allowed.contains(h)).cloned().collect()
}

/// `*` (any run) and `?` (one byte) glob, as Extism matches hosts.
#[cfg_attr(not(feature = "plugins"), allow(dead_code))]
fn glob_match(pat: &[u8], s: &[u8]) -> bool {
    let (mut p, mut i) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while i < s.len() {
        if p < pat.len() && (pat[p] == b'?' || pat[p] == s[i]) {
            p += 1;
            i += 1;
        } else if p < pat.len() && pat[p] == b'*' {
            star = Some(p);
            mark = i;
            p += 1;
        } else if let Some(sp) = star {
            p = sp + 1;
            mark += 1;
            i = mark;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == b'*' {
        p += 1;
    }
    p == pat.len()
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
            return format!("Blocked: {host} isn't allowed for this add-on (Integrations → Add-ons)");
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
    fn plugins_cant_reach_this_pc_or_the_lan() {
        let hosts: Vec<String> = [
            "api.github.com", "*.example.com", "*", "localhost", "127.0.0.1", "127.0.0.9", "1*",
            "*.*.*.*", "[::1]", "x.localhost", "192.168.1.20", "10.*", "loc?lhost", "[a-z]*", "",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(public_hosts("t", &hosts), ["api.github.com", "*.example.com"]);
        assert!(glob_match(b"*.example.com", b"api.example.com"));
        // Local ones: asked for and allowed, and never a pattern.
        let s = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(local_hosts(&s(&["localhost", "nas.local", "*"]), &s(&["localhost", "*", "10.0.0.1"])), ["localhost"]);
        assert!(!glob_match(b"*.example.com", b"example.org"));
    }

    #[test]
    fn a_typed_address_becomes_the_host_to_allow() {
        let m: Manifest = serde_json::from_value(serde_json::json!({
            "id": "x", "name": "X", "local_hosts": ["{address}", "{key}", "{none}", "nas.local"],
            "settings": [{ "key": "address", "label": "", "default": "" }, { "key": "key", "label": "", "secret": true }]
        }))
        .unwrap();
        let with = |a: &str| wanted_hosts(&m, Some(&BTreeMap::from([("address".into(), a.into()), ("key".into(), "s3cret".into())])));
        assert_eq!(with("http://192.168.1.20:8096/web"), ["192.168.1.20", "nas.local"]);
        assert_eq!(with(" Strip.local "), ["strip.local", "nas.local"]);
        assert_eq!(wanted_hosts(&m, None), ["nas.local"], "nothing typed yet");
    }

    /// The WLED and Jellyfin add-ons, as built, against fake devices.
    /// `MIRA_WASM_DIR=<…/wasm32-unknown-unknown/release> cargo test -p
    /// mira-daemon shipped_plugins -- --ignored`
    #[test]
    #[ignore = "needs the built plugins"]
    fn shipped_plugins_talk_to_local_devices() {
        use std::io::{Read, Write};
        let wasm = PathBuf::from(std::env::var("MIRA_WASM_DIR").expect("MIRA_WASM_DIR"));
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let _ = c.set_read_timeout(Some(std::time::Duration::from_millis(200)));
                let (mut req, mut buf) = (Vec::new(), [0u8; 4096]);
                while let Ok(n @ 1..) = c.read(&mut buf) {
                    req.extend_from_slice(&buf[..n]);
                }
                let req = String::from_utf8_lossy(&req).into_owned();
                let body = match req.split(' ').nth(1).unwrap_or_default() {
                    "/json/state" => r#"{"on":true,"bri":128}"#,
                    "/presets.json" => r#"{"0":{},"2":{"n":"Sunset"},"1":{"n":"Work"}}"#,
                    p if p.starts_with("/Sessions?") => r#"[{"Id":"ab12","UserName":"me","DeviceName":"TV","NowPlayingItem":{"Name":"Pilot","SeriesName":"Show","RunTimeTicks":36000000000},"PlayState":{"IsPaused":false,"PositionTicks":18000000000}},{"Id":"x"}]"#,
                    _ => "",
                };
                log.lock().unwrap().push(req);
                let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        let dir = std::env::temp_dir().join(format!("mira-plugins-{}", std::process::id()));
        for (id, file) in [("wled", "mira_plugin_wled.wasm"), ("jellyfin", "mira_plugin_jellyfin.wasm")] {
            std::fs::create_dir_all(dir.join(id)).unwrap();
            std::fs::copy(wasm.join(file), dir.join(id).join("plugin.wasm")).unwrap();
            let m = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins").join(id).join("mira-plugin.json");
            std::fs::copy(m, dir.join(id).join("mira-plugin.json")).unwrap();
        }
        let set = BTreeMap::from([("address".to_string(), addr), ("key".to_string(), "k3y".to_string())]);
        let settings = BTreeMap::from([("wled".to_string(), set.clone()), ("jellyfin".to_string(), set.clone())]);
        let load = |allowed: &BTreeMap<String, Vec<String>>| PluginHost::load(&dir, allowed, &settings, watch::Sender::new(HashMap::new()));

        // Not allowed yet: nothing leaves, and the error says why.
        let h = load(&BTreeMap::new());
        let e = h.get("wled").unwrap().widget("light", &set).unwrap_err().to_string();
        assert!(e.contains("127.0.0.1 isn't allowed"), "{e}");
        assert!(seen.lock().unwrap().is_empty());

        let ok = vec!["127.0.0.1".to_string()];
        let h = load(&BTreeMap::from([("wled".to_string(), ok.clone()), ("jellyfin".to_string(), ok)]));
        let wled = h.get("wled").unwrap();
        assert_eq!(wled.widget("light", &set).unwrap().value, "50%");
        let rows: Vec<_> = wled.widget("presets", &set).unwrap().items.into_iter().map(|r| (r.title, r.args)).collect();
        assert_eq!(rows, [("Work".to_string(), serde_json::json!({"id": 1})), ("Sunset".to_string(), serde_json::json!({"id": 2}))]);
        wled.action("preset", &rows[1].1, &set).unwrap();
        let last = seen.lock().unwrap().last().unwrap().clone();
        assert!(last.starts_with("POST /json/state") && last.contains(r#"{"ps":2}"#), "{last}");

        let jelly = h.get("jellyfin").unwrap();
        let c = jelly.widget("playing", &set).unwrap();
        assert_eq!((c.items.len(), c.items[0].title.as_str(), c.items[0].trailing.as_str()), (1, "Show: Pilot", "30 min left"));
        jelly.action("pause", &c.items[0].args, &set).unwrap();
        let last = seen.lock().unwrap().last().unwrap().clone();
        assert!(last.starts_with("POST /Sessions/ab12/Playing/PlayPause") && last.contains("k3y"), "{last}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
