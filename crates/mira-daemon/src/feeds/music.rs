//! Music services and the play queue (C2).
//!
//! * Spotify — Web API with your own app's client id (PKCE, no secret).
//!   Reading the queue works on free accounts; tapping a queued track skips
//!   to it with media keys, so that works without Premium too.
//! * Cider (Apple Music) — its local RPC on :10767.
//! * YouTube Music desktop app (th-ch) — its API server plugin on :26538.
//! * MPD — the plain protocol on :6600.
//!
//! The queue shown is the one of the player that's currently playing.

use crate::hub::Hub;
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use mira_proto::{Feed, FeedItem, MediaCmd};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tracing::warn;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct MusicCfg {
    /// Spotify app client id (developer.spotify.com → Create app, redirect
    /// URI http://<admin address>/api/spotify/callback, by default
    /// http://127.0.0.1:7700/api/spotify/callback).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub spotify_client_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub spotify_refresh_token: String,
    /// Cider: Settings → Connectivity → API token (empty if auth is off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cider: Option<String>,
    /// YouTube Music desktop: API server plugin token (empty if auth is off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ytmusic: Option<String>,
    /// MPD address, e.g. "127.0.0.1:6600".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mpd: Option<String>,
}

/// The admin panel's address (`--admin`), set once at startup, so the Spotify
/// sign-in comes back to where mirad actually listens.
static ADMIN: std::sync::OnceLock<std::net::SocketAddr> = std::sync::OnceLock::new();

pub fn set_admin_addr(a: std::net::SocketAddr) {
    let _ = ADMIN.set(a);
}

/// The admin panel's port, for sign-ins that come back to it.
pub fn admin_port() -> u16 {
    ADMIN.get().map_or(7700, |a| a.port())
}

/// `http://<admin>/api/spotify/<path>`. A wildcard bind (0.0.0.0, [::]) is
/// reached on loopback, which is also the only plain-http redirect host
/// Spotify accepts.
pub fn spotify_url(admin: std::net::SocketAddr, path: &str) -> String {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    let ip = match admin.ip() {
        IpAddr::V4(v) if v.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(v) if v.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    format!("http://{}/api/spotify/{path}", std::net::SocketAddr::new(ip, admin.port()))
}

/// `spotify_url` for this mirad's admin address.
pub fn spotify_url_here(path: &str) -> String {
    spotify_url(*ADMIN.get().unwrap_or(&([127, 0, 0, 1], 7700).into()), path)
}

/// The OAuth redirect URI (register this one in the Spotify app).
pub fn spotify_redirect() -> String {
    spotify_url_here("callback")
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    Spotify,
    Cider,
    YtMusic,
    Mpd,
}

impl Source {
    fn id(self) -> &'static str {
        match self {
            Source::Spotify => "spotify",
            Source::Cider => "cider",
            Source::YtMusic => "ytmusic",
            Source::Mpd => "mpd",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Source::Spotify => "Spotify",
            Source::Cider => "Apple Music",
            Source::YtMusic => "YouTube Music",
            Source::Mpd => "MPD",
        }
    }
    fn from_id(s: &str) -> Option<Self> {
        [Source::Spotify, Source::Cider, Source::YtMusic, Source::Mpd]
            .into_iter()
            .find(|x| x.id() == s)
    }
    /// Which source an MPRIS/GSMTC player name belongs to.
    fn for_player(player: &str) -> Option<Self> {
        let p = player.to_ascii_lowercase();
        if p.contains("spotify") {
            Some(Source::Spotify)
        } else if p.contains("cider") {
            Some(Source::Cider)
        } else if p.contains("youtube") || p.contains("ytm") {
            Some(Source::YtMusic)
        } else if p.contains("mpd") {
            Some(Source::Mpd)
        } else {
            None
        }
    }
}

/// One queued track.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub length_s: u64,
    /// Index the source uses to jump to it.
    pub index: usize,
    /// Cover art URL.
    pub art: Option<String>,
}

fn mmss(s: u64) -> String {
    if s == 0 {
        String::new()
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// A queue: what's playing, what comes next, what already played (oldest first).
pub type Queue = (Option<Track>, Vec<Track>, Vec<Track>);

pub fn to_feed(src: Source, now: Option<&Track>, upcoming: &[Track], past: &[Track]) -> Feed {
    let mut items = Vec::new();
    // Recently played first (oldest → newest), so lists read in order.
    for t in past.iter().rev().take(12).rev() {
        items.push(FeedItem {
            title: t.title.clone(),
            sub: t.artist.clone(),
            trailing: mmss(t.length_s),
            accent: "past".into(),
            tap: Some(format!("{}:{}", src.id(), t.index)),
            image: t.art.clone(),
        });
    }
    if let Some(t) = now {
        items.push(FeedItem {
            title: t.title.clone(),
            sub: format!("Now playing · {}", t.artist),
            trailing: mmss(t.length_s),
            accent: "green".into(),
            tap: None,
            image: t.art.clone(),
        });
    }
    for t in upcoming.iter().take(40) {
        items.push(FeedItem {
            title: t.title.clone(),
            sub: t.artist.clone(),
            trailing: mmss(t.length_s),
            accent: String::new(),
            tap: Some(format!("{}:{}", src.id(), t.index)),
            image: t.art.clone(),
        });
    }
    Feed {
        title: format!("Up next · {}", src.label()),
        status: format!("{} queued", upcoming.len()),
        items,
    }
}

// ---- Spotify -----------------------------------------------------------------

pub struct Spotify {
    access: Mutex<Option<(String, Instant)>>,
    /// PKCE verifier of a login in progress.
    pub verifier: Mutex<Option<String>>,
    /// Spotify said the sign-in is over (revoked, or the app was changed).
    signed_out: std::sync::atomic::AtomicBool,
}

impl Spotify {
    pub fn new() -> Self {
        Self {
            access: Mutex::new(None),
            verifier: Mutex::new(None),
            signed_out: Default::default(),
        }
    }

    pub fn signed_out(&self) -> bool {
        self.signed_out.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// URL to send the browser to.
    pub fn login_url(&self, client_id: &str) -> String {
        use rand::Rng;
        let verifier: String = rand::rng()
            .sample_iter(rand::distr::Alphanumeric)
            .take(64)
            .map(char::from)
            .collect();
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(Sha256::digest(verifier.as_bytes()));
        *self.verifier.lock().unwrap() = Some(verifier);
        let mut u = reqwest::Url::parse("https://accounts.spotify.com/authorize").unwrap();
        u.query_pairs_mut()
            .append_pair("client_id", client_id)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", &spotify_redirect())
            .append_pair("code_challenge_method", "S256")
            .append_pair("code_challenge", &challenge)
            .append_pair(
                "scope",
                "user-read-playback-state user-read-currently-playing user-library-read user-library-modify user-read-recently-played user-modify-playback-state playlist-read-private",
            );
        u.to_string()
    }

    /// Exchanges the callback code; returns the refresh token.
    pub async fn finish_login(
        &self,
        http: &crate::net::Net,
        client_id: &str,
        code: &str,
    ) -> Result<String> {
        let verifier = self
            .verifier
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| anyhow!("no login in progress"))?;
        let redirect = spotify_redirect();
        let v: Value = http
            .post("https://accounts.spotify.com/api/token")
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", redirect.as_str()),
                ("client_id", client_id),
                ("code_verifier", &verifier),
            ])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        self.store(&v);
        v["refresh_token"]
            .as_str()
            .map(String::from)
            .context("no refresh token")
    }

    fn store(&self, v: &Value) {
        self.signed_out.store(false, std::sync::atomic::Ordering::Relaxed);
        if let Some(t) = v["access_token"].as_str() {
            let ttl = v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60);
            *self.access.lock().unwrap() =
                Some((t.to_string(), Instant::now() + Duration::from_secs(ttl)));
        }
    }

    pub async fn token(&self, hub: &Hub, cfg: &MusicCfg) -> Result<String> {
        if let Some((t, until)) = self.access.lock().unwrap().clone()
            && Instant::now() < until
        {
            return Ok(t);
        }
        if cfg.spotify_refresh_token.is_empty() {
            bail!("Spotify isn't connected");
        }
        let v = hub
            .http
            .post("https://accounts.spotify.com/api/token")
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", cfg.spotify_refresh_token.as_str()),
                ("client_id", cfg.spotify_client_id.as_str()),
            ])
            .send()
            .await?;
        // "invalid_grant": this sign-in never works again.
        if v.status() == reqwest::StatusCode::BAD_REQUEST {
            self.signed_out.store(true, std::sync::atomic::Ordering::Relaxed);
            bail!("Spotify needs you to sign in again (admin panel → Apps & services)");
        }
        let v: Value = v
            .error_for_status()?
            .json()
            .await?;
        self.store(&v);
        // Spotify may rotate the refresh token.
        if let Some(r) = v["refresh_token"].as_str()
            && r != cfg.spotify_refresh_token
        {
            let _ = hub.update_config(|c| c.integrations.music.as_mut().map(|m| m.spotify_refresh_token = r.to_string()).is_some());
        }
        self.access
            .lock()
            .unwrap()
            .clone()
            .map(|a| a.0)
            .context("no access token")
    }

    /// The Spotify id of the song playing now (None when nothing is).
    async fn current_id(&self, hub: &Hub, cfg: &MusicCfg) -> Result<Option<String>> {
        let tok = self.token(hub, cfg).await?;
        let r = hub.http.get("https://api.spotify.com/v1/me/player/currently-playing").bearer_auth(tok).send().await?;
        if r.status() == reqwest::StatusCode::NO_CONTENT {
            return Ok(None);
        }
        let v: Value = r.error_for_status()?.json().await?;
        Ok(v["item"]["id"].as_str().map(str::to_string))
    }

    /// Whether the playing song is in your Spotify library (None: Spotify
    /// isn't connected, or was connected before Mira asked for the library).
    pub async fn liked(&self, hub: &Hub) -> Option<bool> {
        let cfg = hub.config.borrow().integrations.music.clone()?;
        if cfg.spotify_refresh_token.is_empty() {
            return None;
        }
        let id = self.current_id(hub, &cfg).await.ok()??;
        let tok = self.token(hub, &cfg).await.ok()?;
        let v: Value = hub
            .http
            .get("https://api.spotify.com/v1/me/library/contains")
            .query(&[("uris", format!("spotify:track:{id}"))])
            .bearer_auth(tok)
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json()
            .await
            .ok()?;
        v[0].as_bool()
    }

    /// Saves (or removes) the playing song in your Spotify library.
    pub async fn set_liked(&self, hub: &Hub, on: bool) -> Result<()> {
        let cfg = hub.config.borrow().integrations.music.clone().context("Spotify isn't set up")?;
        let id = self.current_id(hub, &cfg).await?.context("nothing playing on Spotify")?;
        let tok = self.token(hub, &cfg).await?;
        // (Spotify removed /me/tracks for this in February 2026.)
        let url = "https://api.spotify.com/v1/me/library";
        let req = if on { hub.http.put(url) } else { hub.http.delete(url) };
        // Spotify wants a length even for an empty body.
        req.header("content-length", "0").query(&[("uris", format!("spotify:track:{id}"))]).bearer_auth(tok).send().await?.error_for_status()?;
        Ok(())
    }

    async fn queue(&self, hub: &Hub, cfg: &MusicCfg) -> Result<Queue> {
        let tok = self.token(hub, cfg).await?;
        let r = hub
            .http
            .get("https://api.spotify.com/v1/me/player/queue")
            .bearer_auth(tok)
            .send()
            .await?;
        if r.status() == reqwest::StatusCode::NO_CONTENT {
            return Ok((None, vec![], vec![]));
        }
        let v: Value = r.error_for_status()?.json().await?;
        let (now, up) = parse_spotify(&v);
        Ok((now, up, vec![]))
    }
}

fn spotify_track(t: &Value, index: usize) -> Track {
    let artist = t["artists"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x["name"].as_str())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .or_else(|| t["show"]["name"].as_str().map(String::from))
        .unwrap_or_default();
    Track {
        title: t["name"].as_str().unwrap_or("").into(),
        artist,
        length_s: t["duration_ms"].as_u64().unwrap_or(0) / 1000,
        index,
        // Medium-size cover (album for tracks, show/episode for podcasts).
        art: t["album"]["images"]
            .as_array()
            .or(t["images"].as_array())
            .and_then(|i| i.get(1).or(i.first()))
            .and_then(|i| i["url"].as_str())
            .map(String::from),
    }
}

pub fn parse_spotify(v: &Value) -> (Option<Track>, Vec<Track>) {
    let now = v["currently_playing"]
        .as_object()
        .map(|_| spotify_track(&v["currently_playing"], 0));
    let q = v["queue"]
        .as_array()
        .map(|a| {
            a.iter()
                .enumerate()
                .map(|(i, t)| spotify_track(t, i))
                .collect()
        })
        .unwrap_or_default();
    (now, q)
}

// ---- Cider ---------------------------------------------------------------------

const CIDER: &str = "http://127.0.0.1:10767/api/v1/playback";

fn cider_req(
    http: &crate::net::Net,
    method: reqwest::Method,
    path: &str,
    token: &str,
) -> reqwest::RequestBuilder {
    let r = http
        .request(method, format!("{CIDER}{path}"))
        .timeout(Duration::from_secs(3));
    if token.is_empty() {
        r
    } else {
        r.header("apptoken", token)
    }
}

/// A call to Cider's own API with the saved token.
pub async fn cider_call(hub: &Hub, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<reqwest::Response> {
    let token = hub.config.borrow().integrations.music.as_ref().and_then(|m| m.cider.clone()).context("Cider isn't connected")?;
    // Apple's lists take it a moment.
    let mut r = hub.http.request(method, format!("http://127.0.0.1:10767{path}")).timeout(Duration::from_secs(10));
    if !token.is_empty() {
        r = r.header("apptoken", token);
    }
    if let Some(b) = &body {
        r = r.json(b);
    }
    Ok(r.send().await?.error_for_status()?)
}

/// Whether the song this player plays is a favourite (None: can't tell).
pub async fn liked(hub: &Hub, player: &str) -> Option<bool> {
    let cfg = hub.config.borrow().integrations.music.clone()?;
    match Source::for_player(player)? {
        Source::Spotify => hub.spotify.liked(hub).await,
        Source::Cider => {
            cfg.cider.as_ref()?;
            let v: Value = cider_call(hub, reqwest::Method::GET, "/api/v1/playback/now-playing", None).await.ok()?.json().await.ok()?;
            v["info"]["inFavorites"].as_bool()
        }
        Source::YtMusic => {
            let tok = cfg.ytmusic?;
            let v: Value = ytm_req(&hub.http, reqwest::Method::GET, "/like-state", &tok).send().await.ok()?.error_for_status().ok()?.json().await.ok()?;
            Some(v.get("state")?.as_str() == Some("LIKE"))
        }
        Source::Mpd => None,
    }
}

pub async fn set_liked(hub: &Hub, player: &str, on: bool) -> Result<()> {
    match Source::for_player(player) {
        Some(Source::Cider) => {
            cider_call(hub, reqwest::Method::POST, "/api/v1/playback/set-rating", Some(json!({ "rating": i32::from(on) }))).await?;
        }
        Some(Source::YtMusic) => {
            // Its button toggles: only pressed when that changes something.
            if liked(hub, player).await.context("YouTube Music isn't answering")? != on {
                let tok = hub.config.borrow().integrations.music.as_ref().and_then(|m| m.ytmusic.clone()).unwrap_or_default();
                ytm_req(&hub.http, reqwest::Method::POST, "/like", &tok).send().await?.error_for_status()?;
            }
        }
        _ => hub.spotify.set_liked(hub, on).await?,
    }
    Ok(())
}

pub fn parse_cider(v: &Value, playing: Option<&Value>) -> Queue {
    let arr = v
        .as_array()
        .cloned()
        .or_else(|| v["queue"].as_array().cloned())
        .unwrap_or_default();
    let track = |i: usize, x: &Value| {
        let a = &x["attributes"];
        Track {
            title: a["name"].as_str().unwrap_or("").into(),
            artist: a["artistName"].as_str().unwrap_or("").into(),
            length_s: a["durationInMillis"].as_u64().unwrap_or(0) / 1000,
            index: i,
            art: a["artwork"]["url"]
                .as_str()
                .map(|u| u.replace("{w}", "300").replace("{h}", "300")),
        }
    };
    // The queue keeps played tracks; find the playing one: an explicit
    // marker if present, else match Cider's now-playing (id, then name).
    let id_of = |x: &Value| {
        x["attributes"]["playParams"]["id"]
            .as_str()
            .or(x["playParams"]["id"].as_str())
            .or(x["id"].as_str())
            .map(String::from)
    };
    let cur = arr
        .iter()
        .position(|x| {
            x["_state"]["current"].as_u64() == Some(2)
                || x["_state"]["current"].as_bool() == Some(true)
        })
        .or_else(|| {
            let np = playing?;
            let want = id_of(np);
            want.as_ref()
                .and_then(|w| arr.iter().position(|x| id_of(x).as_ref() == Some(w)))
                .or_else(|| {
                    let (n, a) = (
                        np["name"].as_str()?,
                        np["artistName"].as_str().unwrap_or(""),
                    );
                    arr.iter().position(|x| {
                        x["attributes"]["name"].as_str() == Some(n)
                            && x["attributes"]["artistName"].as_str().unwrap_or("") == a
                    })
                })
        });
    match cur {
        Some(c) => (
            Some(track(c, &arr[c])),
            arr.iter()
                .enumerate()
                .skip(c + 1)
                .map(|(i, x)| track(i, x))
                .collect(),
            arr.iter()
                .enumerate()
                .take(c)
                .map(|(i, x)| track(i, x))
                .collect(),
        ),
        None => (
            None,
            arr.iter().enumerate().map(|(i, x)| track(i, x)).collect(),
            vec![],
        ),
    }
}

// ---- YouTube Music desktop ----------------------------------------------------

const YTM: &str = "http://127.0.0.1:26538/api/v1";

fn runs(v: &Value) -> String {
    v["runs"]
        .as_array()
        .map(|r| {
            r.iter()
                .filter_map(|x| x["text"].as_str())
                .collect::<String>()
        })
        .or_else(|| v["simpleText"].as_str().map(String::from))
        .unwrap_or_default()
}

fn parse_len(s: &str) -> u64 {
    s.split(':')
        .fold(0, |acc, p| acc * 60 + p.parse::<u64>().unwrap_or(0))
}

fn ytm_thumb(r: &Value) -> Option<String> {
    r["thumbnail"]["thumbnails"].as_array()?.last()?["url"]
        .as_str()
        .map(String::from)
}

pub fn parse_ytm(v: &Value) -> Queue {
    let items = v["items"].as_array().cloned().unwrap_or_default();
    let mut now = None;
    let mut up = Vec::new();
    let mut past = Vec::new();
    let mut seen_current = false;
    for (i, it) in items.iter().enumerate() {
        let r = it.get("playlistPanelVideoRenderer").or_else(|| {
            it["playlistPanelVideoWrapperRenderer"]["primaryRenderer"]
                .get("playlistPanelVideoRenderer")
        });
        let Some(r) = r else { continue };
        let t = Track {
            title: runs(&r["title"]),
            artist: runs(&r["shortBylineText"]),
            length_s: parse_len(&runs(&r["lengthText"])),
            index: i,
            art: ytm_thumb(r),
        };
        if r["selected"].as_bool() == Some(true) {
            now = Some(t);
            seen_current = true;
        } else if seen_current {
            up.push(t);
        } else {
            past.push(t);
        }
    }
    if !seen_current {
        // Nothing selected: show the whole queue.
        return (
            None,
            items
                .iter()
                .enumerate()
                .filter_map(|(i, it)| {
                    let r = it.get("playlistPanelVideoRenderer")?;
                    Some(Track {
                        title: runs(&r["title"]),
                        artist: runs(&r["shortBylineText"]),
                        length_s: parse_len(&runs(&r["lengthText"])),
                        index: i,
                        art: ytm_thumb(r),
                    })
                })
                .collect(),
            vec![],
        );
    }
    (now, up, past)
}

fn ytm_req(
    http: &crate::net::Net,
    method: reqwest::Method,
    path: &str,
    token: &str,
) -> reqwest::RequestBuilder {
    let r = http
        .request(method, format!("{YTM}{path}"))
        .timeout(Duration::from_secs(3));
    if token.is_empty() {
        r
    } else {
        r.bearer_auth(token)
    }
}

// ---- MPD -----------------------------------------------------------------------

async fn mpd(addr: &str, cmd: &str) -> Result<Vec<(String, String)>> {
    let stream = tokio::time::timeout(Duration::from_secs(2), tokio::net::TcpStream::connect(addr))
        .await??;
    let (r, mut w) = stream.into_split();
    let mut lines = BufReader::new(r).lines();
    let hello = lines.next_line().await?.unwrap_or_default();
    if !hello.starts_with("OK MPD") {
        bail!("not an MPD server");
    }
    w.write_all(format!("{cmd}\n").as_bytes()).await?;
    let mut out = Vec::new();
    while let Some(l) = lines.next_line().await? {
        if l == "OK" {
            break;
        }
        if let Some(e) = l.strip_prefix("ACK ") {
            bail!("mpd: {e}");
        }
        if let Some((k, v)) = l.split_once(": ") {
            out.push((k.to_string(), v.to_string()));
        }
    }
    Ok(out)
}

pub fn parse_mpd(playlist: &[(String, String)], current_pos: Option<usize>) -> Queue {
    let mut tracks: Vec<Track> = Vec::new();
    for (k, v) in playlist {
        match k.as_str() {
            "file" => tracks.push(Track {
                title: v.rsplit('/').next().unwrap_or(v).into(),
                artist: String::new(),
                length_s: 0,
                index: tracks.len(),
                art: None,
            }),
            "Title" => {
                if let Some(t) = tracks.last_mut() {
                    t.title = v.clone()
                }
            }
            "Artist" => {
                if let Some(t) = tracks.last_mut() {
                    t.artist = v.clone()
                }
            }
            "Time" => {
                if let Some(t) = tracks.last_mut() {
                    t.length_s = v.parse().unwrap_or(0)
                }
            }
            "Pos" => {
                if let Some(t) = tracks.last_mut() {
                    t.index = v.parse().unwrap_or(t.index)
                }
            }
            _ => {}
        }
    }
    match current_pos.and_then(|p| tracks.iter().position(|t| t.index == p)) {
        Some(c) => (
            Some(tracks[c].clone()),
            tracks[c + 1..].to_vec(),
            tracks[..c].to_vec(),
        ),
        None => (None, tracks, vec![]),
    }
}

// ---- polling -------------------------------------------------------------------

async fn read(hub: &Hub, spotify: &Spotify, cfg: &MusicCfg, src: Source) -> Result<Queue> {
    match src {
        Source::Spotify => spotify.queue(hub, cfg).await,
        Source::Cider => {
            let tok = cfg.cider.clone().unwrap_or_default();
            let v: Value = cider_req(&hub.http, reqwest::Method::GET, "/queue", &tok)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            // What's playing, to place it in the queue.
            let playing = cider_req(&hub.http, reqwest::Method::GET, "/now-playing", &tok)
                .send()
                .await
                .ok()
                .and_then(|r| r.error_for_status().ok());
            let playing = match playing {
                Some(r) => r.json::<Value>().await.ok().map(|v| {
                    if v["info"].is_object() {
                        v["info"].clone()
                    } else {
                        v
                    }
                }),
                None => None,
            };
            Ok(parse_cider(&v, playing.as_ref()))
        }
        Source::YtMusic => {
            let tok = cfg.ytmusic.clone().unwrap_or_default();
            let v: Value = ytm_req(&hub.http, reqwest::Method::GET, "/queue", &tok)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            Ok(parse_ytm(&v))
        }
        Source::Mpd => {
            let addr = cfg.mpd.clone().unwrap_or_else(|| "127.0.0.1:6600".into());
            let cur = mpd(&addr, "status")
                .await?
                .into_iter()
                .find(|(k, _)| k == "song")
                .and_then(|(_, v)| v.parse().ok());
            Ok(parse_mpd(&mpd(&addr, "playlistinfo").await?, cur))
        }
    }
}

/// Local apps first, the Spotify Web API last (local-first, even online).
fn configured(cfg: &MusicCfg) -> Vec<Source> {
    let mut v = Vec::new();
    if cfg.cider.is_some() {
        v.push(Source::Cider);
    }
    if cfg.ytmusic.is_some() {
        v.push(Source::YtMusic);
    }
    if cfg.mpd.is_some() {
        v.push(Source::Mpd);
    }
    if !cfg.spotify_refresh_token.is_empty() {
        v.push(Source::Spotify);
    }
    v
}

/// Jumps to a queued track ("<source>:<index>").
/// Wakes the queue poller (after a jump, so phones see the new order now).
fn poke() -> &'static tokio::sync::Notify {
    static N: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();
    N.get_or_init(tokio::sync::Notify::new)
}

async fn jump(hub: Arc<Hub>, spotify_upcoming: usize, tap: String) -> Result<()> {
    let r = jump_inner(hub, spotify_upcoming, tap).await;
    // Let the player settle, then re-read the queue right away.
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_millis(350)).await;
        poke().notify_one();
    });
    r
}

async fn jump_inner(hub: Arc<Hub>, spotify_upcoming: usize, tap: String) -> Result<()> {
    let (src, idx) = tap.split_once(':').context("bad tap")?;
    let idx: usize = idx.parse()?;
    let cfg = hub
        .config
        .borrow()
        .integrations
        .music
        .clone()
        .unwrap_or_default();
    match Source::from_id(src).context("unknown source")? {
        Source::Spotify => {
            // No Premium needed: skip forward with media keys.
            let media = hub.media.as_ref().context("media control unavailable")?;
            for _ in 0..=idx.min(spotify_upcoming) {
                media.control(MediaCmd::Next).await?;
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Source::Cider => {
            cider_req(
                &hub.http,
                reqwest::Method::POST,
                "/queue/change-to-index",
                &cfg.cider.unwrap_or_default(),
            )
            .json(&json!({ "index": idx }))
            .send()
            .await?
            .error_for_status()?;
        }
        Source::YtMusic => {
            ytm_req(
                &hub.http,
                reqwest::Method::PATCH,
                "/queue",
                &cfg.ytmusic.unwrap_or_default(),
            )
            .json(&json!({ "index": idx }))
            .send()
            .await?
            .error_for_status()?;
        }
        Source::Mpd => {
            mpd(
                cfg.mpd.as_deref().unwrap_or("127.0.0.1:6600"),
                &format!("play {idx}"),
            )
            .await?;
        }
    }
    Ok(())
}

pub fn spawn(hub: Arc<Hub>) {
    let upcoming = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    {
        let (h, up) = (hub.clone(), upcoming.clone());
        hub.on_feed_tap(
            "queue",
            Arc::new(move |tap| {
                Box::pin(jump(
                    h.clone(),
                    up.load(std::sync::atomic::Ordering::Relaxed),
                    tap,
                ))
            }),
        );
    }
    tokio::spawn(async move {
        let mut np_rx = hub.media.as_ref().map(|m| m.now_playing());
        let mut cfg_rx = hub.config.subscribe();
        let mut failures: std::collections::HashMap<&'static str, String> = Default::default();
        loop {
            let cfg = hub
                .config
                .borrow()
                .integrations
                .music
                .clone()
                .unwrap_or_default();
            let sources = configured(&cfg);
            if sources.is_empty() {
                hub.feeds.send_if_modified(|m| m.remove("queue").is_some());
                let _ = cfg_rx.changed().await;
                continue;
            }
            // Prefer the source that matches what's playing right now.
            let player = hub
                .media
                .as_ref()
                .and_then(|m| m.now_playing().borrow().clone())
                .map(|n| n.player);
            let playing = player.as_deref().and_then(Source::for_player);
            let mut order = sources.clone();
            if let Some(p) = playing
                && let Some(i) = order.iter().position(|s| *s == p)
            {
                let s = order.remove(i);
                order.insert(0, s);
            }
            let mut shown = false;
            for &src in &order {
                match read(&hub, &hub.spotify, &cfg, src).await {
                    Ok((now, up, past)) if now.is_some() || !up.is_empty() => {
                        if src == Source::Spotify {
                            upcoming.store(up.len(), std::sync::atomic::Ordering::Relaxed);
                        }
                        failures.remove(src.id());
                        hub.set_feed("queue", to_feed(src, now.as_ref(), &up, &past));
                        shown = true;
                        break;
                    }
                    Ok(_) => {}
                    Err(e) => {
                        let msg = format!("{e:#}");
                        if failures.insert(src.id(), msg.clone()).as_ref() != Some(&msg) {
                            warn!("{}: {msg}", src.label());
                        }
                    }
                }
            }
            if !shown {
                let status = if failures.is_empty() {
                    "nothing playing".to_string()
                } else {
                    failures.keys().copied().collect::<Vec<_>>().join(", ") + " unreachable"
                };
                hub.set_feed(
                    "queue",
                    Feed {
                        title: "Up next".into(),
                        status,
                        items: vec![],
                    },
                );
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                _ = poke().notified() => {}
                // Track changed: the queue moved too.
                Some(()) = async {
                    match np_rx.as_mut() {
                        Some(r) => r.changed().await.ok(),
                        None => std::future::pending().await,
                    }
                } => {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                Ok(()) = cfg_rx.changed() => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotify_urls_follow_the_admin_address() {
        let a = |s: &str| s.parse::<std::net::SocketAddr>().unwrap();
        assert_eq!(spotify_url(a("127.0.0.1:7700"), "callback"), "http://127.0.0.1:7700/api/spotify/callback");
        assert_eq!(spotify_url(a("127.0.0.1:8800"), "login"), "http://127.0.0.1:8800/api/spotify/login");
        assert_eq!(spotify_url(a("0.0.0.0:9000"), "callback"), "http://127.0.0.1:9000/api/spotify/callback");
        assert_eq!(spotify_url(a("[::]:9000"), "callback"), "http://[::1]:9000/api/spotify/callback");
        assert_eq!(spotify_url(a("100.64.1.2:7700"), "login"), "http://100.64.1.2:7700/api/spotify/login");
    }

    #[test]
    fn spotify_queue() {
        let v = json!({"currently_playing": {"name": "A", "duration_ms": 200000, "artists": [{"name": "X"}, {"name": "Y"}]},
                       "queue": [{"name": "B", "duration_ms": 61000, "artists": [{"name": "Z"}]},
                                 {"name": "Ep", "duration_ms": 0, "show": {"name": "Pod"}}]});
        let (now, up) = parse_spotify(&v);
        assert_eq!(now.unwrap().artist, "X, Y");
        assert_eq!(up[1].artist, "Pod");
        let f = to_feed(Source::Spotify, None, &up, &[]);
        assert_eq!(f.items[0].trailing, "1:01");
        assert_eq!(f.items[1].tap.as_deref(), Some("spotify:1"));
    }

    #[test]
    fn cider_and_ytm_find_current() {
        let c = json!([{"attributes": {"name": "Old"}, "_state": {"current": 0}},
                       {"attributes": {"name": "Now", "artistName": "A"}, "_state": {"current": 2}},
                       {"attributes": {"name": "Next", "durationInMillis": 90000}}]);
        let (now, up, _) = parse_cider(&c, None);
        assert_eq!(now.unwrap().title, "Now");
        assert_eq!((up[0].title.as_str(), up[0].index), ("Next", 2));

        let y = json!({"items": [
            {"playlistPanelVideoRenderer": {"title": {"runs": [{"text": "Prev"}]}}},
            {"playlistPanelVideoRenderer": {"title": {"runs": [{"text": "Cur"}]}, "selected": true}},
            {"playlistPanelVideoWrapperRenderer": {"primaryRenderer": {"playlistPanelVideoRenderer": {
                "title": {"runs": [{"text": "Nx"}]}, "shortBylineText": {"runs": [{"text": "Band"}]}, "lengthText": {"runs": [{"text": "3:05"}]}}}}}]});
        let (now, up, past) = parse_ytm(&y);
        assert_eq!(past[0].title, "Prev");
        assert_eq!(now.unwrap().title, "Cur");
        assert_eq!(
            (up[0].artist.as_str(), up[0].length_s, up[0].index),
            ("Band", 185, 2)
        );
    }

    #[test]
    fn mpd_playlist() {
        let pl: Vec<(String, String)> = [
            ("file", "a/b.mp3"),
            ("Title", "B"),
            ("Time", "100"),
            ("Pos", "0"),
            ("file", "c.flac"),
            ("Pos", "1"),
            ("file", "d.ogg"),
            ("Artist", "D"),
            ("Pos", "2"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let (now, up, _) = parse_mpd(&pl, Some(0));
        assert_eq!(now.unwrap().title, "B");
        assert_eq!(
            up.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(),
            ["c.flac", "d.ogg"]
        );
    }

    #[test]
    fn cider_queue_keeps_history_and_matches_now_playing() {
        // Real shape: no marker; played tracks stay at the front.
        let q = json!([
            {"id": "1", "attributes": {"name": "Billie Jean", "artistName": "Michael Jackson", "playParams": {"id": "1"},
              "artwork": {"url": "https://x/{w}x{h}bb.jpg"}}},
            {"id": "2", "attributes": {"name": "The Way You Make Me Feel", "artistName": "Michael Jackson", "playParams": {"id": "2"}}},
            {"id": "3", "attributes": {"name": "Beat It", "artistName": "Michael Jackson", "playParams": {"id": "3"}}}
        ]);
        let np = json!({"name": "The Way You Make Me Feel", "artistName": "Michael Jackson", "playParams": {"id": "2"}});
        let (now, up, past) = parse_cider(&q, Some(&np));
        assert_eq!(now.as_ref().unwrap().title, "The Way You Make Me Feel");
        assert_eq!(
            up.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(),
            ["Beat It"]
        );
        assert_eq!((past[0].title.as_str(), past[0].index), ("Billie Jean", 0));
        assert_eq!(past[0].art.as_deref(), Some("https://x/300x300bb.jpg"));
        // Name match when ids differ (library vs catalog).
        let np = json!({"name": "Beat It", "artistName": "Michael Jackson", "playParams": {"id": "i.999"}});
        assert_eq!(parse_cider(&q, Some(&np)).0.unwrap().index, 2);
        let f = to_feed(Source::Cider, now.as_ref(), &up, &past);
        assert_eq!(
            f.items
                .iter()
                .map(|i| i.accent.as_str())
                .collect::<Vec<_>>(),
            ["past", "green", ""]
        );
        assert_eq!(f.items[0].tap.as_deref(), Some("cider:0"));
    }
}
