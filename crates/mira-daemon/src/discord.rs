//! Discord voice control: a built-in RPC client over Discord's local IPC
//! socket (named pipe on Windows), plus Vesktop's socket and the user's
//! keybinds as fallbacks.
//!
//! * Set up in the admin panel with a Discord application's id + secret
//!   (the user adds themself as an App Tester: unapproved apps only work for
//!   testers). With Discord running, mirad connects on its own; the first
//!   time Discord shows its "Authorize" prompt. The code→token exchange is
//!   the only internet call; tokens live in `secrets.json`, never on phones.
//! * Tiles: `discord:mute` / `discord:deaf` binds, the `discord` voice feed
//!   (channel, members, who is speaking), and `Action::Discord`.
//! * Without RPC: Vesktop's `run-shortcut` socket (toggles only, no state),
//!   then the keybinds saved in the admin panel.

use crate::config::DiscordAct;
use crate::hub::Hub;
use anyhow::{Context, Result, anyhow, bail};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tracing::{debug, info};

pub const SCOPES: &[&str] = &["rpc", "rpc.voice.read", "rpc.voice.write", "identify"];

/// Mira's own Discord application (a "Public Client": no secret needed),
/// used when the admin panel names no app of its own. Empty: none yet.
/// Until Discord approves it for voice control, only its owner and the
/// testers listed on it can authorize it.
pub const MIRA_APP_ID: &str = "1579860165010788364";

/// The app to use: the user's own (admin panel), else Mira's.
fn app_id(cfg: &crate::config::DiscordCfg) -> &str {
    match cfg.client_id.trim() {
        "" => MIRA_APP_ID,
        id => id,
    }
}
const TOKEN_URL: &str = "https://discord.com/api/oauth2/token";
/// Frames bigger than this aren't Discord (guild payloads stay far below).
const MAX_FRAME: usize = 16 << 20;

// ---- frames ----------------------------------------------------------------------

pub const OP_HANDSHAKE: u32 = 0;
pub const OP_FRAME: u32 = 1;
pub const OP_CLOSE: u32 = 2;
pub const OP_PING: u32 = 3;
pub const OP_PONG: u32 = 4;

/// `[opcode u32 LE][length u32 LE][JSON]`.
pub fn encode(op: u32, payload: &Value) -> Vec<u8> {
    let body = payload.to_string().into_bytes();
    let mut v = Vec::with_capacity(8 + body.len());
    v.extend_from_slice(&op.to_le_bytes());
    v.extend_from_slice(&(body.len() as u32).to_le_bytes());
    v.extend_from_slice(&body);
    v
}

pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Result<(u32, Value)> {
    let mut head = [0u8; 8];
    r.read_exact(&mut head).await?;
    let op = u32::from_le_bytes(head[..4].try_into().unwrap());
    let len = u32::from_le_bytes(head[4..].try_into().unwrap()) as usize;
    if len > MAX_FRAME {
        bail!("Discord frame too big ({len} bytes)");
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await?;
    let v = if body.is_empty() { Value::Null } else { serde_json::from_slice(&body)? };
    Ok((op, v))
}

// ---- state -----------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Link {
    /// No application id saved.
    #[default]
    Off,
    NotRunning,
    /// Discord shows its Authorize prompt.
    Authorizing,
    /// The prompt was cancelled: no new prompt until Connect in the admin panel.
    Declined,
    Connected,
    Failed(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub mute: bool,
    pub deaf: bool,
    pub speaking: bool,
    /// How loud they are for you: 0 to 200 %.
    pub volume: u16,
    /// Silenced for you only.
    pub hushed: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub members: Vec<Member>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiscordState {
    pub link: Link,
    /// The signed-in Discord user.
    pub user: String,
    pub mute: bool,
    pub deaf: bool,
    pub channel: Option<Channel>,
    /// Vesktop's control socket is there (toggles without RPC).
    pub vesktop: bool,
    /// The channel whose speaking/voice-state events we're subscribed to.
    subscribed: Option<String>,
    /// Without RPC: what Mira's own mute / deafen presses last set
    /// (Discord can't tell; a change made in Discord itself isn't seen).
    pub guess_mute: Option<bool>,
    pub guess_deaf: Option<bool>,
}

/// A command Mira sends: (cmd, args, evt).
pub type Out = (&'static str, Value, Option<&'static str>);

const CHANNEL_EVENTS: [&str; 5] = [
    "SPEAKING_START",
    "SPEAKING_STOP",
    "VOICE_STATE_CREATE",
    "VOICE_STATE_UPDATE",
    "VOICE_STATE_DELETE",
];

fn member_of(v: &Value) -> Option<Member> {
    let u = &v["user"];
    let id = u["id"].as_str()?.to_string();
    let name = [&v["nick"], &u["global_name"], &u["username"]]
        .iter()
        .find_map(|x| x.as_str().filter(|s| !s.is_empty()))
        .unwrap_or("?")
        .to_string();
    let vs = &v["voice_state"];
    let flag = |a: &str, b: &str| vs[a].as_bool().unwrap_or(false) || vs[b].as_bool().unwrap_or(false);
    let volume = v["volume"].as_f64().unwrap_or(100.0).round().clamp(0.0, 200.0) as u16;
    Some(Member { id, name, mute: flag("mute", "self_mute"), deaf: flag("deaf", "self_deaf"), speaking: false, volume, hushed: v["mute"].as_bool().unwrap_or(false) })
}

impl DiscordState {
    pub fn connected(&self) -> bool {
        self.link == Link::Connected
    }

    /// What to ask right after AUTHENTICATE.
    pub fn after_auth() -> Vec<Out> {
        vec![
            ("GET_VOICE_SETTINGS", json!({}), None),
            ("GET_SELECTED_VOICE_CHANNEL", json!({}), None),
            ("SUBSCRIBE", json!({}), Some("VOICE_SETTINGS_UPDATE")),
            ("SUBSCRIBE", json!({}), Some("VOICE_CHANNEL_SELECT")),
        ]
    }

    /// Moves the per-channel subscriptions to `to`.
    fn resubscribe(&mut self, to: Option<String>) -> Vec<Out> {
        if self.subscribed == to {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Some(old) = self.subscribed.take() {
            out.extend(CHANNEL_EVENTS.map(|e| ("UNSUBSCRIBE", json!({ "channel_id": old }), Some(e))));
        }
        if let Some(new) = &to {
            out.extend(CHANNEL_EVENTS.map(|e| ("SUBSCRIBE", json!({ "channel_id": new }), Some(e))));
        }
        self.subscribed = to;
        out
    }

    /// Applies a reply or event from Discord; returns follow-up commands.
    pub fn on_message(&mut self, m: &Value) -> Vec<Out> {
        let (cmd, evt, data) = (m["cmd"].as_str().unwrap_or_default(), m["evt"].as_str(), &m["data"]);
        if evt == Some("ERROR") {
            return Vec::new();
        }
        match (cmd, evt) {
            ("GET_VOICE_SETTINGS" | "SET_VOICE_SETTINGS", _) | ("DISPATCH", Some("VOICE_SETTINGS_UPDATE")) => {
                if let Some(b) = data["mute"].as_bool() {
                    self.mute = b;
                }
                if let Some(b) = data["deaf"].as_bool() {
                    self.deaf = b;
                }
            }
            ("GET_SELECTED_VOICE_CHANNEL", _) => {
                let Some(id) = data["id"].as_str() else {
                    self.channel = None;
                    return self.resubscribe(None);
                };
                let mut members: Vec<Member> =
                    data["voice_states"].as_array().into_iter().flatten().filter_map(member_of).collect();
                // Keep who's speaking across a re-read of the same channel.
                if let Some(old) = self.channel.as_ref().filter(|c| c.id == id) {
                    for m in &mut members {
                        m.speaking = old.members.iter().any(|o| o.id == m.id && o.speaking);
                    }
                }
                self.channel = Some(Channel {
                    id: id.to_string(),
                    name: data["name"].as_str().unwrap_or_default().to_string(),
                    members,
                });
                return self.resubscribe(Some(id.to_string()));
            }
            ("DISPATCH", Some("VOICE_CHANNEL_SELECT")) => {
                if data["channel_id"].is_string() {
                    return vec![("GET_SELECTED_VOICE_CHANNEL", json!({}), None)];
                }
                self.channel = None;
                return self.resubscribe(None);
            }
            ("DISPATCH", Some(e @ ("SPEAKING_START" | "SPEAKING_STOP"))) => {
                let id = data["user_id"].as_str().unwrap_or_default();
                if let Some(m) = self.channel.as_mut().and_then(|c| c.members.iter_mut().find(|m| m.id == id)) {
                    m.speaking = e == "SPEAKING_START";
                }
            }
            ("DISPATCH", Some("VOICE_STATE_CREATE" | "VOICE_STATE_UPDATE")) => {
                if let (Some(c), Some(new)) = (self.channel.as_mut(), member_of(data)) {
                    match c.members.iter_mut().find(|m| m.id == new.id) {
                        Some(m) => *m = Member { speaking: m.speaking, ..new },
                        None => c.members.push(new),
                    }
                }
            }
            ("DISPATCH", Some("VOICE_STATE_DELETE")) => {
                let id = data["user"]["id"].as_str().unwrap_or_default();
                if let Some(c) = self.channel.as_mut() {
                    c.members.retain(|m| m.id != id);
                }
            }
            _ => {}
        }
        Vec::new()
    }

    /// The command for a tile action, given the current state. PTT over RPC
    /// is "push to unmute": unmute while held, then restore.
    pub fn command(&self, act: DiscordAct, ptt_restore: &mut Option<bool>) -> Option<Out> {
        let set = |k: &str, v: bool| ("SET_VOICE_SETTINGS", json!({ k: v }), None);
        Some(match act {
            DiscordAct::Mute => set("mute", !self.mute),
            DiscordAct::Deafen => set("deaf", !self.deaf),
            DiscordAct::Leave => ("SELECT_VOICE_CHANNEL", json!({ "channel_id": null }), None),
            DiscordAct::PttDown => {
                *ptt_restore = Some(self.mute);
                set("mute", false)
            }
            DiscordAct::PttUp => set("mute", ptt_restore.take()?),
        })
    }

    /// What a tap in the voice list asks of Discord. Only people in the
    /// channel now and saved channels: never an id a phone made up.
    pub fn tapped(&mut self, tap: &str, saved: &[crate::config::DiscordChannel]) -> Option<Out> {
        let mut p = tap.split(':');
        let (what, id, v) = (p.next()?, p.next()?, p.next());
        if what == "join" {
            let c = saved.iter().find(|c| c.id == id)?;
            // `force`: also out of another channel; the tap is the user's word.
            return Some(("SELECT_VOICE_CHANNEL", json!({ "channel_id": c.id, "force": true }), None));
        }
        let m = self.channel.as_mut()?.members.iter_mut().find(|m| m.id == id)?;
        match what {
            "volume" => m.volume = v?.parse::<u16>().ok()?.min(200),
            "hush" => m.hushed = v? == "1",
            _ => return None,
        }
        Some(("SET_USER_VOICE_SETTINGS", if what == "volume" { json!({ "user_id": id, "volume": m.volume }) } else { json!({ "user_id": id, "mute": m.hushed }) }, None))
    }

    /// Remembers what a mute / deafen press sent without RPC did.
    pub fn guess(&mut self, act: DiscordAct) {
        match act {
            DiscordAct::Mute => self.guess_mute = Some(!self.guess_mute.unwrap_or(false)),
            DiscordAct::Deafen => self.guess_deaf = Some(!self.guess_deaf.unwrap_or(false)),
            _ => {}
        }
    }

    /// The state while Discord isn't connected (set again on every retry).
    /// Keeps what mute and deafen are thought to be, so their icons stay as
    /// pressed; a connection that just ended leaves its last real ones.
    fn without_rpc(&self, link: Link, vesktop: bool) -> Self {
        let real = self.connected();
        Self {
            link,
            vesktop,
            guess_mute: if real { Some(self.mute) } else { self.guess_mute },
            guess_deaf: if real { Some(self.deaf) } else { self.guess_deaf },
            ..Default::default()
        }
    }

    /// The "Discord voice" widget's list.
    pub fn feed(&self, saved: &[crate::config::DiscordChannel]) -> mira_proto::Feed {
        let note = |title: &str, sub: &str| mira_proto::Feed {
            title: "Discord".into(),
            status: String::new(),
            items: vec![mira_proto::FeedItem { title: title.into(), sub: sub.into(), ..Default::default() }],
        };
        match &self.link {
            Link::Connected => {}
            Link::Off if self.vesktop => return note("Connect Discord in the admin panel", "Vesktop: buttons work, no live state"),
            Link::Off => return note("Connect Discord in the admin panel", "Mira → Integrations → Discord"),
            Link::NotRunning => return note("Discord isn't running", ""),
            Link::Authorizing => return note("Authorize Mira in Discord", "Discord shows the prompt on the PC"),
            Link::Declined => return note("Connect Discord in the admin panel", "Not authorized yet"),
            Link::Failed(e) => return note("Connect Discord in the admin panel", e),
        }
        let me = match (self.mute, self.deaf) {
            (_, true) => "deafened",
            (true, _) => "muted",
            _ => "",
        };
        let Some(c) = &self.channel else {
            let join = |c: &crate::config::DiscordChannel| mira_proto::FeedItem { title: c.name.clone(), sub: "tap to join".into(), accent: "blue".into(), tap: Some(format!("join:{}", c.id)), ..Default::default() };
            return mira_proto::Feed { title: "Discord".into(), status: me.into(), items: saved.iter().map(join).collect() };
        };
        let kept = saved.iter().any(|s| s.id == c.id);
        let keep = mira_proto::FeedItem { title: if kept { "Forget this channel" } else { "Save this channel" }.into(), sub: if kept { "" } else { "to join it from here later" }.into(), tap: Some(if kept { "forget" } else { "save" }.into()), ..Default::default() };
        mira_proto::Feed {
            title: if c.name.is_empty() { "Voice".into() } else { c.name.clone() },
            status: if me.is_empty() { format!("{} in voice", c.members.len()) } else { me.into() },
            items: c
                .members
                .iter()
                .map(|m| mira_proto::FeedItem {
                    title: m.name.clone(),
                    sub: match (m.speaking, m.deaf, m.mute) {
                        _ if m.hushed => "Silenced for you",
                        (true, ..) => "Speaking",
                        (_, true, _) => "Deafened",
                        (_, _, true) => "Muted",
                        _ => "",
                    }
                    .into(),
                    accent: if m.speaking { "green" } else if m.mute || m.deaf { "red" } else { "" }.into(),
                    trailing: if m.volume == 100 { String::new() } else { format!("{} %", m.volume) },
                    // The phone opens a volume slider for it.
                    tap: Some(format!("person:{}:{}:{}", m.id, m.volume, u8::from(m.hushed))),
                    ..Default::default()
                })
                .chain([keep])
                .collect(),
        }
    }

    pub fn bound(&self, key: &str) -> Option<bool> {
        if !self.connected() {
            return match key {
                "mute" => self.guess_mute,
                "deaf" => self.guess_deaf,
                _ => None,
            };
        }
        match key {
            "mute" => Some(self.mute),
            "deaf" => Some(self.deaf),
            "voice" => Some(self.channel.is_some()),
            _ => None,
        }
    }
}

// ---- tokens ----------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Token {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    /// Unix seconds.
    #[serde(default)]
    pub expires_at: u64,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Token {
    pub fn from_response(v: &Value) -> Result<Token> {
        Ok(Token {
            access_token: v["access_token"].as_str().context("no access token")?.to_string(),
            refresh_token: v["refresh_token"].as_str().unwrap_or_default().to_string(),
            expires_at: now() + v["expires_in"].as_u64().unwrap_or(604_800),
        })
    }

    fn fresh(&self) -> bool {
        self.expires_at > now() + 60
    }
}

/// The token endpoint said no for good (vs. offline or a timeout, which
/// keep the saved tokens for the next try).
#[derive(Debug)]
pub struct Rejected(pub String);
impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Rejected {}

pub enum Grant {
    /// The code AUTHORIZE gave, and the PKCE verifier sent with it.
    Code(String, String),
    Refresh(String),
}

/// Discord's token endpoint (a trait so tests can fake it).
pub trait OAuth: Send + Sync {
    fn token(&self, grant: Grant) -> BoxFuture<'_, Result<Token>>;
}

/// A PKCE verifier and its S256 challenge (base64url, no padding).
fn pkce() -> (String, String) {
    use base64::Engine;
    use sha2::Digest;
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let verifier = b64.encode(rand::random::<[u8; 32]>());
    let challenge = b64.encode(sha2::Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

pub trait Store: Send + Sync {
    fn load(&self) -> Option<Token>;
    fn save(&self, t: Option<&Token>);
}

struct HttpOAuth {
    http: crate::net::Net,
    client_id: String,
    secret: String,
    redirect: String,
}

impl OAuth for HttpOAuth {
    fn token(&self, grant: Grant) -> BoxFuture<'_, Result<Token>> {
        Box::pin(async move {
            let mut form = vec![("client_id", self.client_id.as_str())];
            // A public client (Mira's own app) has no secret to send.
            if !self.secret.is_empty() {
                form.push(("client_secret", self.secret.as_str()));
            }
            let (code, verifier, refresh);
            match &grant {
                Grant::Code(c, v) => {
                    (code, verifier) = (c.clone(), v.clone());
                    // PKCE: what a public client proves the code with.
                    form.extend([
                        ("grant_type", "authorization_code"),
                        ("code", code.as_str()),
                        ("redirect_uri", self.redirect.as_str()),
                        ("code_verifier", verifier.as_str()),
                    ]);
                }
                Grant::Refresh(r) => {
                    refresh = r.clone();
                    form.extend([("grant_type", "refresh_token"), ("refresh_token", refresh.as_str())]);
                }
            }
            let r = self.http.post(TOKEN_URL).form(&form).send().await.context("reaching discord.com")?;
            let status = r.status();
            let v: Value = r.json().await.unwrap_or_default();
            if !status.is_success() {
                let msg = format!(
                    "Discord refused the token request ({status}: {})",
                    v["error_description"].as_str().or(v["error"].as_str()).unwrap_or("check the client secret and redirect URI")
                );
                // 4xx (invalid_grant, a revoked app) is final; 5xx and 429 may pass.
                if status.is_client_error() && status != reqwest::StatusCode::TOO_MANY_REQUESTS {
                    return Err(Rejected(msg).into());
                }
                bail!(msg);
            }
            Token::from_response(&v)
        })
    }
}

/// Discord's secrets in `secrets.json` next to the config: the client
/// secret and tokens stay on this PC, out of config.json (which the admin
/// panel reads whole) and away from phones.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Secrets {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_secret: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<Token>,
    /// The user said no (or signed out): don't ask again until Connect,
    /// not even after a restart.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_prompt: bool,
}

#[derive(Serialize, Deserialize, Default)]
struct SecretsFile {
    #[serde(default)]
    discord: Secrets,
    /// Other sections, kept as they are.
    #[serde(flatten)]
    rest: serde_json::Map<String, Value>,
}

pub struct SecretsStore {
    path: PathBuf,
    lock: Mutex<()>,
}

impl SecretsStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path, lock: Mutex::new(()) }
    }

    fn read(&self) -> SecretsFile {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn get(&self) -> Secrets {
        let _g = self.lock.lock().unwrap();
        self.read().discord
    }

    pub fn update(&self, f: impl FnOnce(&mut Secrets)) {
        let _g = self.lock.lock().unwrap();
        let mut file = self.read();
        f(&mut file.discord);
        let Ok(text) = serde_json::to_string_pretty(&file) else { return };
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = self.path.with_extension("json.tmp");
        let res = (|| -> std::io::Result<()> {
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            std::io::Write::write_all(&mut o.open(&tmp)?, text.as_bytes())?;
            std::fs::rename(&tmp, &self.path)
        })();
        if let Err(e) = res {
            tracing::warn!(%e, "couldn't save {}", self.path.display());
        }
    }
}

impl Store for SecretsStore {
    fn load(&self) -> Option<Token> {
        self.get().token
    }
    fn save(&self, t: Option<&Token>) {
        self.update(|s| s.token = t.cloned());
    }
}

// ---- the RPC session -------------------------------------------------------------

/// The cancelled Authorize prompt.
#[derive(Debug)]
pub struct Declined;
impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("authorization cancelled in Discord")
    }
}
impl std::error::Error for Declined {}

pub type CmdReq = (Ask, oneshot::Sender<Result<()>>);

struct Conn<W> {
    w: W,
    frames: mpsc::Receiver<Result<(u32, Value)>>,
    seq: u64,
}

impl<W: AsyncWrite + Unpin> Conn<W> {
    async fn write(&mut self, op: u32, v: &Value) -> Result<()> {
        self.w.write_all(&encode(op, v)).await?;
        self.w.flush().await?;
        Ok(())
    }

    async fn send(&mut self, (cmd, args, evt): Out) -> Result<String> {
        self.seq += 1;
        let nonce = format!("mira-{}", self.seq);
        let mut m = json!({ "cmd": cmd, "args": args, "nonce": nonce });
        if let Some(e) = evt {
            m["evt"] = json!(e);
        }
        self.write(OP_FRAME, &m).await?;
        Ok(nonce)
    }

    /// The next message (op 1), answering pings on the way.
    async fn next(&mut self) -> Result<Value> {
        loop {
            let (op, v) = self.frames.recv().await.context("Discord closed the connection")??;
            match op {
                OP_FRAME => return Ok(v),
                OP_PING => self.write(OP_PONG, &v).await?,
                OP_CLOSE => bail!("Discord refused the connection: {}", v["message"].as_str().unwrap_or("no reason")),
                _ => {}
            }
        }
    }

    /// Sends a command and waits for its reply; the inner error is Discord's.
    async fn call(&mut self, out: Out) -> Result<std::result::Result<Value, (i64, String)>> {
        let nonce = self.send(out).await?;
        loop {
            let m = self.next().await?;
            if m["nonce"].as_str() == Some(nonce.as_str()) {
                if m["evt"] == "ERROR" {
                    let d = &m["data"];
                    return Ok(Err((d["code"].as_i64().unwrap_or(0), d["message"].as_str().unwrap_or("").to_string())));
                }
                return Ok(Ok(m["data"].clone()));
            }
        }
    }

    async fn authenticate(&mut self, token: &str) -> Result<std::result::Result<Value, (i64, String)>> {
        self.call(("AUTHENTICATE", json!({ "access_token": token }), None)).await
    }
}

/// Runs one connection: handshake, sign-in, then voice state and commands
/// until Discord goes away.
pub async fn session<S>(
    io: S,
    client_id: &str,
    oauth: &dyn OAuth,
    store: &dyn Store,
    may_prompt: bool,
    state: &watch::Sender<DiscordState>,
    cmds: &mut mpsc::Receiver<CmdReq>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (mut r, w) = tokio::io::split(io);
    let (ftx, frames) = mpsc::channel(64);
    let reader = tokio::spawn(async move {
        loop {
            let f = read_frame(&mut r).await;
            let end = f.is_err();
            if ftx.send(f).await.is_err() || end {
                return;
            }
        }
    });
    let _stop = AbortOnDrop(reader);
    let mut c = Conn { w, frames, seq: 0 };

    c.write(OP_HANDSHAKE, &json!({ "v": 1, "client_id": client_id })).await?;
    let ready = c.next().await?;
    if ready["evt"] != "READY" {
        bail!("Discord refused the handshake: {}", ready["data"]["message"].as_str().unwrap_or("check the application id"));
    }

    // Sign in: saved token, then a refresh, then (once) the Authorize prompt.
    let mut authed = None;
    if let Some(t) = store.load() {
        if t.fresh()
            && let Ok(d) = c.authenticate(&t.access_token).await?
        {
            authed = Some(d);
        }
        if authed.is_none() && !t.refresh_token.is_empty() {
            match oauth.token(Grant::Refresh(t.refresh_token.clone())).await {
                Ok(nt) => {
                    store.save(Some(&nt));
                    if let Ok(d) = c.authenticate(&nt.access_token).await? {
                        authed = Some(d);
                    }
                }
                Err(e) if e.is::<Rejected>() => debug!("Discord token refresh: {e:#}"),
                // Offline, discord.com down, a timeout: the tokens are still
                // good, so keep them and let the 5 s retry sign in silently.
                Err(e) => return Err(e.context("couldn't renew the Discord sign-in, retrying")),
            }
        }
        if authed.is_none() {
            store.save(None);
        }
    }
    let auth = match authed {
        Some(d) => d,
        None => {
            if !may_prompt {
                return Err(Declined.into());
            }
            state.send_modify(|s| s.link = Link::Authorizing);
            // PKCE (RFC 7636): Mira's own app is a public client with no
            // secret; the verifier proves the code was asked for by us.
            let (verifier, challenge) = pkce();
            let args = json!({ "client_id": client_id, "scopes": SCOPES, "code_challenge": challenge, "code_challenge_method": "S256" });
            let reply = c.call(("AUTHORIZE", args, None)).await?;
            let code = match reply {
                Ok(d) => d["code"].as_str().context("Discord sent no code")?.to_string(),
                Err((code, msg)) => {
                    debug!(code, msg, "Discord AUTHORIZE");
                    return Err(Declined.into());
                }
            };
            let t = oauth.token(Grant::Code(code, verifier)).await?;
            store.save(Some(&t));
            c.authenticate(&t.access_token)
                .await?
                .map_err(|(code, m)| anyhow!("Discord refused the new token ({code}: {m})"))?
        }
    };
    let user = &auth["user"];
    let name = user["global_name"].as_str().or(user["username"].as_str()).unwrap_or_default().to_string();
    info!(user = %name, "Discord connected");
    state.send_modify(|s| {
        s.link = Link::Connected;
        s.user = name;
    });

    let mut queue = DiscordState::after_auth();
    let mut waiting: Vec<(String, oneshot::Sender<Result<()>>)> = Vec::new();
    let mut ptt_restore = None;
    loop {
        for out in queue.drain(..) {
            c.send(out).await?;
        }
        tokio::select! {
            Some((act, reply)) = cmds.recv() => {
                let out = match act {
                    Ask::Act(act) => state.borrow().command(act, &mut ptt_restore),
                    Ask::Out(out) => Some(out),
                };
                let Some(out) = out else {
                    let _ = reply.send(Ok(()));
                    continue;
                };
                let nonce = c.send(out).await?;
                waiting.push((nonce, reply));
            }
            m = c.next() => {
                let m = m?;
                if let Some(i) = waiting.iter().position(|(n, _)| m["nonce"].as_str() == Some(n)) {
                    let (_, reply) = waiting.swap_remove(i);
                    let _ = reply.send(if m["evt"] == "ERROR" {
                        Err(anyhow!("Discord: {}", m["data"]["message"].as_str().unwrap_or("command failed")))
                    } else {
                        Ok(())
                    });
                }
                state.send_modify(|s| queue = s.on_message(&m));
            }
        }
    }
}

/// What a phone asks of a running session.
#[derive(Debug)]
pub enum Ask {
    Act(DiscordAct),
    Out(Out),
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

// ---- sockets ---------------------------------------------------------------------

trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

/// Folders Discord (and its Flatpak / Snap builds) put `discord-ipc-N` in.
#[cfg(unix)]
fn ipc_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    for k in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
        if let Some(d) = std::env::var_os(k) {
            v.push(d.into());
        }
    }
    v.push("/tmp".into());
    if let Some(r) = runtime {
        v.push(r.join("app/com.discordapp.Discord"));
        v.push(r.join("app/com.discordapp.DiscordCanary"));
        v.push(r.join("snap.discord"));
    }
    v
}

async fn connect_ipc() -> Option<Box<dyn Io>> {
    #[cfg(unix)]
    for dir in ipc_dirs() {
        for n in 0..10 {
            if let Ok(s) = tokio::net::UnixStream::connect(dir.join(format!("discord-ipc-{n}"))).await {
                return Some(Box::new(s));
            }
        }
    }
    #[cfg(windows)]
    for n in 0..10 {
        if let Ok(p) = tokio::net::windows::named_pipe::ClientOptions::new().open(format!(r"\\?\pipe\discord-ipc-{n}")) {
            return Some(Box::new(p));
        }
    }
    None
}

#[cfg(unix)]
fn vesktop_paths() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(r) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        v.push(r.join("vesktop.sock"));
        v.push(r.join("app/dev.vencord.Vesktop/vesktop.sock"));
    } else {
        use std::os::unix::fs::MetadataExt;
        let uid = std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0);
        let tmp = std::env::var_os("TMPDIR").map(PathBuf::from).unwrap_or_else(|| "/tmp".into());
        v.push(tmp.join(format!("vesktop-{uid}.sock")));
    }
    v
}

/// Is Vesktop's control socket there?
pub fn vesktop_present() -> bool {
    #[cfg(unix)]
    return vesktop_paths().iter().any(|p| p.exists());
    #[cfg(windows)]
    return std::env::var("USERNAME")
        .is_ok_and(|u| std::path::Path::new(&format!(r"\\.\pipe\vesktop-{u}")).exists());
    #[cfg(not(any(unix, windows)))]
    false
}

/// Vesktop's shortcut for a tile action.
pub fn vesktop_action(act: DiscordAct) -> &'static str {
    match act {
        DiscordAct::Mute => "toggleMute",
        DiscordAct::Deafen => "toggleDeafen",
        DiscordAct::Leave => "disconnectFromVoiceChannel",
        DiscordAct::PttDown => "pushToTalk:down",
        DiscordAct::PttUp => "pushToTalk:up",
    }
}

/// `run-shortcut <action>` on Vesktop's socket; it answers `ok` or `error: …`.
pub async fn vesktop(act: DiscordAct) -> Result<()> {
    let line = format!("run-shortcut {}\n", vesktop_action(act));
    let mut s: Box<dyn Io> = {
        #[cfg(unix)]
        {
            let mut found = None;
            for p in vesktop_paths() {
                if let Ok(s) = tokio::net::UnixStream::connect(&p).await {
                    found = Some(s);
                    break;
                }
            }
            Box::new(found.context("Vesktop isn't running")?)
        }
        #[cfg(windows)]
        {
            let u = std::env::var("USERNAME")?;
            Box::new(tokio::net::windows::named_pipe::ClientOptions::new().open(format!(r"\\.\pipe\vesktop-{u}"))?)
        }
        #[cfg(not(any(unix, windows)))]
        bail!("Vesktop isn't supported here")
    };
    s.write_all(line.as_bytes()).await?;
    let mut reply = Vec::new();
    let mut b = [0u8; 1];
    tokio::time::timeout(Duration::from_secs(2), async {
        while s.read(&mut b).await? == 1 && b[0] != b'\n' {
            reply.push(b[0]);
        }
        anyhow::Ok(())
    })
    .await
    .context("Vesktop didn't answer")??;
    let reply = String::from_utf8_lossy(&reply);
    match reply.trim() {
        "ok" => Ok(()),
        r => bail!("Vesktop: {}", r.strip_prefix("error:").unwrap_or(r).trim()),
    }
}

// ---- the service -----------------------------------------------------------------

pub struct Discord {
    pub state: watch::Sender<DiscordState>,
    tx: Mutex<Option<mpsc::Sender<CmdReq>>>,
    /// Connect pressed in the admin panel: try now, prompt allowed again.
    pub poke: Notify,
    may_prompt: AtomicBool,
    pub secrets: SecretsStore,
}

impl Discord {
    pub fn new(secrets_path: PathBuf) -> Self {
        let secrets = SecretsStore::new(secrets_path);
        Self {
            state: watch::Sender::new(DiscordState::default()),
            tx: Mutex::new(None),
            poke: Notify::new(),
            may_prompt: AtomicBool::new(!secrets.get().no_prompt),
            secrets,
        }
    }

    /// Admin "Connect": allow the Authorize prompt again and retry now.
    pub fn connect_now(&self) {
        self.secrets.update(|s| s.no_prompt = false);
        self.may_prompt.store(true, Ordering::Relaxed);
        self.poke.notify_one();
    }

    /// Forget the sign-in (Disconnect in the admin panel).
    pub fn sign_out(&self) {
        self.secrets.update(|s| {
            s.token = None;
            s.no_prompt = true;
        });
        self.may_prompt.store(false, Ordering::Relaxed);
        self.poke.notify_one();
    }

    /// Runs a tile action over RPC. Err when RPC isn't connected.
    pub async fn rpc(&self, act: DiscordAct) -> Result<()> {
        self.ask(Ask::Act(act)).await
    }

    async fn ask(&self, act: Ask) -> Result<()> {
        let tx = self.tx.lock().unwrap().clone().ok_or_else(|| anyhow!("Discord isn't connected"))?;
        let (rtx, rrx) = oneshot::channel();
        tx.send((act, rtx)).await.map_err(|_| anyhow!("Discord connection closed"))?;
        tokio::time::timeout(Duration::from_secs(5), rrx).await.context("Discord didn't answer")??
    }

    /// A tap in the voice list on a phone.
    async fn tap(&self, hub: &Hub, tap: &str) -> Result<()> {
        // The phone opens this one itself; an older app sends it here.
        if tap.starts_with("person:") {
            return Ok(());
        }
        let saved = hub.config.borrow().integrations.discord.clone().unwrap_or_default().channels;
        if tap == "save" || tap == "forget" {
            let now = self.state.borrow().channel.as_ref().map(|c| crate::config::DiscordChannel { id: c.id.clone(), name: if c.name.is_empty() { "Voice".into() } else { c.name.clone() } });
            let c = now.context("You're not in a voice channel")?;
            return hub.update_config(|cfg| {
                let l = &mut cfg.integrations.discord.get_or_insert_default().channels;
                l.retain(|o| o.id != c.id);
                if tap == "save" {
                    l.push(c);
                }
                true
            });
        }
        let mut out = None;
        self.state.send_modify(|s| out = s.tapped(tap, &saved));
        self.ask(Ask::Out(out.context("They aren't in the channel any more")?)).await
    }

    pub fn spawn(self: Arc<Self>, hub: Arc<Hub>) {
        self.spawn_feed(hub.clone());
        let (me, h) = (self.clone(), hub.clone());
        hub.on_feed_tap(
            "discord",
            Arc::new(move |tap: String| {
                let (me, h) = (me.clone(), h.clone());
                Box::pin(async move { me.tap(&h, &tap).await })
            }),
        );
        tokio::spawn(async move {
            let mut cfg_rx = hub.config.subscribe();
            // A failure after the prompt (e.g. a wrong secret) stays shown,
            // and doesn't prompt again until Connect.
            let mut failed: Option<String> = None;
            loop {
                if self.may_prompt.load(Ordering::Relaxed) {
                    failed = None;
                }
                let cfg = cfg_rx.borrow_and_update().integrations.discord.clone().unwrap_or_default();
                let vesktop = vesktop_present();
                let secret = self.secrets.get().client_secret;
                let id = app_id(&cfg).to_string();
                let redirect = if cfg.redirect_uri.trim().is_empty() { crate::config::discord_redirect() } else { cfg.redirect_uri.clone() };
                let link = if id.is_empty() {
                    Link::Off
                } else {
                    match connect_ipc().await {
                        None => Link::NotRunning,
                        Some(io) => {
                            let (tx, mut rx) = mpsc::channel(16);
                            *self.tx.lock().unwrap() = Some(tx);
                            let oauth = HttpOAuth {
                                http: hub.http.clone(),
                                client_id: id.clone(),
                                secret,
                                redirect,
                            };
                            let prompt = self.may_prompt.load(Ordering::Relaxed);
                            let res = tokio::select! {
                                r = session(io, &id, &oauth, &self.secrets, prompt, &self.state, &mut rx) => r,
                                // New settings: reconnect with them.
                                _ = async { while cfg_rx.changed().await.is_ok() {
                                    if cfg_rx.borrow().integrations.discord.clone().unwrap_or_default() != cfg { return; }
                                } } => Ok(()),
                                _ = self.poke.notified() => Ok(()),
                            };
                            *self.tx.lock().unwrap() = None;
                            match res {
                                Ok(()) => Link::NotRunning,
                                Err(e) if e.is::<Declined>() => {
                                    // Declined without having been asked isn't an answer.
                                    if prompt {
                                        self.secrets.update(|s| s.no_prompt = true);
                                    }
                                    self.may_prompt.store(false, Ordering::Relaxed);
                                    failed.clone().map_or(Link::Declined, Link::Failed)
                                }
                                Err(e) => {
                                    debug!("Discord: {e:#}");
                                    let m = format!("{e:#}");
                                    if m.contains("closed") || m.contains("early eof") {
                                        Link::NotRunning
                                    } else {
                                        self.may_prompt.store(false, Ordering::Relaxed);
                                        failed = Some(m.clone());
                                        Link::Failed(m)
                                    }
                                }
                            }
                        }
                    }
                };
                self.state.send_modify(|s| *s = s.without_rpc(link, vesktop));
                // Retry every 5 s (Discord may start any time), sooner on a poke
                // or new settings.
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                    _ = self.poke.notified() => {}
                    _ = cfg_rx.changed() => {}
                }
            }
        });
    }

    /// Keeps the voice feed in step with the state.
    pub fn spawn_feed(self: &Arc<Self>, hub: Arc<Hub>) {
        let me = self.clone();
        tokio::spawn(async move {
            let mut rx = me.state.subscribe();
            let mut cfg_rx = hub.config.subscribe();
            let mut in_voice: Option<bool> = None;
            loop {
                let saved = cfg_rx.borrow_and_update().integrations.discord.as_ref().map(|d| d.channels.clone()).unwrap_or_default();
                let (f, now) = {
                    let s = rx.borrow_and_update();
                    (s.feed(&saved), s.channel.is_some())
                };
                hub.set_feed("discord", f);
                // Rules: "Discord voice joined / left" (not for the state at start).
                if in_voice.is_some_and(|was| was != now) {
                    crate::rules::signal(if now { "discord:voice_joined" } else { "discord:voice_left" });
                }
                in_voice = Some(now);
                tokio::select! {
                    r = rx.changed() => if r.is_err() { return },
                    Ok(()) = cfg_rx.changed() => {}
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frames_round_trip() {
        let v = json!({"cmd":"DISPATCH","evt":"READY"});
        let bytes = encode(OP_FRAME, &v);
        assert_eq!(&bytes[..4], &[1, 0, 0, 0]);
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize, bytes.len() - 8);
        let mut r = &bytes[..];
        assert_eq!(read_frame(&mut r).await.unwrap(), (OP_FRAME, v));
        // Too big: refused before allocating.
        let mut big = 3u32.to_le_bytes().to_vec();
        big.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_frame(&mut &big[..]).await.is_err());
    }

    #[test]
    fn taps_reach_only_who_is_there() {
        let saved = [crate::config::DiscordChannel { id: "9".into(), name: "Lounge".into() }];
        let mut s = DiscordState { link: Link::Connected, ..Default::default() };
        assert_eq!(s.feed(&saved).items[0].tap.as_deref(), Some("join:9"));
        assert_eq!(s.tapped("join:9", &saved).unwrap().1, json!({"channel_id": "9", "force": true}));
        assert!(s.tapped("join:8", &saved).is_none());
        s.on_message(&json!({"cmd": "GET_SELECTED_VOICE_CHANNEL", "data": {"id": "9", "name": "Lounge", "voice_states": [{"nick": "Ana", "volume": 80, "mute": false, "user": {"id": "1", "username": "ana"}, "voice_state": {}}]}}));
        let f = s.feed(&saved);
        assert_eq!((f.items[0].trailing.as_str(), f.items[0].tap.as_deref(), f.items[1].tap.as_deref()), ("80 %", Some("person:1:80:0"), Some("forget")));
        assert_eq!(s.tapped("volume:1:900", &[]).unwrap().1, json!({"user_id": "1", "volume": 200}));
        assert_eq!(s.tapped("hush:1:1", &[]).unwrap().1, json!({"user_id": "1", "mute": true}));
        assert_eq!(s.feed(&[]).items[0].sub, "Silenced for you");
        assert!(s.tapped("volume:2:50", &[]).is_none() && s.tapped("person:1:80:0", &[]).is_none());
    }

    fn voice_state(id: &str, name: &str, mute: bool) -> Value {
        json!({"nick": name, "user": {"id": id, "username": "u"}, "voice_state": {"self_mute": mute, "deaf": false}})
    }

    #[test]
    fn voice_state_tracking() {
        let mut s = DiscordState { link: Link::Connected, ..Default::default() };
        s.on_message(&json!({"cmd":"GET_VOICE_SETTINGS","data":{"mute":true,"deaf":false}}));
        assert_eq!((s.bound("mute"), s.bound("deaf")), (Some(true), Some(false)));
        let out = s.on_message(&json!({"cmd":"GET_SELECTED_VOICE_CHANNEL","data":{"id":"c1","name":"General","voice_states":[voice_state("1","Ann",false), voice_state("2","Bob",true)]}}));
        assert_eq!(out.len(), 5);
        assert!(out.iter().all(|o| o.0 == "SUBSCRIBE" && o.1 == json!({"channel_id":"c1"})));
        s.on_message(&json!({"cmd":"DISPATCH","evt":"SPEAKING_START","data":{"user_id":"1"}}));
        let f = s.feed(&[]);
        assert_eq!((f.title.as_str(), f.items[0].sub.as_str(), f.items[0].accent.as_str()), ("General", "Speaking", "green"));
        assert_eq!(f.items[1].sub, "Muted");
        assert_eq!(f.status, "muted");
        s.on_message(&json!({"cmd":"DISPATCH","evt":"VOICE_STATE_CREATE","data":voice_state("3","Cy",false)}));
        s.on_message(&json!({"cmd":"DISPATCH","evt":"VOICE_STATE_DELETE","data":voice_state("2","Bob",true)}));
        let names: Vec<_> = s.channel.as_ref().unwrap().members.iter().map(|m| m.name.clone()).collect();
        assert_eq!(names, ["Ann", "Cy"]);
        // Update keeps the speaking flag.
        s.on_message(&json!({"cmd":"DISPATCH","evt":"VOICE_STATE_UPDATE","data":voice_state("1","Ann",true)}));
        assert!(s.channel.as_ref().unwrap().members[0].speaking);
        // Switching channels asks for the new one; leaving unsubscribes.
        let out = s.on_message(&json!({"cmd":"DISPATCH","evt":"VOICE_CHANNEL_SELECT","data":{"channel_id":"c2","guild_id":"g"}}));
        assert_eq!(out[0].0, "GET_SELECTED_VOICE_CHANNEL");
        let out = s.on_message(&json!({"cmd":"DISPATCH","evt":"VOICE_CHANNEL_SELECT","data":{"channel_id":null,"guild_id":null}}));
        assert!(s.channel.is_none());
        assert!(out.iter().all(|o| o.0 == "UNSUBSCRIBE" && o.1 == json!({"channel_id":"c1"})));
        assert_eq!(s.bound("voice"), Some(false));
        // Errors change nothing.
        s.on_message(&json!({"cmd":"SET_VOICE_SETTINGS","evt":"ERROR","data":{"code":4006,"message":"x"}}));
        assert!(s.mute);
    }

    #[test]
    fn commands_and_fallback_texts() {
        let s = DiscordState { link: Link::Connected, mute: true, ..Default::default() };
        let mut ptt = None;
        assert_eq!(s.command(DiscordAct::Mute, &mut ptt).unwrap().1, json!({"mute": false}));
        assert_eq!(s.command(DiscordAct::Deafen, &mut ptt).unwrap().1, json!({"deaf": true}));
        assert_eq!(s.command(DiscordAct::Leave, &mut ptt).unwrap(), ("SELECT_VOICE_CHANNEL", json!({"channel_id": null}), None));
        // Push to talk unmutes while held, then puts the mute back.
        assert_eq!(s.command(DiscordAct::PttDown, &mut ptt).unwrap().1, json!({"mute": false}));
        assert_eq!(s.command(DiscordAct::PttUp, &mut ptt).unwrap().1, json!({"mute": true}));
        assert!(s.command(DiscordAct::PttUp, &mut ptt).is_none());

        let off = DiscordState::default();
        assert_eq!(off.bound("mute"), None);
        assert_eq!(off.feed(&[]).items[0].title, "Connect Discord in the admin panel");
        assert_eq!(vesktop_action(DiscordAct::PttDown), "pushToTalk:down");
    }

    /// The 5 s retry used to clear these: a pressed Mute lit up, then went dark.
    #[test]
    fn mute_stays_as_pressed_while_not_connected() {
        let mut s = DiscordState { link: Link::Declined, ..Default::default() };
        s.guess(DiscordAct::Mute);
        for _ in 0..3 {
            s = s.without_rpc(Link::Declined, false);
        }
        assert_eq!((s.bound("mute"), s.bound("deaf")), (Some(true), None));
        s.guess(DiscordAct::Mute);
        assert_eq!(s.without_rpc(Link::Declined, false).bound("mute"), Some(false));
        // A connection that ends: its last real state, nothing else of it.
        let live = DiscordState { link: Link::Connected, user: "u".into(), deaf: true, guess_mute: Some(true), ..Default::default() };
        let s = live.without_rpc(Link::NotRunning, false);
        assert_eq!((s.bound("mute"), s.bound("deaf"), s.user.as_str()), (Some(false), Some(true), ""));
    }

    struct MemStore(Mutex<Option<Token>>);
    impl Store for MemStore {
        fn load(&self) -> Option<Token> {
            self.0.lock().unwrap().clone()
        }
        fn save(&self, t: Option<&Token>) {
            *self.0.lock().unwrap() = t.cloned();
        }
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Refresh {
        Works,
        Offline,
        Revoked,
    }

    /// Hands out "tok-<n>" and records each grant; refreshes go as `.1` says.
    struct FakeOAuth(Mutex<Vec<String>>, Refresh);
    impl OAuth for FakeOAuth {
        fn token(&self, grant: Grant) -> BoxFuture<'_, Result<Token>> {
            Box::pin(async move {
                let mut log = self.0.lock().unwrap();
                let refresh = matches!(grant, Grant::Refresh(_));
                log.push(match grant {
                    Grant::Code(c, _) => format!("code:{c}"),
                    Grant::Refresh(r) => format!("refresh:{r}"),
                });
                match self.1 {
                    Refresh::Offline if refresh => bail!("reaching discord.com: dns error"),
                    Refresh::Revoked if refresh => return Err(Rejected("invalid_grant".into()).into()),
                    _ => {}
                }
                Ok(Token { access_token: format!("tok-{}", log.len()), refresh_token: "r".into(), expires_at: now() + 3600 })
            })
        }
    }

    /// A fake Discord on the other end of a duplex pipe: accepts only
    /// `good` access tokens and answers AUTHORIZE with `code`.
    async fn fake_discord(mut io: tokio::io::DuplexStream, good: &'static str, authorize: bool) -> Vec<String> {
        let mut seen = Vec::new();
        let (op, hs) = read_frame(&mut io).await.unwrap();
        assert_eq!((op, hs["client_id"].as_str()), (OP_HANDSHAKE, Some("app")));
        io.write_all(&encode(OP_FRAME, &json!({"cmd":"DISPATCH","evt":"READY","data":{"v":1}}))).await.unwrap();
        // A ping mid-handshake must be answered.
        io.write_all(&encode(OP_PING, &json!({"n": 7}))).await.unwrap();
        loop {
            let Ok((op, m)) = read_frame(&mut io).await else { return seen };
            if op == OP_PONG {
                assert_eq!(m, json!({"n": 7}));
                seen.push("PONG".into());
                continue;
            }
            let (cmd, nonce) = (m["cmd"].as_str().unwrap().to_string(), m["nonce"].clone());
            seen.push(match m["evt"].as_str() { Some(e) => format!("{cmd} {e}"), None => cmd.clone() });
            let reply = match cmd.as_str() {
                "AUTHENTICATE" if m["args"]["access_token"] == good => json!({"user":{"username":"me"}}),
                "AUTHENTICATE" => json!({"code": 4009, "message": "Invalid token"}),
                "AUTHORIZE" if authorize => json!({"code":"abc"}),
                "AUTHORIZE" => json!({"code": 5000, "message": "OAuth2 Error: access_denied"}),
                "GET_VOICE_SETTINGS" => json!({"mute": false, "deaf": false}),
                "GET_SELECTED_VOICE_CHANNEL" => json!({"id":"c1","name":"General","voice_states":[voice_state("1","Ann",false)]}),
                "SET_VOICE_SETTINGS" => m["args"].clone(),
                _ => json!({}),
            };
            let err = reply.get("code").is_some_and(|c| c.is_number());
            let mut out = json!({"cmd": cmd, "nonce": nonce, "data": reply});
            if err {
                out["evt"] = json!("ERROR");
            }
            io.write_all(&encode(OP_FRAME, &out)).await.unwrap();
            if cmd == "SET_VOICE_SETTINGS" {
                io.write_all(&encode(OP_FRAME, &json!({"cmd":"DISPATCH","evt":"VOICE_SETTINGS_UPDATE","data": m["args"]}))).await.unwrap();
                io.write_all(&encode(OP_FRAME, &json!({"cmd":"DISPATCH","evt":"SPEAKING_START","data":{"user_id":"1"}}))).await.unwrap();
            }
        }
    }

    async fn run(store: Option<Token>, good: &'static str, authorize: bool, prompt: bool) -> (Result<DiscordState>, Vec<String>, Option<Token>) {
        run_with(store, good, authorize, prompt, Refresh::Works).await
    }

    async fn run_with(
        store: Option<Token>,
        good: &'static str,
        authorize: bool,
        prompt: bool,
        refresh: Refresh,
    ) -> (Result<DiscordState>, Vec<String>, Option<Token>) {
        let (a, b) = tokio::io::duplex(1 << 16);
        let server = tokio::spawn(fake_discord(b, good, authorize));
        let store = MemStore(Mutex::new(store));
        let oauth = FakeOAuth(Mutex::new(Vec::new()), refresh);
        let state = watch::Sender::new(DiscordState::default());
        let (tx, mut rx) = mpsc::channel(4);
        let mut st = state.subscribe();
        let res = tokio::time::timeout(Duration::from_secs(5), async {
            let sess = session(a, "app", &oauth, &store, prompt, &state, &mut rx);
            tokio::pin!(sess);
            // Wait for the channel, then mute from the "phone".
            loop {
                tokio::select! {
                    r = &mut sess => return r.map(|_| state.borrow().clone()),
                    _ = st.changed() => {
                        if st.borrow().channel.is_some() { break; }
                    }
                }
            }
            let (rtx, rrx) = oneshot::channel();
            tx.send((Ask::Act(DiscordAct::Mute), rtx)).await.unwrap();
            tokio::select! {
                r = &mut sess => return r.map(|_| state.borrow().clone()),
                r = rrx => r.unwrap()?,
            }
            loop {
                tokio::select! {
                    r = &mut sess => return r.map(|_| state.borrow().clone()),
                    _ = st.changed() => {
                        let s = st.borrow().clone();
                        if s.mute && s.channel.as_ref().is_some_and(|c| c.members[0].speaking) { return Ok(s); }
                    }
                }
            }
        })
        .await
        .expect("session hung");
        server.abort();
        let log = oauth.0.lock().unwrap().clone();
        (res, log, store.load())
    }

    #[test]
    fn pkce_challenge_is_s256_of_the_verifier() {
        use base64::Engine;
        use sha2::Digest;
        let (v, c) = pkce();
        assert_eq!(v.len(), 43);
        assert_eq!(c, base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(v.as_bytes())));
        assert_ne!(pkce().0, v);
    }

    #[tokio::test]
    async fn first_run_authorizes_and_exchanges_the_code() {
        let (res, log, tok) = run(None, "tok-1", true, true).await;
        let s = res.unwrap();
        assert_eq!((s.link, s.user.as_str(), s.mute), (Link::Connected, "me", true));
        assert_eq!(log, ["code:abc"]);
        assert_eq!(tok.unwrap().access_token, "tok-1");
    }

    #[tokio::test]
    async fn saved_token_signs_in_silently() {
        let t = Token { access_token: "saved".into(), refresh_token: "r0".into(), expires_at: now() + 3600 };
        let (res, log, _) = run(Some(t), "saved", false, false).await;
        assert!(res.unwrap().connected());
        assert!(log.is_empty(), "no internet call needed");
    }

    #[tokio::test]
    async fn expired_token_is_refreshed_without_a_prompt() {
        let t = Token { access_token: "old".into(), refresh_token: "r0".into(), expires_at: 0 };
        let (res, log, tok) = run(Some(t), "tok-1", false, false).await;
        assert!(res.unwrap().connected());
        assert_eq!(log, ["refresh:r0"]);
        assert_eq!(tok.unwrap().access_token, "tok-1");
    }

    #[tokio::test]
    async fn offline_refresh_keeps_the_tokens_and_never_prompts() {
        let t = Token { access_token: "old".into(), refresh_token: "r0".into(), expires_at: 0 };
        // Prompting allowed (daemon start): still no Authorize, just a retryable error.
        let (res, log, tok) = run_with(Some(t.clone()), "tok-1", true, true, Refresh::Offline).await;
        let e = res.unwrap_err();
        assert!(!e.is::<Declined>(), "{e:#}");
        assert_eq!(log, ["refresh:r0"]);
        assert_eq!(tok, Some(t.clone()));
        // Back online: the kept refresh token signs in silently.
        let (res, ..) = run(Some(t), "tok-1", false, false).await;
        assert!(res.unwrap().connected());
    }

    #[tokio::test]
    async fn revoked_refresh_forgets_the_tokens() {
        let t = Token { access_token: "old".into(), refresh_token: "r0".into(), expires_at: 0 };
        let (res, log, tok) = run_with(Some(t), "tok-1", false, false, Refresh::Revoked).await;
        assert!(res.unwrap_err().is::<Declined>());
        assert_eq!(log, ["refresh:r0"]);
        assert!(tok.is_none());
    }

    #[tokio::test]
    async fn declined_prompt_stops_and_forgets_bad_tokens() {
        let t = Token { access_token: "bad".into(), refresh_token: String::new(), expires_at: now() + 3600 };
        let (res, log, tok) = run(Some(t), "nope", false, true).await;
        assert!(res.unwrap_err().is::<Declined>());
        assert!(log.is_empty() && tok.is_none());
        // Not allowed to prompt: no AUTHORIZE at all.
        let (res, ..) = run(None, "nope", true, false).await;
        assert!(res.unwrap_err().is::<Declined>());
    }

    #[test]
    fn secrets_file_keeps_other_sections() {
        let dir = std::env::temp_dir().join(format!("mira-secrets-{}", std::process::id()));
        let p = dir.join("secrets.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&p, r#"{"other":{"k":1}}"#).unwrap();
        let s = SecretsStore::new(p.clone());
        s.update(|d| d.client_secret = "shh".into());
        s.save(Some(&Token { access_token: "a".into(), ..Default::default() }));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["other"]["k"], 1);
        assert_eq!(v["discord"]["client_secret"], "shh");
        assert_eq!(s.get().token.unwrap().access_token, "a");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
