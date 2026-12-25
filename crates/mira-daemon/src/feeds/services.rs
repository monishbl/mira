//! Music services as Settings shows them, and one-tap Connect.
//!
//! Cider: when it runs (its RPC on :10767 answers, or the process is seen),
//! mirad reads the API token from Cider's own `spa-config.yml`, so Connect
//! needs no copy and paste. If the API is off or no token can be read, the
//! phone shows the few steps to do it in Cider.

use crate::hub::Hub;
use anyhow::{Result, bail};
use mira_proto::MusicService;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};

pub const CIDER_RPC: &str = "http://127.0.0.1:10767";
const YTM_RPC: &str = "http://127.0.0.1:26538";
const MPD_DEFAULT: &str = "127.0.0.1:6600";

const CIDER_GUIDE: &str = "Open Cider → Settings → Connectivity\nTurn on the API (WebSockets / RPC)\nUnder API tokens, create one and copy it\nThen tap Connect (or paste it in the admin panel)";
const YTM_GUIDE: &str = "YouTube Music → Plugins → API server: turn it on\nIf it asks for a token, paste it in the admin panel";
const MPD_GUIDE: &str = "Start MPD (it listens on 127.0.0.1:6600)";
const SPOTIFY_GUIDE: &str = "Admin panel → Integrations → Music services\nAdd your Spotify app's client id, then Connect";

// ---- Cider's settings file ------------------------------------------------------------

/// What `spa-config.yml` says about the API.
#[derive(Debug, Default, PartialEq)]
pub struct CiderSettings {
    /// (name, token) of each API token.
    pub tokens: Vec<(String, String)>,
    /// `apiTokensRequired`, if present.
    pub required: Option<bool>,
}

impl CiderSettings {
    /// A token named for Mira if there is one, else the first.
    pub fn token(&self) -> Option<&str> {
        self.tokens
            .iter()
            .find(|(n, _)| n.to_ascii_lowercase().contains("mira"))
            .or(self.tokens.first())
            .map(|(_, t)| t.as_str())
    }
}

fn unquote(v: &str) -> &str {
    let v = v.trim();
    // A trailing comment, outside quotes.
    let v = if v.starts_with(['"', '\'']) { v } else { v.split(" #").next().unwrap_or(v).trim() };
    v.strip_prefix('"').and_then(|x| x.strip_suffix('"')).or_else(|| v.strip_prefix('\'').and_then(|x| x.strip_suffix('\''))).unwrap_or(v)
}

/// Reads the API keys out of Cider's YAML without a YAML library: only the
/// block style Cider writes, tracking the key path by indentation. Tokens
/// live at `connectivity.apiTokens[].token` (UNVERIFIED by Cider's docs; seen
/// in third-party integrations), so any `apiTokens` list counts, plus loose
/// `apiToken` / `appToken` scalars from older builds.
pub fn parse_settings(text: &str) -> CiderSettings {
    // (indent, key) of the open blocks; "-" marks a list item (at its dash).
    let mut path: Vec<(usize, String)> = Vec::new();
    let mut out = CiderSettings::default();
    let mut item = (String::new(), String::new());
    let is_tokens = |k: &str| k.eq_ignore_ascii_case("apiTokens");
    // Closes blocks at or right of `indent` (`keep_eq`: an equal indent
    // stays open); a closed token item is kept.
    let close = |path: &mut Vec<(usize, String)>, item: &mut (String, String), out: &mut CiderSettings, indent: usize, keep_eq: bool| {
        while let Some((i, k)) = path.last() {
            if *i < indent || (keep_eq && *i == indent && k != "-") {
                break;
            }
            if k == "-" {
                let it = std::mem::take(item);
                if !it.1.is_empty() {
                    out.tokens.push(it);
                }
            }
            path.pop();
        }
    };
    let item_of = |path: &[(usize, String)]| path.len() >= 2 && path[path.len() - 1].1 == "-" && is_tokens(&path[path.len() - 2].1);
    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        let t = line.trim_start();
        if t.is_empty() || t.starts_with('#') || t == "---" {
            continue;
        }
        let indent = line.len() - t.len();
        if let Some(rest) = t.strip_prefix('-').filter(|r| r.is_empty() || r.starts_with(' ')) {
            // A list may sit at its key's own indent.
            close(&mut path, &mut item, &mut out, indent, true);
            if !path.last().is_some_and(|(_, k)| is_tokens(k)) {
                continue;
            }
            path.push((indent, "-".into()));
            let rest = rest.trim();
            match rest.split_once(':') {
                Some((k, v)) => set_item(&mut item, unquote(k), unquote(v)),
                // A bare token string.
                None if !rest.is_empty() => item.1 = unquote(rest).to_string(),
                None => {}
            }
            continue;
        }
        let Some((k, v)) = t.split_once(':') else { continue };
        let (k, v) = (unquote(k), v.trim());
        close(&mut path, &mut item, &mut out, indent, false);
        // `- name: x` puts the item's other keys right of the dash.
        if item_of(&path) {
            set_item(&mut item, k, unquote(v));
        }
        match k.to_ascii_lowercase().as_str() {
            "apitokensrequired" | "requiretoken" | "tokenrequired" => out.required = unquote(v).parse().ok(),
            "apitoken" | "apptoken" if !unquote(v).is_empty() => out.tokens.push((k.to_string(), unquote(v).to_string())),
            _ => {}
        }
        if v.is_empty() {
            path.push((indent, k.to_string()));
        }
    }
    close(&mut path, &mut item, &mut out, 0, false);
    out
}

fn set_item(it: &mut (String, String), k: &str, v: &str) {
    match k.to_ascii_lowercase().as_str() {
        "name" | "label" => it.0 = v.to_string(),
        "token" | "value" | "key" => it.1 = v.to_string(),
        _ => {}
    }
}

/// Where Cider 2 keeps `spa-config.yml` (UNVERIFIED beyond Linux's
/// `~/.config/sh.cider.genten`, which Cider's FAQ names): the native, the
/// Flatpak and the Windows (Store and installer) builds.
pub fn settings_paths(home: &Path, config: &Path, local: &Path, windows: bool) -> Vec<PathBuf> {
    const FILE: &str = "spa-config.yml";
    let mut v = vec![config.join("sh.cider.genten").join(FILE)];
    if windows {
        v.push(config.join("C2Windows").join(FILE));
        v.push(config.join("sh.cider.dotnet").join(FILE));
        // Store builds keep their roaming folder inside the package.
        for e in std::fs::read_dir(local.join("Packages")).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().to_ascii_lowercase().contains("cider") {
                let r = e.path().join("LocalCache").join("Roaming");
                for d in ["sh.cider.genten", "C2Windows", "sh.cider.dotnet"] {
                    v.push(r.join(d).join(FILE));
                }
            }
        }
    } else {
        for app in ["sh.cider.Cider", "sh.cider.genten"] {
            v.push(home.join(".var/app").join(app).join("config/sh.cider.genten").join(FILE));
        }
    }
    v
}

/// The newest settings file that exists, read.
pub fn read_settings() -> Option<(PathBuf, CiderSettings)> {
    let d = directories::BaseDirs::new()?;
    let paths = settings_paths(d.home_dir(), d.config_dir(), d.data_local_dir(), cfg!(windows));
    let newest = paths
        .into_iter()
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .max_by_key(|(t, _)| *t)?
        .1;
    let text = std::fs::read_to_string(&newest).ok()?;
    Some((newest, parse_settings(&text)))
}

// ---- probes ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Probe {
    Ok,
    /// Answers, but wants a (different) token.
    Denied,
    Down,
}

async fn probe_http(hub: &Hub, url: &str, auth: Option<(&str, String)>) -> Probe {
    let mut r = hub.http.get(url).timeout(Duration::from_millis(1200));
    if let Some((h, v)) = auth {
        r = r.header(h, v);
    }
    match r.send().await {
        Ok(r) if matches!(r.status().as_u16(), 401 | 403) => Probe::Denied,
        Ok(_) => Probe::Ok,
        Err(_) => Probe::Down,
    }
}

pub async fn probe_cider(hub: &Hub, token: &str) -> Probe {
    let auth = (!token.is_empty()).then(|| ("apptoken", token.to_string()));
    probe_http(hub, &format!("{CIDER_RPC}/api/v1/playback/active"), auth).await
}

async fn probe_mpd(addr: &str) -> bool {
    use tokio::io::AsyncReadExt;
    let Ok(Ok(mut s)) = tokio::time::timeout(Duration::from_millis(800), tokio::net::TcpStream::connect(addr)).await else {
        return false;
    };
    let mut b = [0u8; 6];
    matches!(tokio::time::timeout(Duration::from_millis(800), s.read_exact(&mut b)).await, Ok(Ok(_))) && &b == b"OK MPD"
}

/// Whether a process whose name contains `name` runs (for "Cider is open,
/// but its API is off").
fn process_seen(name: &str) -> bool {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
            std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim().to_ascii_lowercase().contains(name))
        })
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("tasklist")
            .args(["/NH", "/FO", "CSV"])
            .creation_flags(0x0800_0000) // no console window
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).to_ascii_lowercase().contains(name))
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = name;
        false
    }
}

// ---- Cider lyrics ---------------------------------------------------------------------

/// Lyrics from Cider itself (Apple Music's, timed). UNVERIFIED: v1's
/// `/api/v1/lyrics/:id` is documented but said not to work yet; v2's
/// `/api/v2/lyrics/current` is only described by a third-party SDK. Both are
/// tried, and any shape seen is read.
pub async fn cider_lyrics(hub: &Hub, token: &str) -> Option<(bool, Vec<mira_proto::LyricLine>)> {
    let get = |path: String| {
        let r = hub.http.get(format!("{CIDER_RPC}{path}")).timeout(Duration::from_secs(2));
        if token.is_empty() { r } else { r.header("apptoken", token) }
    };
    let json = |path: String| async move {
        let r = get(path).send().await.ok()?.error_for_status().ok()?;
        r.json::<serde_json::Value>().await.ok()
    };
    if let Some(l) = json("/api/v2/lyrics/current".into()).await.and_then(|v| parse_cider_lyrics(&v)) {
        return Some(l);
    }
    let np = json("/api/v1/playback/now-playing".into()).await?;
    let id = np["info"]["playParams"]["id"].as_str().or(np["info"]["songId"].as_str())?.to_string();
    parse_cider_lyrics(&json(format!("/api/v1/lyrics/{id}")).await?)
}

pub fn parse_cider_lyrics(v: &serde_json::Value) -> Option<(bool, Vec<mira_proto::LyricLine>)> {
    for k in ["lrc", "syncedLyrics", "lyrics"] {
        if let Some(t) = v[k].as_str().or(v["data"][k].as_str()).filter(|t| !t.trim().is_empty()) {
            return Some(crate::lyrics::from_text(t));
        }
    }
    let arr = [&v["data"]["lines"], &v["lines"], &v["data"], v].into_iter().find_map(|x| x.as_array())?;
    let text = |x: &serde_json::Value| x["text"].as_str().or(x["line"].as_str()).or(x["words"].as_str()).map(str::trim).map(String::from);
    let start = |x: &serde_json::Value| ["start", "startTime", "time", "begin"].iter().find_map(|k| x[*k].as_f64()).unwrap_or(0.0);
    // Seconds normally; a song never runs 10 hours, so bigger means ms.
    let ms = arr.iter().any(|x| start(x) > 36_000.0);
    let lines: Vec<mira_proto::LyricLine> = arr
        .iter()
        .filter(|x| x["empty"].as_bool() != Some(true))
        .filter_map(|x| Some(mira_proto::LyricLine { ms: if ms { start(x) as u64 } else { (start(x) * 1000.0).round() as u64 }, text: text(x)? }))
        .collect();
    let synced = lines.iter().any(|l| l.ms > 0);
    (!lines.is_empty()).then_some((synced, lines))
}

// ---- status ---------------------------------------------------------------------------

fn svc(id: &str, name: &str, state: &str, detail: &str, can_connect: bool, guide: &str) -> MusicService {
    MusicService {
        id: id.into(),
        name: name.into(),
        state: state.into(),
        detail: detail.into(),
        can_connect,
        guide: guide.into(),
    }
}

/// Cider's row, from what's stored and what Cider says right now.
pub fn cider_state(stored: Option<&str>, live: Probe, file_token: Option<&str>, running: bool) -> MusicService {
    let s = |state, detail, connect, guide| svc("cider", "Cider", state, detail, connect, guide);
    // An empty token (saved by older builds) is no token.
    let stored = stored.filter(|t| !t.is_empty());
    let file_token = file_token.filter(|t| !t.is_empty());
    match (stored, live) {
        (Some(_), Probe::Ok) => s("connected", "Apple Music via Cider", false, ""),
        // A new token in Cider: Connect picks it up again.
        (Some(t), Probe::Denied) if file_token.is_some_and(|f| f != t) => s("found", "Cider has a new API token", true, ""),
        (_, Probe::Denied) if stored.is_none() && file_token.is_some() => s("found", "Cider is running", true, ""),
        (_, Probe::Denied) => s("setup", "Cider wants an API token", false, CIDER_GUIDE),
        // Connect saves only a token from Cider's settings file. Without
        // one it can't help (the probe may answer tokenless either way), so
        // show the steps instead of a Connect that fails.
        (None, Probe::Ok) if file_token.is_some() => s("found", "Cider is running", true, ""),
        (None, Probe::Ok) => s("setup", "Cider wants an API token", false, CIDER_GUIDE),
        // Not "connected": nothing answers, so no green tick. The token is
        // kept for when Cider opens again.
        (Some(_), Probe::Down) if !running => s("closed", "Cider closed · token saved", false, ""),
        (_, Probe::Down) if running => s("setup", "Cider's API is off", false, CIDER_GUIDE),
        (None, Probe::Down) => s("absent", "Not running", false, ""),
        (Some(_), Probe::Down) => s("closed", "Cider closed · token saved", false, ""),
    }
}

/// Whether a Cider process runs, from a scan at most `max_age` old: the
/// scan reads every /proc/*/comm (~1,500 syscalls), and only matters while
/// Cider's API is down anyway (it answering already says it runs).
async fn cider_seen(max_age: Duration) -> bool {
    static LAST: std::sync::Mutex<Option<(std::time::Instant, bool)>> = std::sync::Mutex::new(None);
    if let Some((t, seen)) = *LAST.lock().unwrap_or_else(|e| e.into_inner())
        && t.elapsed() < max_age
    {
        return seen;
    }
    let seen = tokio::task::spawn_blocking(|| process_seen("cider")).await.unwrap_or(false);
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), seen));
    seen
}

/// The background poller's view: the process scan every 30 s at most.
pub async fn status(hub: &Hub) -> Vec<MusicService> {
    status_with(hub, Duration::from_secs(30)).await
}

/// Asked for now (the admin panel's Music services, open on screen): a
/// fresh look, give or take a couple of seconds.
pub async fn status_now(hub: &Hub) -> Vec<MusicService> {
    status_with(hub, Duration::from_secs(2)).await
}

async fn status_with(hub: &Hub, scan_age: Duration) -> Vec<MusicService> {
    let cfg = hub.config.borrow().integrations.music.clone().unwrap_or_default();
    let mut out = Vec::new();

    // Cider: a local app, asked first.
    let file = tokio::task::spawn_blocking(read_settings).await.ok().flatten();
    let file_token = file.as_ref().and_then(|(_, s)| s.token()).map(String::from);
    let stored = cfg.cider.as_deref();
    let live = probe_cider(hub, stored.or(file_token.as_deref()).unwrap_or("")).await;
    let running = live != Probe::Down || cider_seen(scan_age).await;
    out.push(cider_state(stored, live, file_token.as_deref(), running));

    // Spotify's Web API is on the internet.
    let spotify = if !cfg.spotify_refresh_token.is_empty() && hub.spotify.signed_out() {
        svc("spotify", "Spotify", "found", "Signed out by Spotify: sign in again on the PC", true, "")
    } else if !cfg.spotify_refresh_token.is_empty() {
        svc("spotify", "Spotify", "connected", "Queue and likes", false, "")
    } else if !cfg.spotify_client_id.is_empty() {
        svc("spotify", "Spotify", "found", "Sign in on the PC", true, "")
    } else {
        svc("spotify", "Spotify", "absent", "Not set up", false, SPOTIFY_GUIDE)
    };
    out.push(spotify);

    let ytm_tok = cfg.ytmusic.clone().unwrap_or_default();
    let ytm_auth = (!ytm_tok.is_empty()).then(|| ("authorization", format!("Bearer {ytm_tok}")));
    let ytm = probe_http(hub, &format!("{YTM_RPC}/api/v1/song"), ytm_auth).await;
    out.push(match (cfg.ytmusic.is_some(), ytm) {
        (true, Probe::Ok) => svc("ytmusic", "YouTube Music", "connected", "Desktop app", false, ""),
        (_, Probe::Denied) => svc("ytmusic", "YouTube Music", "setup", "Its API server wants a token", false, YTM_GUIDE),
        (false, Probe::Ok) => svc("ytmusic", "YouTube Music", "found", "Desktop app is running", true, ""),
        (true, Probe::Down) => svc("ytmusic", "YouTube Music", "connected", "Not open right now", false, ""),
        (false, Probe::Down) => svc("ytmusic", "YouTube Music", "absent", "Not running", false, ""),
    });

    let addr = cfg.mpd.clone().unwrap_or_else(|| MPD_DEFAULT.into());
    let up = probe_mpd(&addr).await;
    out.push(match (cfg.mpd.is_some(), up) {
        (true, true) => svc("mpd", "MPD", "connected", &addr, false, ""),
        (true, false) => svc("mpd", "MPD", "connected", &format!("{addr} isn't answering"), false, MPD_GUIDE),
        (false, true) => svc("mpd", "MPD", "found", &format!("Running on {addr}"), true, ""),
        (false, false) => svc("mpd", "MPD", "absent", "Not running", false, ""),
    });
    out
}

/// Settings → Connect. Returns a line for a toast.
///
/// Probing first and then changing only `integrations.music` inside a fresh
/// read-modify-write: probing Cider takes up to a few seconds, and saving a
/// copy taken before it would undo whatever changed meanwhile (a layout
/// edit, say).
pub async fn connect(hub: &Arc<Hub>, id: &str) -> Result<String> {
    type Change = Box<dyn FnOnce(&mut crate::feeds::music::MusicCfg) + Send>;
    let (msg, change): (&str, Change) = match id {
        "cider" => {
            let t = cider_token(hub).await?;
            ("Cider connected", Box::new(move |m| m.cider = Some(t)))
        }
        "ytmusic" => ("YouTube Music connected", Box::new(|m| {
            m.ytmusic.get_or_insert_default();
        })),
        "mpd" => ("MPD connected", Box::new(|m| {
            m.mpd.get_or_insert_with(|| MPD_DEFAULT.into());
        })),
        "spotify" => {
            let has_id = hub.config.borrow().integrations.music.as_ref().is_some_and(|m| !m.spotify_client_id.is_empty());
            if !has_id {
                bail!("Add your Spotify client id in the admin panel first");
            }
            // The sign-in is a browser page on the PC, served by the admin
            // panel wherever it listens.
            let url = crate::feeds::music::spotify_url_here("login");
            mira_platform::launch::launch(&url, &[])?;
            return Ok("Finish the Spotify sign-in on the PC".into());
        }
        _ => bail!("unknown music service `{id}`"),
    };
    hub.update_config(|c| {
        change(c.integrations.music.get_or_insert_default());
        true
    })?;
    refresh().notify_one();
    Ok(msg.into())
}

/// The token Connect saves for Cider: the one in Cider's settings file,
/// once Cider accepts it. Never an empty one: whether Cider's API works
/// without a token can't be told from here (the probe endpoint may answer
/// either way), and an empty token saved as "connected" would leave the
/// phone with a dead Cider and no guide.
async fn cider_token(hub: &Hub) -> Result<String> {
    let file = tokio::task::spawn_blocking(read_settings).await.ok().flatten();
    let token = file.as_ref().and_then(|(_, s)| s.token()).filter(|t| !t.is_empty()).map(String::from);
    let Some(t) = token else {
        bail!("Couldn't read Cider's API token: in Cider, Settings → Connectivity → API, create a token, or paste one into the admin panel");
    };
    match probe_cider(hub, &t).await {
        Probe::Ok => {}
        Probe::Down => bail!("Cider isn't answering: open it and turn on its API (Settings → Connectivity)"),
        Probe::Denied => bail!("Cider refused its own token: in Cider, Settings → Connectivity → API, create a new one"),
    }
    if let Some((p, _)) = &file {
        info!(file = %p.display(), "Cider token read");
    }
    Ok(t)
}

/// Nudges the poller (after a Connect).
fn refresh() -> &'static tokio::sync::Notify {
    static N: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();
    N.get_or_init(tokio::sync::Notify::new)
}

/// Keeps `hub.music_services` fresh (so "Cider found" shows up when it
/// starts).
pub fn spawn(hub: Arc<Hub>) {
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        let mut phones = crate::dev::phones();
        loop {
            // Nobody to show it to (the panel asks by itself): seldom.
            let every = if *phones.borrow_and_update() > 0 { 5 } else { 120 };
            let list = status(&hub).await;
            hub.music_services.send_if_modified(|old| {
                let changed = *old != list;
                *old = list;
                changed
            });
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(every)) => {}
                Ok(()) = phones.changed() => {}
                _ = refresh().notified() => {}
                r = cfg_rx.changed() => if r.is_err() { warn!("music services: config gone"); return },
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_cider_settings_linux() {
        let s = parse_settings(include_str!("testdata/cider-linux.yml"));
        assert_eq!(s.required, Some(true));
        assert_eq!(s.tokens, [("Stream Deck".to_string(), "sd-0001".to_string()), ("Mira".to_string(), "mira-abcdef123".to_string())]);
        assert_eq!(s.token(), Some("mira-abcdef123"));
    }

    #[test]
    fn reads_cider_settings_windows() {
        // CRLF, quoted values, the list at its key's own indent.
        let s = parse_settings(include_str!("testdata/cider-windows.yml"));
        assert_eq!(s.required, Some(false));
        assert_eq!(s.token(), Some("win-token-42"));
    }

    #[test]
    fn reads_cider_settings_without_tokens() {
        let s = parse_settings(include_str!("testdata/cider-no-tokens.yml"));
        assert_eq!(s, CiderSettings { tokens: vec![], required: Some(true) });
        assert_eq!(s.token(), None);
    }

    #[test]
    fn settings_paths_per_os() {
        let (h, c, l) = (Path::new("/home/u"), Path::new("/home/u/.config"), Path::new("/home/u/.local/share"));
        let lin = settings_paths(h, c, l, false);
        assert_eq!(lin[0], Path::new("/home/u/.config/sh.cider.genten/spa-config.yml"));
        assert!(lin.contains(&PathBuf::from("/home/u/.var/app/sh.cider.Cider/config/sh.cider.genten/spa-config.yml")));

        let d = std::env::temp_dir().join(format!("mira-cider-{}", std::process::id()));
        std::fs::create_dir_all(d.join("Packages/CiderCollective.Cider_a6qxe093bx5xj")).unwrap();
        let win = settings_paths(&d, &d.join("Roaming"), &d, true);
        assert!(win.contains(&d.join("Roaming/C2Windows/spa-config.yml")));
        assert!(win.contains(&d.join("Packages/CiderCollective.Cider_a6qxe093bx5xj/LocalCache/Roaming/sh.cider.genten/spa-config.yml")));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn cider_lyrics_shapes() {
        let v = serde_json::json!({"data": {"source": {"provider": "apple-music"}, "lines": [
            {"start": 12.3, "end": 15.0, "text": "First", "empty": false},
            {"start": 15.0, "text": "", "empty": true},
            {"start": 16.5, "text": "Second"}]}});
        let (synced, l) = parse_cider_lyrics(&v).unwrap();
        assert!(synced);
        assert_eq!(l.iter().map(|l| (l.ms, l.text.as_str())).collect::<Vec<_>>(), [(12_300, "First"), (16_500, "Second")]);
        let (synced, l) = parse_cider_lyrics(&serde_json::json!({"lrc": "[00:01.00]a"})).unwrap();
        assert!(synced && l[0].ms == 1000);
        assert!(parse_cider_lyrics(&serde_json::json!([])).is_none()); // v1 today
    }

    #[test]
    fn cider_states() {
        let st = |stored, live, file, running| {
            let s = cider_state(stored, live, file, running);
            (s.state, s.can_connect, !s.guide.is_empty())
        };
        let r = |a: &str, b, c| (a.to_string(), b, c);
        assert_eq!(st(None, Probe::Denied, Some("t"), true), r("found", true, false));
        assert_eq!(st(None, Probe::Ok, Some("t"), true), r("found", true, false));
        // No token anywhere: the guide, not a Connect that would save none.
        assert_eq!(st(None, Probe::Ok, None, true), r("setup", false, true));
        assert_eq!(st(Some(""), Probe::Ok, None, true), r("setup", false, true));
        assert_eq!(st(None, Probe::Ok, Some(""), true), r("setup", false, true));
        assert_eq!(st(None, Probe::Denied, None, true), r("setup", false, true)); // token unreadable
        assert_eq!(st(None, Probe::Down, None, true), r("setup", false, true)); // API off
        assert_eq!(st(None, Probe::Down, None, false), r("absent", false, false));
        assert_eq!(st(Some("t"), Probe::Ok, Some("t"), true), r("connected", false, false));
        assert_eq!(st(Some("old"), Probe::Denied, Some("new"), true), r("found", true, false));
        // Closed with a token saved: neutral, not a green "Connected".
        assert_eq!(st(Some("t"), Probe::Down, Some("t"), false), r("closed", false, false));
        assert_eq!(cider_state(Some("t"), Probe::Down, None, false).detail, "Cider closed · token saved");
    }
}
