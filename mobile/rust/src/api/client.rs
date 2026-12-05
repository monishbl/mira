//! Phone-side link client, exposed to Dart through flutter_rust_bridge.
//!
//! One background task owns the session: it dials USB (adb reverse →
//! 127.0.0.1) and every known Wi-Fi URL, keeps both paths attached, and
//! starts a fresh session if the old one expires. Dart only sees a stream
//! of [`LinkEvent`]s and a few input functions.
//!
//! Pairing: a PC this phone doesn't know (or that doesn't know it) gets a
//! Noise XX handshake; both ends derive a 6-digit code and the PC answers
//! `PairPending`. The app shows the code ([`LinkEvent::Pairing`]) and the
//! PC's user types it there. Only then ([`LinkEvent::PairResult`]) does the
//! phone remember the PC's key, so a changed or impersonated PC is never
//! trusted silently. Known PCs use Noise IK. Plain (unencrypted) links are
//! gone.
//!
//! The phone never goes online: every URL is checked with
//! [`mira_link::local`] before it is dialled, so only this device (USB) and
//! LAN IP addresses are ever reached, never a relay, a public address or a
//! name that would need DNS.

use crate::frb_generated::StreamSink;
use mira_link::{
    Event, LinkConfig, PathKind, SessionHandle, connect, keep_path, secure, ws_client,
};
use mira_proto::{ClientMsg, InputMsg, MediaCmd, ServerMsg, decode, encode};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Clone)]
pub enum LinkEvent {
    /// Connection state. `active` is "usb", "lan" or None (offline). The
    /// phone never dials a "remote" path.
    Status {
        active: Option<String>,
        usb: bool,
        lan: bool,
        host: Option<String>,
    },
    /// A daemon message (`ServerMsg`) as JSON. Art comes separately.
    Message { json: String },
    /// Cover art for a `NowPlaying.art_key`.
    Art { key: String, bytes: Vec<u8> },
    /// The old session expired and a new one started: drop cached state.
    Reset,
    /// A media datagram from the PC (e.g. PC audio on stream 3).
    Media { stream: u8, bytes: Vec<u8> },
    /// The PC's public key (store it; needed for encrypted Wi-Fi). Only
    /// ever a key this phone was already paired with or just paired with.
    PcKey { key: Vec<u8> },
    /// A PC that doesn't know this phone yet: show `code` ("123 456") big,
    /// with the PC's name; its user types it on the PC. `path`: "usb" or
    /// "wifi", `fingerprint`: the PC key's, `expires_in`: seconds.
    Pairing {
        code: String,
        host: String,
        os: String,
        fingerprint: String,
        path: String,
        expires_in: u32,
    },
    /// The pairing ended: paired (`ok`), or not (`reason`). After a failure
    /// the phone doesn't pair again until [`retry_pairing`] or [`start`].
    PairResult { ok: bool, reason: String },
    /// File sharing: the transfer list changed (`mira_xfer::Snapshot` as
    /// JSON; progress at most 4 times a second).
    Files { json: String },
    /// The PC offers a file: make a place for it and [`files_accept`], or
    /// [`files_decline`]. `name` is already safe to use.
    FileOffer { id: i64, name: String, size: i64, mime: String },
    /// A file from the PC arrived whole and verified at `path` (what
    /// [`files_accept`] was given): publish it.
    FileReceived { id: i64, name: String, mime: String, size: i64, path: String },
    /// An accepted file from the PC won't complete: delete what's at `path`.
    FileDiscard { id: i64, path: String },
    /// A text or link from the PC.
    FileText { id: i64, text: String },
}

pub struct ClientConfig {
    /// Usually `ws://127.0.0.1:7701/link` (works through `adb reverse`).
    pub usb_url: String,
    /// Wi-Fi URLs learned from a previous Welcome, or typed in settings.
    pub lan_urls: Vec<String>,
    pub device_name: String,
    pub platform: String,
    pub app_version: String,
    pub screen_w: u32,
    pub screen_h: u32,
    /// "phone" or "tablet".
    pub form: String,
    /// This device's key pair (from [`generate_identity`], stored by the app).
    pub device_private: Vec<u8>,
    pub device_public: Vec<u8>,
    /// The PC's public key, once known (learned by pairing).
    pub pc_key: Option<Vec<u8>>,
    /// Pair with the PC at this address (a PC found on the network, or one
    /// the user typed): Noise XX + code over Wi-Fi, USB left alone.
    pub pair_url: Option<String>,
}

/// A new device key pair: (private, public). The app stores both.
#[flutter_rust_bridge::frb(sync)]
pub fn generate_identity() -> (Vec<u8>, Vec<u8>) {
    let id = mira_link::secure::Identity::generate();
    (id.private.to_vec(), id.public.to_vec())
}

/// A PC key's fingerprint (16 hex digits), as the PC's mDNS advert and
/// admin panel show it.
#[flutter_rust_bridge::frb(sync)]
pub fn key_fingerprint(key: Vec<u8>) -> String {
    <secure::Key>::try_from(key.as_slice()).map(|k| secure::fingerprint(&k)).unwrap_or_default()
}

/// The user gave up on a pairing (the PC drops the request).
#[flutter_rust_bridge::frb(sync)]
pub fn cancel_pairing() {
    if let Some(r) = running().lock().unwrap().as_ref() {
        r.pairing_blocked.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    send(ClientMsg::PairCancel);
}

/// "Try again" after a failed or cancelled pairing.
#[flutter_rust_bridge::frb(sync)]
pub fn retry_pairing() {
    if let Some(r) = running().lock().unwrap().as_ref() {
        r.pairing_blocked.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Legacy: pairs over Wi-Fi with a code shown in an older PC's admin panel
/// (before 1.13). Returns the PC's public key to store.
pub async fn pair(
    url: String,
    code: String,
    device_private: Vec<u8>,
    device_public: Vec<u8>,
) -> Result<Vec<u8>, String> {
    let identity = identity_of(&device_private, &device_public).ok_or("bad device key")?;
    let url = link_url(url);
    // Typed by the user for this PC, so a tailnet address is theirs (if
    // they turned remote over Tailscale on).
    check_dial(&url, tailscale_on())?;
    allow_tailnet(&url);
    rt().spawn(async move {
        let io = tokio::time::timeout(DIAL_TIMEOUT, ws_client::dial(&url, 64))
            .await
            .map_err(|_| "PC not reachable".to_string())?
            .map_err(|e| format!("PC not reachable: {e}"))?;
        let got = secure::client(io, secure::ClientMode::Pair { identity, code }, 64)
            .await
            .map_err(|e| e.to_string())?;
        got.server
            .map(|k| k.to_vec())
            .ok_or_else(|| "no key from PC".to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn identity_of(private: &[u8], public: &[u8]) -> Option<secure::Identity> {
    Some(secure::Identity::from_parts(
        private.try_into().ok()?,
        public.try_into().ok()?,
    ))
}

struct Running {
    tx: mpsc::UnboundedSender<ClientMsg>,
    /// Current session, for datagrams (they skip the ordered queue).
    session: Option<SessionHandle>,
    lan: Arc<Mutex<Vec<String>>>,
    /// No new pairing until the user asks (after a failure or cancel).
    pairing_blocked: Arc<std::sync::atomic::AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

/// A bare IP becomes the PC's link URL.
fn link_url(url: String) -> String {
    if url.contains("://") || url.starts_with("unix:") {
        url
    } else if url.contains(':') && !url.starts_with('[') {
        format!("ws://[{url}]:7701/link") // a bare IPv6 address
    } else {
        format!("ws://{url}:7701/link")
    }
}

/// Refuses any URL that isn't this device or the LAN, before a socket (or a
/// DNS lookup) happens.
fn check_dial(url: &str, tailnet_allowed: bool) -> Result<(), String> {
    if mira_link::local::may_dial(url, tailnet_allowed) {
        Ok(())
    } else {
        Err(format!("{url}: {}", mira_link::local::NOT_LOCAL))
    }
}

/// "Remote over Tailscale" (Settings; off by default). Off: no tailnet
/// address is ever dialled, whatever is saved.
static TAILSCALE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn tailscale_on() -> bool {
    TAILSCALE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Turns remote over Tailscale on or off. Call before [`start`] (the app
/// restarts the link when it changes, so saved addresses are re-checked).
#[flutter_rust_bridge::frb(sync)]
pub fn set_tailscale(enabled: bool) {
    TAILSCALE.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

/// The tailnet addresses (100.64/10, fd7a:115c:a1e0::/48) the user added
/// themselves (settings, pairing, or saved from those) or their PC
/// advertised over USB: the only tailnet addresses ever dialled, and only
/// with [`set_tailscale`] on. One learned any other way (a Welcome over
/// Wi-Fi) isn't trusted, since on mobile data 100.64/10 is the carrier's.
fn tailnet_allowed() -> &'static Mutex<HashSet<String>> {
    static T: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

fn allow_tailnet(url: &str) {
    if mira_link::local::peer_of(url) == Some(mira_link::local::Peer::Tailnet) {
        tailnet_allowed().lock().unwrap().insert(url.to_string());
    }
}

fn tailnet_ok(url: &str) -> bool {
    tailscale_on() && tailnet_allowed().lock().unwrap().contains(url)
}

fn rt() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("mira-link")
            .build()
            .expect("tokio runtime")
    })
}

fn running() -> &'static Mutex<Option<Running>> {
    static R: OnceLock<Mutex<Option<Running>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(None))
}

#[flutter_rust_bridge::frb(init)]
pub fn init_app() {
    flutter_rust_bridge::setup_default_user_utils();
}

/// Starts (or restarts) the link. Events arrive on the returned stream.
pub fn start(cfg: ClientConfig, sink: StreamSink<LinkEvent>) {
    stop();
    *files_sink().lock().unwrap() = Some(sink.clone());
    files(); // queued files are listed even before the PC is there
    let (tx, rx) = mpsc::unbounded_channel();
    // Saved addresses were added by the user or learned from a PC's
    // Welcome (private addresses only), so a saved tailnet one is the
    // user's. Anything else that isn't local is dropped here.
    for u in &cfg.lan_urls {
        allow_tailnet(u);
    }
    let saved: Vec<String> = cfg.lan_urls.iter().filter(|u| check_dial(u, tailnet_ok(u)).is_ok()).cloned().collect();
    let lan = Arc::new(Mutex::new(saved));
    let blocked = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let task = rt().spawn(run(cfg, sink, rx, lan.clone(), blocked.clone()));
    *running().lock().unwrap() = Some(Running {
        tx,
        session: None,
        lan,
        pairing_blocked: blocked,
        task,
    });
}

pub fn stop() {
    if let Some(r) = running().lock().unwrap().take() {
        r.task.abort();
    }
}

fn send(msg: ClientMsg) {
    if let Some(r) = running().lock().unwrap().as_ref() {
        let _ = r.tx.send(msg);
    }
}

/// Adds a Wi-Fi URL (or bare IP) to try, e.g. from settings.
#[flutter_rust_bridge::frb(sync)]
pub fn add_lan_url(url: String) {
    let url = link_url(url);
    if check_dial(&url, tailscale_on()).is_err() {
        return; // never dialled: not this device or the LAN (or Tailscale, when on)
    }
    allow_tailnet(&url);
    if let Some(r) = running().lock().unwrap().as_ref() {
        let mut l = r.lan.lock().unwrap();
        if !l.contains(&url) {
            l.insert(0, url);
        }
    }
}

#[flutter_rust_bridge::frb(sync)]
pub fn press(tile: String) {
    send(ClientMsg::Press { tile });
}
#[flutter_rust_bridge::frb(sync)]
pub fn release(tile: String) {
    send(ClientMsg::Release { tile });
}
#[flutter_rust_bridge::frb(sync)]
pub fn slider(tile: String, value: f32) {
    send(ClientMsg::Slider { tile, value });
}
#[flutter_rust_bridge::frb(sync)]
pub fn set_volume(target: String, volume: f32) {
    send(ClientMsg::SetVolume { target, volume });
}
#[flutter_rust_bridge::frb(sync)]
pub fn set_mute(target: String, mute: bool) {
    send(ClientMsg::SetMute { target, mute });
}
/// `PlayPause`, `Play`, `Pause`, `Next`, `Previous`, `Seek:MILLIS`,
/// `Shuffle:true|false`, `Repeat:0|1|2` or `Like:true|false`.
#[flutter_rust_bridge::frb(sync)]
pub fn media(cmd: String) {
    let cmd = match cmd.as_str() {
        "PlayPause" => MediaCmd::PlayPause,
        "Play" => MediaCmd::Play,
        "Pause" => MediaCmd::Pause,
        "Next" => MediaCmd::Next,
        "Previous" => MediaCmd::Previous,
        s => {
            if let Some(ms) = s.strip_prefix("Seek:").and_then(|v| v.parse().ok()) {
                MediaCmd::Seek(ms)
            } else if let Some(v) = s.strip_prefix("Shuffle:") {
                MediaCmd::Shuffle(v == "true")
            } else if let Some(v) = s.strip_prefix("Repeat:").and_then(|v| v.parse().ok()) {
                MediaCmd::Repeat(v)
            } else if let Some(v) = s.strip_prefix("Like:") {
                MediaCmd::Like(v == "true")
            } else {
                return;
            }
        }
    };
    send(ClientMsg::Media(cmd));
}

/// A layout edit as JSON (`mira_proto::LayoutEdit`), e.g.
/// `{"Remove":{"tile":"mic"}}`. Returns false if it doesn't parse.
#[flutter_rust_bridge::frb(sync)]
pub fn edit(json: String) -> bool {
    match serde_json::from_str::<mira_proto::LayoutEdit>(&json) {
        Ok(e) => {
            send(ClientMsg::Edit(e));
            true
        }
        Err(_) => false,
    }
}

/// Any `ClientMsg` as JSON (media control etc.). False if it doesn't parse.
#[flutter_rust_bridge::frb(sync)]
pub fn send_message(json: String) -> bool {
    match serde_json::from_str::<ClientMsg>(&json) {
        Ok(m) => {
            send(m);
            true
        }
        Err(_) => false,
    }
}

/// Media datagram to the PC (mic PCM, camera H.264). Best effort.
#[flutter_rust_bridge::frb(sync)]
pub fn send_media(stream: u8, data: Vec<u8>) {
    if let Some(s) = running()
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|r| r.session.clone())
    {
        s.send_datagram(stream, data);
    }
}

// ---- file sharing -----------------------------------------------------------

/// Where file events go (the app's current event stream).
fn files_sink() -> &'static Mutex<Option<StreamSink<LinkEvent>>> {
    static S: OnceLock<Mutex<Option<StreamSink<LinkEvent>>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn file_event(ev: LinkEvent) {
    if let Some(s) = files_sink().lock().unwrap().as_ref() {
        let _ = s.add(ev);
    }
}

/// The phone's side: every decision and every file goes through the app
/// (Android's MediaStore lives there).
struct PhoneHost;

impl mira_xfer::Host for PhoneHost {
    fn offer(&self, o: &mira_xfer::Offered) -> mira_xfer::Decision {
        file_event(LinkEvent::FileOffer { id: o.id as i64, name: o.name.clone(), size: o.size as i64, mime: o.mime.clone() });
        mira_xfer::Decision::Ask
    }
    fn received(&self, t: &mira_xfer::Transfer) -> Result<String, String> {
        file_event(LinkEvent::FileReceived {
            id: t.id as i64,
            name: t.name.clone(),
            mime: t.mime.clone(),
            size: t.size as i64,
            path: t.path.clone(),
        });
        Ok(t.path.clone())
    }
    fn discard(&self, t: &mira_xfer::Transfer) {
        file_event(LinkEvent::FileDiscard { id: t.id as i64, path: t.path.clone() });
    }
    fn text(&self, id: u64, text: &str) {
        file_event(LinkEvent::FileText { id: id as i64, text: text.to_string() });
    }
    fn changed(&self, s: &mira_xfer::Snapshot) {
        if let Ok(json) = serde_json::to_string(s) {
            file_event(LinkEvent::Files { json });
        }
    }
}

/// Largest file the phone takes (its free space is checked when it
/// accepts one).
const PHONE_MAX_FILE: u64 = 64 << 30;

/// One engine for the app's lifetime: files queue while the PC is away.
fn files() -> &'static mira_xfer::Engine {
    static E: OnceLock<mira_xfer::Engine> = OnceLock::new();
    E.get_or_init(|| {
        let _rt = rt().enter();
        mira_xfer::Engine::new(Arc::new(PhoneHost), PHONE_MAX_FILE, "the PC")
    })
}

#[cfg(unix)]
fn file_of(fd: i32) -> Option<std::fs::File> {
    use std::os::fd::FromRawFd;
    // SAFETY: the app hands over a descriptor it detached for us (Android's
    // ParcelFileDescriptor.detachFd); from here the File owns and closes it.
    (fd >= 0).then(|| unsafe { std::fs::File::from_raw_fd(fd) })
}

#[cfg(not(unix))]
fn file_of(_fd: i32) -> Option<std::fs::File> {
    None
}

/// Queues a file for the PC (sent now, or once it's connected). `fd`: an
/// open, readable descriptor this library now owns; `cleanup`: a copy in
/// the app's cache to delete when it's done. Returns the transfer id (-1:
/// bad descriptor).
#[flutter_rust_bridge::frb(sync)]
pub fn files_send(fd: i32, name: String, size: i64, mime: String, path: String, cleanup: Option<String>) -> i64 {
    let Some(f) = file_of(fd) else { return -1 };
    files().send_file(f, &name, size.max(0) as u64, &mime, &path, cleanup.map(std::path::PathBuf::from)) as i64
}

/// Sends a text or link (copied to the PC's clipboard).
#[flutter_rust_bridge::frb(sync)]
pub fn files_send_text(text: String) -> i64 {
    files().send_text(&text) as i64
}

/// Accepts a file the PC offered: written to `fd` (owned by this library
/// from now on); `path` says where, for [`LinkEvent::FileReceived`].
#[flutter_rust_bridge::frb(sync)]
pub fn files_accept(id: i64, fd: i32, path: String) {
    match file_of(fd) {
        Some(f) => files().accept(id as u64, f, &path),
        None => files().decline(id as u64, "The phone couldn't save it"),
    }
}

#[flutter_rust_bridge::frb(sync)]
pub fn files_decline(id: i64, reason: String) {
    files().decline(id as u64, &reason);
}

/// Stops a transfer either way.
#[flutter_rust_bridge::frb(sync)]
pub fn files_cancel(id: i64) {
    files().cancel(id as u64);
}

/// Forgets finished transfers.
#[flutter_rust_bridge::frb(sync)]
pub fn files_clear() {
    files().clear();
}

/// The transfer list now (`mira_xfer::Snapshot` as JSON).
#[flutter_rust_bridge::frb(sync)]
pub fn files_snapshot() -> String {
    serde_json::to_string(&files().snapshot()).unwrap_or_default()
}

// ---- touchpad & keyboard ----------------------------------------------------

#[flutter_rust_bridge::frb(sync)]
pub fn pointer_move(dx: i32, dy: i32) {
    send(ClientMsg::Input(InputMsg::Move { dx, dy }));
}
/// 0 = left, 1 = right, 2 = middle.
#[flutter_rust_bridge::frb(sync)]
pub fn pointer_button(button: u8, down: bool) {
    send(ClientMsg::Input(InputMsg::Button { button, down }));
}
#[flutter_rust_bridge::frb(sync)]
pub fn pointer_scroll(dx: i32, dy: i32) {
    send(ClientMsg::Input(InputMsg::Scroll { dx, dy }));
}
#[flutter_rust_bridge::frb(sync)]
pub fn key(key: String, down: bool) {
    send(ClientMsg::Input(InputMsg::Key { key, down }));
}
#[flutter_rust_bridge::frb(sync)]
pub fn key_combo(combo: String) {
    send(ClientMsg::Input(InputMsg::Combo(combo)));
}
#[flutter_rust_bridge::frb(sync)]
pub fn type_text(text: String) {
    send(ClientMsg::Input(InputMsg::Text(text)));
}

// ---- background task -------------------------------------------------------

const DIAL_TIMEOUT: Duration = Duration::from_millis(1500);

/// Shared secure-dial context for every path of the client.
#[derive(Clone)]
struct Dialer {
    identity: Option<secure::Identity>,
    /// The PC this phone is paired with (Noise IK).
    pc_key: Arc<Mutex<Option<secure::Key>>>,
    lan: Arc<Mutex<Vec<String>>>,
    /// Pairing with this address (Wi-Fi); USB is left alone meanwhile.
    pair_url: Option<String>,
    /// The PC key and code of the last pairing handshake (the key is
    /// remembered only once the PC confirms the code).
    seen: Arc<Mutex<Option<(secure::Key, u32)>>>,
    pairing_blocked: Arc<std::sync::atomic::AtomicBool>,
}

/// Has the PC refused this device's key (not just failed to answer)?
fn refused(e: &mira_link::LinkError) -> bool {
    matches!(e, mira_link::LinkError::Rejected(_) | mira_link::LinkError::Protocol(_))
}

impl Dialer {
    fn may_pair(&self) -> bool {
        !self.pairing_blocked.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Secures a fresh transport: Noise IK with the paired PC; else (or if
    /// that PC doesn't know us, e.g. another PC on the cable) pairing.
    async fn secure(&self, url: &str, io: secure::MsgPath, may_pair: bool) -> Result<mira_link::PathHandle, String> {
        let identity = self.identity.clone().ok_or("no device key")?;
        let pc = *self.pc_key.lock().unwrap();
        let io = match pc {
            Some(server) => {
                let mode = secure::ClientMode::Known { identity: identity.clone(), server };
                match secure::client(io, mode, 8192).await {
                    Ok(s) => return Ok(s.path),
                    Err(e) if may_pair && refused(&e) => dial(url).await?,
                    Err(e) => return Err(e.to_string()),
                }
            }
            None => io,
        };
        if !may_pair {
            return Err("not paired yet".into());
        }
        let s = secure::client(io, secure::ClientMode::Sas { identity }, 8192)
            .await
            .map_err(|e| e.to_string())?;
        if let (Some(k), Some(code)) = (s.server, s.sas) {
            *self.seen.lock().unwrap() = Some((k, code));
        }
        Ok(s.path)
    }

    /// USB: `urls` is "a|b", tried in order — the accessory bridge
    /// (`unix:@mira-usb`, no USB debugging needed), then adb reverse on
    /// loopback. Encrypted like Wi-Fi, and plugging into a PC that doesn't
    /// know this phone starts a pairing (code shown here, typed there).
    async fn usb(&self, urls: &str) -> Result<mira_link::PathHandle, String> {
        if self.pair_url.is_some() {
            return Err("pairing over Wi-Fi".into());
        }
        let mut last = "no USB address".to_string();
        for url in urls.split('|').filter(|u| !u.is_empty()) {
            // USB is this device only: the accessory socket or loopback.
            if mira_link::local::peer_of(url) != Some(mira_link::local::Peer::Device) {
                last = format!("{url}: not a USB address");
                continue;
            }
            match dial(url).await {
                Ok(io) => return self.secure(url, io, self.may_pair()).await,
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Wi-Fi: encrypted with the PC's known key, or pairing with
    /// `pair_url` when the user picked a PC to pair with.
    async fn lan(&self) -> Result<mira_link::PathHandle, String> {
        if let Some(url) = &self.pair_url
            && self.pc_key.lock().unwrap().is_none()
        {
            if !self.may_pair() {
                return Err("pairing stopped".into());
            }
            check_dial(url, tailnet_ok(url))?;
            let io = dial(url).await?;
            return self.secure(url, io, true).await;
        }
        let (Some(identity), Some(server)) = (self.identity.clone(), *self.pc_key.lock().unwrap())
        else {
            return Err("not paired yet".into());
        };
        let urls = self.lan.lock().unwrap().clone();
        for u in urls {
            if check_dial(&u, tailnet_ok(&u)).is_err() {
                continue;
            }
            let Ok(Ok(io)) = tokio::time::timeout(DIAL_TIMEOUT, ws_client::dial(&u, 8192)).await
            else {
                continue;
            };
            let mode = secure::ClientMode::Known {
                identity: identity.clone(),
                server,
            };
            if let Ok(s) = secure::client(io, mode, 8192).await {
                return Ok(s.path);
            }
        }
        Err("no Wi-Fi address reachable".into())
    }
}

async fn dial(url: &str) -> Result<secure::MsgPath, String> {
    match tokio::time::timeout(DIAL_TIMEOUT, ws_client::dial(url, 8192)).await {
        Ok(Ok(x)) => Ok(x),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("timeout".to_string()),
    }
}

async fn run(
    cfg: ClientConfig,
    sink: StreamSink<LinkEvent>,
    mut rx: mpsc::UnboundedReceiver<ClientMsg>,
    lan: Arc<Mutex<Vec<String>>>,
    pairing_blocked: Arc<std::sync::atomic::AtomicBool>,
) {
    let pair_url = cfg.pair_url.clone().map(link_url).filter(|u| {
        allow_tailnet(u); // typed or picked by the user
        check_dial(u, tailnet_ok(u)).is_ok()
    });
    let dialer = Dialer {
        identity: identity_of(&cfg.device_private, &cfg.device_public),
        pc_key: Arc::new(Mutex::new(
            cfg.pc_key.as_deref().and_then(|k| k.try_into().ok()),
        )),
        lan: lan.clone(),
        pair_url,
        seen: Arc::new(Mutex::new(None)),
        pairing_blocked,
    };
    let hello = ClientMsg::Hello {
        device_name: cfg.device_name.clone(),
        platform: cfg.platform.clone(),
        app_version: cfg.app_version.clone(),
        screen: (cfg.screen_w, cfg.screen_h),
        form: cfg.form.clone(),
    };
    let offline = || LinkEvent::Status {
        active: None,
        usb: false,
        lan: false,
        host: None,
    };
    let mut first = true;
    loop {
        let _ = sink.add(offline());

        // 1. Get a session over whatever works: USB first, then Wi-Fi.
        let (session, mut events, kind, watch) = loop {
            while rx.try_recv().is_ok() {} // don't replay taps made while offline
            let attempt = match dialer.usb(&cfg.usb_url).await {
                Ok(p) => Some((p, PathKind::Usb)),
                Err(_) => dialer.lan().await.ok().map(|p| (p, PathKind::Lan)),
            };
            if let Some((path, kind)) = attempt
                && let Ok((s, ev, w)) = connect(path, kind, LinkConfig::default()).await
            {
                break (s, ev, kind, w);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        };

        // 2. Keep both paths attached for the life of the session.
        let mut initial = Some(watch);
        let usb_url = cfg.usb_url.clone();
        let usb_keeper = keep_path(
            session.clone(),
            PathKind::Usb,
            Duration::from_millis(700),
            if kind == PathKind::Usb {
                initial.take()
            } else {
                None
            },
            {
                let d = dialer.clone();
                move || {
                    let (d, u) = (d.clone(), usb_url.clone());
                    async move { d.usb(&u).await }
                }
            },
        );
        let lan_keeper = keep_path(
            session.clone(),
            PathKind::Lan,
            Duration::from_secs(2),
            initial.take(),
            {
                let d = dialer.clone();
                move || {
                    let d = d.clone();
                    async move { d.lan().await }
                }
            },
        );

        if let Some(r) = running().lock().unwrap().as_mut() {
            r.session = Some(session.clone());
        }
        // Closes the session and stops the keepers however this scope ends:
        // session expiry, or `stop()` aborting the whole task.
        let _guard = SessionGuard {
            session: session.clone(),
            keepers: vec![usb_keeper, lan_keeper],
        };
        let mut files_linked = false;

        let _ = session.send(encode(&hello)).await;
        let mut pending = false; // a pairing is waiting for the PC's user

        // A replacement session: tell the app now (not while offline), so
        // what it re-sends (e.g. reopening media streams) isn't discarded.
        if !first {
            let _ = sink.add(LinkEvent::Reset);
        }
        first = false;

        // 3. Pump events both ways until the session ends.
        let mut host: Option<String> = None;
        let (mut usb_up, mut lan_up) = (false, false);
        let mut active: Option<PathKind> = None;
        let status =
            |active: Option<PathKind>, usb, lan, host: &Option<String>| LinkEvent::Status {
                active: active.map(|k| k.to_string()),
                usb,
                lan,
                host: host.clone(),
            };
        loop {
            tokio::select! {
                ev = events.recv() => {
                    let Some(ev) = ev else { break };
                    match ev {
                        Event::Message(b) => match decode::<ServerMsg>(&b) {
                            Ok(ServerMsg::Art { key, bytes }) => {
                                let _ = sink.add(LinkEvent::Art { key, bytes });
                            }
                            // App update pieces: binary too ("apk:<offset>:<total>").
                            Ok(ServerMsg::ApkChunk { offset, total, bytes }) => {
                                let _ = sink.add(LinkEvent::Art { key: format!("apk:{offset}:{total}"), bytes });
                            }
                            Ok(ServerMsg::PairPending { host: h, os, fingerprint, path, expires_in }) => {
                                pending = true;
                                let code = dialer.seen.lock().unwrap().map(|(_, c)| secure::format_sas(c)).unwrap_or_default();
                                let _ = sink.add(LinkEvent::Pairing { code, host: h, os, fingerprint, path, expires_in });
                            }
                            Ok(ServerMsg::File(m)) => files().peer(m),
                            Ok(ServerMsg::PairResult { ok, reason }) => {
                                pending = false;
                                if ok {
                                    // The PC's user typed our code: now (and
                                    // only now) this PC's key is remembered.
                                    let seen = dialer.seen.lock().unwrap().map(|(k, _)| k);
                                    if let Some(k) = seen {
                                        *dialer.pc_key.lock().unwrap() = Some(k);
                                        let _ = sink.add(LinkEvent::PcKey { key: k.to_vec() });
                                    }
                                    let _ = session.send(encode(&hello)).await;
                                } else {
                                    dialer.pairing_blocked.store(true, std::sync::atomic::Ordering::Relaxed);
                                }
                                let _ = sink.add(LinkEvent::PairResult { ok, reason });
                            }
                            Ok(msg) => {
                                if let ServerMsg::Welcome { host: h, lan_urls, .. } = &msg {
                                    // A trusted session (pairing ones get no
                                    // Welcome): files go through it.
                                    if !files_linked {
                                        files_linked = true;
                                        let wrap: fn(mira_proto::FileMsg) -> Vec<u8> = |m| encode(&ClientMsg::File(m));
                                        files().set_link(Some(Arc::new(mira_xfer::SessionLink { session: session.clone(), wrap })));
                                    }
                                    // Only a paired PC welcomes us (its key
                                    // came from the handshake, never from here).
                                    let k = *dialer.pc_key.lock().unwrap();
                                    if let Some(k) = k {
                                        let _ = sink.add(LinkEvent::PcKey { key: k.to_vec() });
                                    }
                                    host = Some(h.clone());
                                    // Its Tailscale address, learned over
                                    // USB (the cable is the PC itself).
                                    if active == Some(PathKind::Usb) {
                                        for u in lan_urls {
                                            allow_tailnet(u);
                                        }
                                    }
                                    let mut l = lan.lock().unwrap();
                                    // Only LAN addresses (and, with remote
                                    // over Tailscale on, the PC's tailnet
                                    // one from USB), whatever the PC sends.
                                    for u in lan_urls.iter().filter(|u| check_dial(u, tailnet_ok(u)).is_ok()) {
                                        if !l.contains(u) {
                                            l.insert(0, u.clone());
                                        }
                                    }
                                    drop(l);
                                    let _ = sink.add(status(active, usb_up, lan_up, &host));
                                }
                                if let Ok(json) = serde_json::to_string(&msg) {
                                    let _ = sink.add(LinkEvent::Message { json });
                                }
                            }
                            Err(_) => {}
                        },
                        Event::PathUp(k) | Event::PathDown(k) => {
                            let up = matches!(ev, Event::PathUp(_));
                            match k {
                                PathKind::Usb => usb_up = up,
                                _ => lan_up = up,
                            }
                            let _ = sink.add(status(active, usb_up, lan_up, &host));
                        }
                        Event::ActivePath(k) => {
                            active = k;
                            let _ = sink.add(status(active, usb_up, lan_up, &host));
                        }
                        Event::Closed(_) => {
                            if pending {
                                // Ended without an answer (timed out, PC
                                // restarted): don't start another by itself.
                                dialer.pairing_blocked.store(true, std::sync::atomic::Ordering::Relaxed);
                                let _ = sink.add(LinkEvent::PairResult { ok: false, reason: "The PC ended the pairing".into() });
                            }
                            break;
                        }
                        Event::Datagram { stream, payload } => {
                            let _ = sink.add(LinkEvent::Media { stream, bytes: payload.to_vec() });
                        }
                    }
                }
                Some(msg) = rx.recv() => {
                    if active.is_some() {
                        let _ = session.send(encode(&msg)).await;
                    }
                }
            }
        }
    }
}

struct SessionGuard {
    session: SessionHandle,
    keepers: Vec<tokio::task::JoinHandle<()>>,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        files().set_link(None);
        for k in &self.keepers {
            k.abort();
        }
        let s = self.session.clone();
        rt().spawn(async move { s.close().await });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The phone never dials the internet: a public address, a name (DNS)
    /// or a relay is refused before any socket opens.
    #[test]
    fn non_local_addresses_are_refused() {
        for u in ["ws://8.8.8.8:7701/link", "wss://relay.example.com/link", "ws://[2606:4700::1111]:7701/link", "ws://desk.local:7701/link"] {
            assert!(check_dial(u, true).is_err(), "{u}");
        }
        assert!(check_dial("ws://192.168.1.5:7701/link", false).is_ok());
        assert!(check_dial("unix:@mira-usb", false).is_ok());
        assert_eq!(link_url("192.168.1.5".into()), "ws://192.168.1.5:7701/link");
        assert_eq!(link_url("fd00::5".into()), "ws://[fd00::5]:7701/link");
    }

    /// A tailnet address is dialled only with remote over Tailscale on and
    /// once the user (or the PC over USB) added it.
    #[test]
    fn tailnet_needs_the_user() {
        let u = "ws://100.100.7.8:7701/link";
        let v6 = "ws://[fd7a:115c:a1e0::7]:7701/link";
        set_tailscale(true);
        assert!(check_dial(u, tailnet_ok(u)).is_err());
        allow_tailnet(u);
        allow_tailnet(v6);
        assert!(check_dial(u, tailnet_ok(u)).is_ok());
        assert!(check_dial(v6, tailnet_ok(v6)).is_ok());
        // Switch off: refused, even though it was added.
        set_tailscale(false);
        assert!(check_dial(u, tailnet_ok(u)).is_err());
        assert!(check_dial(v6, tailnet_ok(v6)).is_err());
    }

    /// Pairing with an internet address fails at once, without dialling.
    #[tokio::test]
    async fn pairing_refuses_the_internet() {
        let (private, public) = generate_identity();
        let t = std::time::Instant::now();
        let e = pair("8.8.8.8".into(), "123456".into(), private, public).await.unwrap_err();
        assert!(e.contains("never goes online"), "{e}");
        assert!(t.elapsed() < Duration::from_millis(200));
    }

    /// The Wi-Fi dialler skips every address that isn't local: with only
    /// internet ones it gives up without trying any.
    #[tokio::test]
    async fn lan_dialer_skips_internet_addresses() {
        let d = Dialer {
            identity: identity_of(&generate_identity().0, &generate_identity().1),
            pc_key: Arc::new(Mutex::new(Some([7u8; 32]))),
            lan: Arc::new(Mutex::new(vec!["ws://8.8.8.8:7701/link".into(), "ws://relay.example.com/link".into()])),
            pair_url: None,
            seen: Arc::new(Mutex::new(None)),
            pairing_blocked: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        let t = std::time::Instant::now();
        assert!(d.lan().await.is_err());
        assert!(t.elapsed() < Duration::from_millis(200), "nothing was dialled");
        assert!(d.usb("ws://8.8.8.8:7701/link").await.is_err());
    }
}
