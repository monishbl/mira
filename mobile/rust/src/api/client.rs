//! Phone-side link client, exposed to Dart through flutter_rust_bridge.
//!
//! One background task owns the session: it dials USB (the accessory
//! bridge, else adb reverse → 127.0.0.1), the PC on a USB tethering link
//! (found by probing the link, see [`mira_link::nearby`]) and every known
//! Wi-Fi / Ethernet URL, keeps all of them attached (USB > tethering > LAN,
//! see `PathKind`), and starts a fresh session if the old one expires.
//! Dart only sees a stream of [`LinkEvent`]s and a few input functions.
//!
//! The app reports the phone's interfaces ([`set_interfaces`], from
//! Android's network callbacks and the tethering broadcast). With them the
//! link never dials a LAN address that only mobile data or a VPN would
//! carry, and rescans the tether link as soon as it appears.
//!
//! Pairing: a PC this phone doesn't know (or that doesn't know it) gets a
//! Noise XX handshake; both ends derive a 6-digit code and the PC answers
//! `PairPending`. The app shows the code ([`LinkEvent::Pairing`]) and the
//! PC's user types it there. Only then ([`LinkEvent::PairResult`]) does the
//! phone remember the PC's key, so a changed or impersonated PC is never
//! trusted silently. Known PCs use Noise IK. Plain (unencrypted) links are
//! gone.
//!
//! Pairing never starts by itself: only for the PC the user picked
//! (`pair_url`), or over USB (the accessory, or adb reverse on loopback,
//! which is how Windows PCs connect) once the user asked for it
//! ([`retry_pairing`]). Any app on the phone can listen on 127.0.0.1, so
//! a failed IK handshake with the paired PC is just a failure, never a
//! reason to pair with whoever answered.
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
    /// Connection state. `active` is "usb", "tether", "lan" or None
    /// (offline). The phone never dials a "remote" path. `usb`, `tether`,
    /// `lan`: which paths are up. `lan_via`: what the LAN path runs over,
    /// "wifi" or "ethernet" ("" when not known or not up).
    Status {
        active: Option<String>,
        usb: bool,
        lan: bool,
        host: Option<String>,
        tether: bool,
        lan_via: String,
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
    /// The pairing ended: paired (`ok`), or not (`reason`). After it the
    /// phone doesn't pair again until [`retry_pairing`].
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

/// One IPv4 address of one of the phone's network interfaces, as Android
/// reports it.
pub struct NetIface {
    /// "wlan0", "rndis0", "eth0", "rmnet_data0"…
    pub name: String,
    pub address: String,
    pub prefix: u8,
    /// The transport of the interface's network: "wifi", "ethernet",
    /// "cellular", "vpn", "usb", "bluetooth", or "" (not a network of its
    /// own, like USB tethering's interface).
    pub transport: String,
}

/// The phone's interfaces right now (None until the app first reports
/// them: then LAN addresses are dialled as before, tethering not at all).
struct Net {
    ifaces: Option<Vec<mira_link::nearby::Iface>>,
    /// Bumped on every change: the tether dialler rescans at once.
    generation: u64,
}

fn net() -> &'static Mutex<Net> {
    static N: OnceLock<Mutex<Net>> = OnceLock::new();
    N.get_or_init(|| Mutex::new(Net { ifaces: None, generation: 0 }))
}

/// Wakes the tether dialler when the interfaces change.
fn net_changed() -> &'static tokio::sync::Notify {
    static N: OnceLock<tokio::sync::Notify> = OnceLock::new();
    N.get_or_init(tokio::sync::Notify::new)
}

/// The phone's interfaces changed (network callback, tethering on/off).
/// Only private IPv4 addresses are kept.
#[flutter_rust_bridge::frb(sync)]
pub fn set_interfaces(list: Vec<NetIface>) {
    let ifaces: Vec<_> = list
        .iter()
        .filter_map(|i| mira_link::nearby::Iface::parse(&i.name, &i.address, i.prefix, &i.transport))
        .collect();
    let mut n = net().lock().unwrap();
    if n.ifaces.as_ref() == Some(&ifaces) {
        return;
    }
    n.ifaces = Some(ifaces);
    n.generation += 1;
    drop(n);
    net_changed().notify_waiters();
}

/// The tether links' addresses that answer on the device port, as bare
/// IPs (the pairing screen lists them: "PC on USB tethering"). Only a
/// TCP connect; nothing is sent, and connecting still needs the code.
pub async fn scan_tether() -> Vec<String> {
    let links: Vec<_> = tether_links();
    if links.is_empty() {
        return vec![];
    }
    rt().spawn(async move {
        let hosts: Vec<_> = links.iter().flat_map(|i| mira_link::nearby::tether_hosts(i, &[])).collect();
        let mut rx = mira_link::nearby::probe(hosts, LINK_PORT, PROBE_WAIT);
        let mut out = vec![];
        while let Some(h) = rx.recv().await {
            out.push(h.to_string());
        }
        out
    })
    .await
    .unwrap_or_default()
}

/// Wakes a sleeping PC (Wake-on-LAN): a "magic packet" for each of `macs`,
/// broadcast on the phone's own Wi-Fi / Ethernet links and nowhere else.
/// Returns how many were sent (0: not on a local network). Nothing answers
/// one, so whether the PC wakes only shows when it connects.
pub fn wake_pc(macs: Vec<String>) -> i32 {
    use mira_link::nearby::Medium;
    let links: Vec<_> = net()
        .lock()
        .unwrap()
        .ifaces
        .iter()
        .flatten()
        .filter(|i| matches!(i.medium, Medium::Wifi | Medium::Ethernet) && i.prefix < 31)
        .cloned()
        .collect();
    let packets: Vec<_> = macs.iter().filter_map(|m| magic_packet(m)).collect();
    let mut sent = 0;
    for l in links {
        let Ok(s) = std::net::UdpSocket::bind((l.addr, 0)) else { continue };
        if s.set_broadcast(true).is_err() {
            continue;
        }
        for p in &packets {
            sent += i32::from(s.send_to(p, (l.broadcast(), 9)).is_ok());
        }
    }
    sent
}

/// Six 0xff, then the card's address sixteen times.
fn magic_packet(mac: &str) -> Option<Vec<u8>> {
    let m: Vec<u8> = mac.split([':', '-']).map(|p| u8::from_str_radix(p, 16).ok()).collect::<Option<_>>()?;
    (m.len() == 6).then(|| [vec![0xff; 6], m.repeat(16)].concat())
}

fn tether_links() -> Vec<mira_link::nearby::Iface> {
    net().lock().unwrap().ifaces.as_deref().map(|l| mira_link::nearby::tethers(l).cloned().collect()).unwrap_or_default()
}

/// May the LAN path dial `url`, and over what? `Some(None)`: yes, medium
/// unknown (no interface report yet, or not an IPv4 address); `None`: no:
/// only mobile data or a VPN would carry it, no local network is up, or it
/// is on a USB tether link (the tether path's job, not the LAN's).
fn lan_route(url: &str) -> Option<Option<mira_link::nearby::Medium>> {
    route_of(url).filter(|m| *m != Some(mira_link::nearby::Medium::Tether))
}

/// Like [`lan_route`], tether links included (pairing with a PC the user
/// picked on one).
fn route_of(url: &str) -> Option<Option<mira_link::nearby::Medium>> {
    use mira_link::nearby::{any_lan, route};
    let n = net().lock().unwrap();
    let Some(ifaces) = n.ifaces.as_deref() else {
        return Some(None);
    };
    if mira_link::local::peer_of(url) == Some(mira_link::local::Peer::Tailnet) {
        // Reached through the Tailscale app's VPN: whatever network is up.
        return Some(None);
    }
    let m = match url_ipv4(url) {
        Some(ip) => route(ifaces, ip),
        None => any_lan(ifaces), // IPv6 LAN: over Wi-Fi or Ethernet only
    }?;
    Some(Some(m))
}

/// The IPv4 address in a `ws://a.b.c.d:port/…` URL.
fn url_ipv4(url: &str) -> Option<std::net::Ipv4Addr> {
    let rest = url.strip_prefix("ws://").or_else(|| url.strip_prefix("wss://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    authority.rsplit_once(':').map_or(authority, |(h, _)| h).parse().ok()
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

/// The user forgot the PC this phone is connected to: tells it to remove
/// this phone as well (so nothing reconnects without a new code). Waits a
/// moment for the message to leave before the app stops the link.
pub fn unpair() {
    send(ClientMsg::Unpair);
    std::thread::sleep(Duration::from_millis(400));
}

/// The user asked to pair over USB ("Pair over USB", "Try again"): the
/// USB link (accessory or adb reverse) may now pair with the PC on the
/// cable, once. Pairing is off after every [`start`] (unless it has a
/// `pair_url`) and after each pairing ends.
#[flutter_rust_bridge::frb(sync)]
pub fn retry_pairing() {
    if let Some(r) = running().lock().unwrap().as_ref() {
        r.pairing_blocked.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Legacy: paired over Wi-Fi with a code shown in an older PC's admin panel
/// (before 1.13). That handshake let a fake PC guess the code, so it's gone:
/// the PC needs updating.
pub async fn pair(
    _url: String,
    _code: String,
    _device_private: Vec<u8>,
    _device_public: Vec<u8>,
) -> Result<Vec<u8>, String> {
    Err("This PC runs an old Mira: update Mira on the PC, then pair again.".into())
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
    /// No pairing until the user asks for one (see [`retry_pairing`]).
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
    let blocked = Arc::new(std::sync::atomic::AtomicBool::new(blocked_at_start(&cfg)));
    let task = rt().spawn(run(cfg, sink, rx, lan.clone(), blocked.clone()));
    *running().lock().unwrap() = Some(Running {
        tx,
        session: None,
        lan,
        pairing_blocked: blocked,
        task,
    });
}

/// Pairing is off when the link starts, unless the user just picked a PC
/// to pair with: a phone never pairs with whatever answers by itself.
fn blocked_at_start(cfg: &ClientConfig) -> bool {
    cfg.pair_url.is_none()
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

// ---- watching the other paired PCs -------------------------------------------

/// The links to paired PCs that aren't the one on screen, by key.
fn watched() -> &'static Mutex<std::collections::HashMap<secure::Key, Watched>> {
    static W: OnceLock<Mutex<std::collections::HashMap<secure::Key, Watched>>> = OnceLock::new();
    W.get_or_init(Default::default)
}

struct Watched {
    tx: mpsc::UnboundedSender<ClientMsg>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Watched {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Closes a watched PC's session however its task ends.
struct WatchedSession(SessionHandle);

impl Drop for WatchedSession {
    fn drop(&mut self) {
        let s = self.0.clone();
        rt().spawn(async move { s.close().await });
    }
}

/// How long to wait before looking again for a watched PC that's away.
const WATCH_RETRY: Duration = Duration::from_secs(20);

/// Follows another PC this phone is paired with, beside the one on screen
/// ([`start`]): only its AI agents' questions and its notifications come
/// through ([`LinkEvent::Message`]), and only answers go back
/// ([`watch_send`]). Over the local network only; never pairs. It says no
/// Hello, so that PC sends no deck and doesn't take the phone as opened.
/// [`LinkEvent::Status`] says whether it's there.
pub fn watch_start(pc_key: Vec<u8>, lan_urls: Vec<String>, device_private: Vec<u8>, device_public: Vec<u8>, sink: StreamSink<LinkEvent>) {
    let Ok(key) = <secure::Key>::try_from(pc_key) else { return };
    for u in &lan_urls {
        allow_tailnet(u);
    }
    let lan = lan_urls.into_iter().filter(|u| check_dial(u, tailnet_ok(u)).is_ok()).collect();
    let dialer = Dialer {
        identity: identity_of(&device_private, &device_public),
        pc_key: Arc::new(Mutex::new(Some(key))),
        lan: Arc::new(Mutex::new(lan)),
        pair_url: None,
        seen: Default::default(),
        pairing_blocked: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        lan_via: Default::default(),
        tether: Default::default(),
        refused: Default::default(),
    };
    let (tx, rx) = mpsc::unbounded_channel();
    let task = rt().spawn(watch(dialer, sink, rx));
    watched().lock().unwrap().insert(key, Watched { tx, task });
}

/// Stops following every other PC.
#[flutter_rust_bridge::frb(sync)]
pub fn watch_stop() {
    watched().lock().unwrap().clear();
}

/// An answer for a watched PC: a `ClientMsg` as JSON. False if it isn't
/// one of those, or that PC isn't watched.
#[flutter_rust_bridge::frb(sync)]
pub fn watch_send(pc_key: Vec<u8>, json: String) -> bool {
    let (Ok(key), Ok(m)) = (<secure::Key>::try_from(pc_key), serde_json::from_str::<ClientMsg>(&json)) else {
        return false;
    };
    is_answer(&m) && watched().lock().unwrap().get(&key).is_some_and(|w| w.tx.send(m).is_ok())
}

/// All a watched PC is ever sent (besides "no stats, please").
fn is_answer(m: &ClientMsg) -> bool {
    matches!(m, ClientMsg::AgentAnswer { .. } | ClientMsg::AgentFocus { .. } | ClientMsg::AgentProgress { .. } | ClientMsg::AgentSeen { .. })
}

/// All that's taken from one.
fn is_watched(m: &ServerMsg) -> bool {
    matches!(
        m,
        ServerMsg::AgentAsks(_)
            | ServerMsg::AgentQueue { .. }
            | ServerMsg::AgentProfiles { .. }
            | ServerMsg::AgentSteps(_)
            | ServerMsg::AgentInTerminal(_)
            | ServerMsg::Notification(_)
    )
}

async fn watch(dialer: Dialer, sink: StreamSink<LinkEvent>, mut rx: mpsc::UnboundedReceiver<ClientMsg>) {
    let status = |lan: bool| LinkEvent::Status {
        active: lan.then(|| PathKind::Lan.to_string()),
        usb: false,
        lan,
        host: None,
        tether: false,
        lan_via: String::new(),
    };
    loop {
        let notified = net_changed().notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if let Ok(path) = dialer.lan().await
            && let Ok((session, mut events, _keep)) = connect(path, PathKind::Lan, LinkConfig::default()).await
        {
            let _guard = WatchedSession(session.clone());
            while rx.try_recv().is_ok() {} // answers to questions of before
            // Without a Hello a PC takes a phone as showing its stats.
            let _ = session.send(encode(&ClientMsg::WatchStats { on: false })).await;
            let _ = sink.add(status(true));
            loop {
                tokio::select! {
                    ev = events.recv() => match ev {
                        Some(Event::Message(b)) => {
                            if let Ok(m) = decode::<ServerMsg>(&b)
                                && is_watched(&m)
                                && let Ok(json) = serde_json::to_string(&m)
                            {
                                let _ = sink.add(LinkEvent::Message { json });
                            }
                        }
                        // One path only: without it, dial again.
                        None | Some(Event::Closed(_) | Event::PathDown(_)) => break,
                        Some(_) => {}
                    },
                    Some(m) = rx.recv() => {
                        let _ = session.send(encode(&m)).await;
                    }
                }
            }
            let _ = sink.add(status(false));
        }
        until_net_changes(notified, WATCH_RETRY).await;
        // Not at once either: Wi-Fi coming and going reports many changes.
        tokio::time::sleep(Duration::from_secs(1)).await;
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

/// The device port (mirad's default; tether probes use it).
const LINK_PORT: u16 = 7701;
/// How long a tether probe waits for each host's TCP connect.
const PROBE_WAIT: Duration = Duration::from_millis(400);
/// A whole-subnet tether scan at most this often while nothing changes
/// (between them only the remembered address is tried).
const TETHER_RESCAN: Duration = Duration::from_secs(15);

/// The tether dialler's memory.
#[flutter_rust_bridge::frb(ignore)]
#[derive(Default)]
struct TetherScan {
    /// Where the PC answered last time (tried first).
    last_host: Option<std::net::Ipv4Addr>,
    /// The last whole-subnet scan, and the interface generation it saw.
    last_full: Option<std::time::Instant>,
    generation: u64,
}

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
    /// What the last LAN path went over ("wifi" / "ethernet"), if known.
    lan_via: Arc<Mutex<Option<mira_link::nearby::Medium>>>,
    tether: Arc<Mutex<TetherScan>>,
    /// The PC answered but doesn't know this phone (any more).
    refused: Arc<std::sync::atomic::AtomicBool>,
}

/// A wait for the interfaces to change, armed before they are read (so a
/// change in between isn't missed).
async fn until_net_changes(notified: std::pin::Pin<&mut tokio::sync::futures::Notified<'_>>, max: Duration) {
    let _ = tokio::time::timeout(max, notified).await;
}

/// Has the PC refused this device's key (not just failed to answer)?
fn refused(e: &mira_link::LinkError) -> bool {
    matches!(e, mira_link::LinkError::Rejected(_) | mira_link::LinkError::Protocol(_))
}

impl Dialer {
    fn note(&self, e: &mira_link::LinkError) {
        if refused(e) {
            self.refused.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Why a whole round of dialling failed, as a code for the app ("" for
    /// a phone that isn't paired yet: the pairing screen covers that).
    fn trouble(&self) -> &'static str {
        if self.pc_key.lock().unwrap().is_none() || self.pair_url.is_some() {
            return "";
        }
        if self.refused.swap(false, std::sync::atomic::Ordering::Relaxed) {
            return "refused";
        }
        let n = net().lock().unwrap();
        match n.ifaces.as_deref() {
            Some(i) if mira_link::nearby::any_lan(i).is_none() && mira_link::nearby::tethers(i).next().is_none() => "no_network",
            _ => "not_found",
        }
    }

    fn may_pair(&self) -> bool {
        !self.pairing_blocked.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Secures a fresh transport: Noise IK with the paired PC; else (or if
    /// that PC doesn't know us, e.g. another PC on the cable) pairing, but
    /// only when `may_pair` (the user asked).
    async fn secure(&self, url: &str, io: secure::MsgPath, may_pair: bool) -> Result<mira_link::PathHandle, String> {
        let identity = self.identity.clone().ok_or("no device key")?;
        let pc = *self.pc_key.lock().unwrap();
        let io = match pc {
            Some(server) => {
                let mode = secure::ClientMode::Known { identity: identity.clone(), server };
                match secure::client(io, mode, 8192).await {
                    Ok(s) => return Ok(s.path),
                    Err(e) if may_pair && refused(&e) => dial(url).await?,
                    Err(e) => {
                        self.note(&e);
                        return Err(e.to_string());
                    }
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
    /// loopback. Encrypted like Wi-Fi. A PC on the cable that doesn't know
    /// this phone gets a pairing (code shown here, typed there) only once
    /// the user asked for it ("Pair over USB"), over either.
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
            // The PC the user picked, on Wi-Fi, Ethernet or a tether link;
            // never over mobile data.
            let via = route_of(url).ok_or("not on a local network")?;
            let io = dial(url).await?;
            let path = self.secure(url, io, true).await?;
            *self.lan_via.lock().unwrap() = via;
            return Ok(path);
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
            // Only over Wi-Fi or Ethernet (never mobile data); addresses on
            // a USB tether link are the tether path's.
            let Some(via) = lan_route(&u) else {
                continue;
            };
            let Ok(Ok(io)) = tokio::time::timeout(DIAL_TIMEOUT, ws_client::dial(&u, 8192)).await
            else {
                continue;
            };
            let mode = secure::ClientMode::Known {
                identity: identity.clone(),
                server,
            };
            match secure::client(io, mode, 8192).await {
                Ok(s) => {
                    *self.lan_via.lock().unwrap() = via;
                    return Ok(s.path);
                }
                Err(e) => self.note(&e),
            }
        }
        Err("no Wi-Fi address reachable".into())
    }

    /// USB tethering: the PC on the phone's tether link (rndis0 / ncm0 /
    /// usb0). Its address is whatever the phone's DHCP server gave it, so
    /// the remembered one is tried first, then the whole subnet (a /24 at
    /// most) is probed for the device port: a TCP connect, nothing sent.
    /// A host that answers must then complete Noise IK with the key this
    /// phone paired with; any other host (another PC, a stranger
    /// listening on the port) fails the handshake and is skipped. Never
    /// pairs: an unpaired PC here only shows on the pairing screen
    /// ([`scan_tether`]), for the user to pick.
    ///
    /// `wait`: on failure, wait (a few seconds at most) for the interfaces
    /// to change before returning, so a keeper retrying it doesn't spin
    /// while tethering is off but reacts as soon as it is turned on.
    async fn tether(&self, wait: bool) -> Result<mira_link::PathHandle, String> {
        let notified = net_changed().notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let r = self.tether_once().await;
        if r.is_err() && wait {
            until_net_changes(notified, Duration::from_secs(4)).await;
        }
        r
    }

    async fn tether_once(&self) -> Result<mira_link::PathHandle, String> {
        if self.pair_url.is_some() {
            return Err("pairing over Wi-Fi".into());
        }
        let (Some(identity), Some(server)) = (self.identity.clone(), *self.pc_key.lock().unwrap())
        else {
            return Err("not paired yet".into());
        };
        let (generation, links) = {
            let n = net().lock().unwrap();
            let links: Vec<_> = n.ifaces.as_deref().map(|l| mira_link::nearby::tethers(l).cloned().collect()).unwrap_or_default();
            (n.generation, links)
        };
        if links.is_empty() {
            return Err("no USB tethering".into());
        }
        // Remembered: where the PC answered last, and its addresses from
        // Welcome or mDNS that fall on a tether link.
        let mut preferred: Vec<std::net::Ipv4Addr> = self.tether.lock().unwrap().last_host.into_iter().collect();
        preferred.extend(self.lan.lock().unwrap().iter().filter_map(|u| url_ipv4(u)));
        let full = {
            let t = self.tether.lock().unwrap();
            t.generation != generation || t.last_full.is_none_or(|at| at.elapsed() >= TETHER_RESCAN)
        };
        let hosts: Vec<_> = links
            .iter()
            .flat_map(|l| {
                if full {
                    mira_link::nearby::tether_hosts(l, &preferred)
                } else {
                    preferred.iter().copied().filter(|p| l.contains(*p) && *p != l.addr).collect()
                }
            })
            .collect();
        if full {
            let mut t = self.tether.lock().unwrap();
            t.last_full = Some(std::time::Instant::now());
            t.generation = generation;
        }
        let mut answered = mira_link::nearby::probe(hosts, LINK_PORT, PROBE_WAIT);
        while let Some(h) = answered.recv().await {
            let url = format!("ws://{h}:{LINK_PORT}/link");
            if check_dial(&url, false).is_err() {
                continue;
            }
            let Ok(io) = dial(&url).await else { continue };
            let mode = secure::ClientMode::Known { identity: identity.clone(), server };
            if let Ok(s) = secure::client(io, mode, 8192).await {
                self.tether.lock().unwrap().last_host = Some(h);
                return Ok(s.path);
            }
        }
        Err("PC not found on USB tethering".into())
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
        lan_via: Default::default(),
        tether: Default::default(),
        refused: Default::default(),
    };
    let mut trouble = "";
    let mut tell = |why: &'static str| {
        if trouble != why {
            trouble = why;
            let _ = sink.add(link_trouble(why));
        }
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
        tether: false,
        lan_via: String::new(),
    };
    let mut first = true;
    loop {
        let _ = sink.add(offline());

        // 1. Get a session over whatever works: USB (accessory, adb), then
        //    USB tethering, then Wi-Fi / Ethernet.
        // Pairing with a PC the user picked: after a few failed tries, say
        // why (instead of looking for it silently forever).
        let mut pair_fails = 0u32;
        let (session, mut events, kind, watch) = loop {
            while rx.try_recv().is_ok() {} // don't replay taps made while offline
            let attempt = match dialer.usb(&cfg.usb_url).await {
                Ok(p) => Ok((p, PathKind::Usb)),
                Err(_) => match dialer.tether(false).await {
                    Ok(p) => Ok((p, PathKind::Tether)),
                    Err(_) => dialer.lan().await.map(|p| (p, PathKind::Lan)),
                },
            };
            let failed = match attempt {
                Ok((path, kind)) => match connect(path, kind, LinkConfig::default()).await {
                    Ok((s, ev, w)) => break (s, ev, kind, w),
                    Err(e) => e.to_string(),
                },
                Err(e) => e,
            };
            if dialer.pair_url.is_some() && dialer.may_pair() {
                pair_fails += 1;
                if pair_fails >= 3 {
                    dialer.pairing_blocked.store(true, std::sync::atomic::Ordering::Relaxed);
                    let _ = sink.add(LinkEvent::PairResult { ok: false, reason: format!("Couldn't reach that PC ({failed})") });
                }
            }
            tell(dialer.trouble());
            tokio::time::sleep(Duration::from_secs(1)).await;
        };
        tell("");

        // 2. Keep every path attached for the life of the session.
        let mut initial = Some(watch);
        let tether_keeper = keep_path(
            session.clone(),
            PathKind::Tether,
            Duration::from_millis(500),
            if kind == PathKind::Tether { initial.take() } else { None },
            {
                let d = dialer.clone();
                move || {
                    let d = d.clone();
                    async move { d.tether(true).await }
                }
            },
        );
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
            keepers: vec![usb_keeper, tether_keeper, lan_keeper],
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
        let (mut usb_up, mut tether_up, mut lan_up) = (false, false, false);
        let mut active: Option<PathKind> = None;
        let lan_via = dialer.lan_via.clone();
        let status = |active: Option<PathKind>, (usb, tether, lan): (bool, bool, bool), host: &Option<String>| LinkEvent::Status {
            active: active.map(|k| k.to_string()),
            usb,
            lan,
            host: host.clone(),
            tether,
            lan_via: if lan { lan_via.lock().unwrap().map(|m| m.as_str().to_string()).unwrap_or_default() } else { String::new() },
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
                            Ok(ServerMsg::PairPending { host: h, os, fingerprint: _, path, expires_in }) => {
                                pending = true;
                                // Code and fingerprint both come from the
                                // handshake, never from what the PC says.
                                let (code, fingerprint) = pairing_shown(*dialer.seen.lock().unwrap());
                                let _ = sink.add(LinkEvent::Pairing { code, host: h, os, fingerprint, path, expires_in });
                            }
                            Ok(ServerMsg::File(m)) => files().peer(m),
                            Ok(ServerMsg::PairResult { ok, reason }) => {
                                pending = false;
                                // Asked for one pairing: the next needs the user again.
                                dialer.pairing_blocked.store(true, std::sync::atomic::Ordering::Relaxed);
                                if ok {
                                    // The PC's user typed our code: now (and
                                    // only now) this PC's key is remembered.
                                    let seen = dialer.seen.lock().unwrap().map(|(k, _)| k);
                                    if let Some(k) = seen {
                                        *dialer.pc_key.lock().unwrap() = Some(k);
                                        let _ = sink.add(LinkEvent::PcKey { key: k.to_vec() });
                                    }
                                    let _ = session.send(encode(&hello)).await;
                                }
                                let _ = sink.add(LinkEvent::PairResult { ok, reason });
                            }
                            Ok(msg) => {
                                if matches!(msg, ServerMsg::Layout(_)) {
                                    tell("");
                                }
                                if let ServerMsg::Welcome { host: h, lan_urls, .. } = &msg {
                                    // Connected to the paired PC: a pairing
                                    // the user allowed isn't needed any more.
                                    dialer.pairing_blocked.store(true, std::sync::atomic::Ordering::Relaxed);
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
                                    if active.is_some_and(PathKind::is_cable) {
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
                                    let _ = sink.add(status(active, (usb_up, tether_up, lan_up), &host));
                                }
                                if let Ok(json) = serde_json::to_string(&msg) {
                                    let _ = sink.add(LinkEvent::Message { json });
                                }
                            }
                            // A newer PC's screens can hold things this app
                            // doesn't know. Other unknown messages are just
                            // skipped.
                            Err(_) if is_view(&b) => tell("update_app"),
                            Err(_) => {}
                        },
                        Event::PathUp(k) | Event::PathDown(k) => {
                            let up = matches!(ev, Event::PathUp(_));
                            match k {
                                PathKind::Usb => usb_up = up,
                                PathKind::Tether => tether_up = up,
                                _ => lan_up = up,
                            }
                            let _ = sink.add(status(active, (usb_up, tether_up, lan_up), &host));
                        }
                        Event::ActivePath(k) => {
                            active = k;
                            let _ = sink.add(status(active, (usb_up, tether_up, lan_up), &host));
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
                        let _ = if pointless_late(&msg) {
                            session.send_expiring(encode(&msg), INPUT_TTL).await
                        } else {
                            session.send(encode(&msg)).await
                        };
                    }
                }
            }
        }
    }
}

/// Tells the app why there is no connection (or why the screens can't be
/// shown). Sent as a message of its own, like the PC's.
fn link_trouble(why: &str) -> LinkEvent {
    LinkEvent::Message { json: format!(r#"{{"LinkTrouble":{{"why":"{why}"}}}}"#) }
}

/// Their places in `ServerMsg` (a test holds them to it).
const LAYOUT_MSG: u8 = 3;
const CATALOG_MSG: u8 = 11;

/// Is this (undecodable) message a layout or the gallery? postcard starts
/// a message with its variant's number.
fn is_view(b: &[u8]) -> bool {
    matches!(b.first(), Some(&(LAYOUT_MSG | CATALOG_MSG)))
}

/// A tap that hasn't reached the PC by now is given up: the user has seen
/// nothing happen and moved on (or tapped again).
const INPUT_TTL: Duration = Duration::from_millis(1500);

/// Must this not happen once the moment has passed? Letting go (a release,
/// a key up) and settings (a volume, a mute, an edit) always go through.
fn pointless_late(msg: &ClientMsg) -> bool {
    match msg {
        ClientMsg::Press { .. } | ClientMsg::System { .. } | ClientMsg::FeedTap { .. } | ClientMsg::AiSteer(_) | ClientMsg::NotifAct { .. } => true,
        ClientMsg::Media(cmd) => !matches!(cmd, MediaCmd::Like(_)),
        ClientMsg::Input(i) => !matches!(i, InputMsg::Key { down: false, .. } | InputMsg::Button { down: false, .. }),
        _ => false,
    }
}

/// The code and PC-key fingerprint to show for a pairing, from what the
/// handshake saw (empty if it saw nothing).
fn pairing_shown(seen: Option<(secure::Key, u32)>) -> (String, String) {
    seen.map(|(k, c)| (secure::format_sas(c), secure::fingerprint(&k))).unwrap_or_default()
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

    #[test]
    fn magic_packets() {
        let p = magic_packet("aa:bb:cc:00:11:22").unwrap();
        assert_eq!((p.len(), &p[..8]), (102, &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xaa, 0xbb][..]));
        assert_eq!(&p[96..], [0xaa, 0xbb, 0xcc, 0, 0x11, 0x22]);
        assert!(magic_packet("nonsense").is_none() && magic_packet("aa:bb").is_none());
    }

    /// The numbers [`is_view`] goes by are the protocol's.
    #[test]
    fn view_messages_are_recognised() {
        assert!(is_view(&encode(&ServerMsg::Layout(mira_proto::Layout { form: "phone".into(), cols: 4, rows: 6, pages: vec![] }))));
        assert!(is_view(&encode(&ServerMsg::Catalog(Default::default()))));
        assert!(!is_view(&encode(&ServerMsg::Toast { text: "hi".into() })));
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

    /// A watched PC can't touch the deck, nor be told anything but answers.
    #[test]
    fn a_watched_pc_only_asks_and_tells() {
        assert!(is_watched(&ServerMsg::AgentAsks(vec![])));
        assert!(!is_watched(&ServerMsg::ShowPage { page: "x".into() }));
        assert!(!is_watched(&ServerMsg::Ring { on: true }));
        assert!(!is_watched(&ServerMsg::Clipboard { text: "x".into() }));
        assert!(is_answer(&ClientMsg::AgentSeen { id: "a".into() }));
        assert!(!is_answer(&ClientMsg::Press { tile: "a".into() }));
        assert!(!watch_send(vec![7; 32], r#"{"AgentSeen":{"id":"a"}}"#.into()), "not watched");
    }

    /// Pairing with an internet address fails at once, without dialling.
    #[tokio::test]
    async fn legacy_code_pairing_is_gone() {
        let (private, public) = generate_identity();
        let e = pair("192.168.1.2".into(), "123456".into(), private, public).await.unwrap_err();
        assert!(e.contains("old Mira"), "{e}");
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
            lan_via: Default::default(),
            tether: Default::default(),
            refused: Default::default(),
        };
        let t = std::time::Instant::now();
        assert!(d.lan().await.is_err());
        assert!(t.elapsed() < Duration::from_millis(200), "nothing was dialled");
        assert!(d.usb("ws://8.8.8.8:7701/link").await.is_err());
    }

    fn iface(name: &str, address: &str, prefix: u8, transport: &str) -> NetIface {
        NetIface { name: name.into(), address: address.into(), prefix, transport: transport.into() }
    }

    /// With the phone's interfaces known, a LAN address is dialled only
    /// over Wi-Fi or Ethernet: never when only mobile data (or a VPN)
    /// would carry it, and an address on the USB tether link is left to the
    /// tether path. (All in one test: the interface list is global.)
    #[test]
    fn lan_addresses_follow_the_interfaces() {
        use mira_link::nearby::Medium;
        let lan = "ws://192.168.1.5:7701/link";
        let on_tether = "ws://10.91.85.23:7701/link";
        let carrier = "ws://10.45.7.10:7701/link";
        // Nothing reported yet: as before (the URL checks still apply).
        net().lock().unwrap().ifaces = None;
        assert_eq!(lan_route(lan), Some(None));

        set_interfaces(vec![
            iface("wlan0", "192.168.1.20", 24, "wifi"),
            iface("rndis0", "10.91.85.129", 24, ""),
            iface("rmnet_data0", "10.45.7.9", 30, "cellular"),
            iface("rmnet_data1", "2a00:1::5", 64, "cellular"), // IPv6: dropped
        ]);
        let g = net().lock().unwrap().generation;
        assert_eq!(lan_route(lan), Some(Some(Medium::Wifi)));
        assert_eq!(lan_route(on_tether), None, "the tether path's");
        assert_eq!(route_of(on_tether), Some(Some(Medium::Tether)), "pairing with a PC picked there");
        assert_eq!(lan_route(carrier), None, "on the carrier's link");
        assert_eq!(lan_route("ws://[fd00::5]:7701/link"), Some(Some(Medium::Wifi)));
        assert_eq!(tether_links().len(), 1);
        // The same list again is not a change (no rescan).
        set_interfaces(vec![
            iface("wlan0", "192.168.1.20", 24, "wifi"),
            iface("rndis0", "10.91.85.129", 24, ""),
            iface("rmnet_data0", "10.45.7.9", 30, "cellular"),
        ]);
        assert_eq!(net().lock().unwrap().generation, g);

        // Mobile data only: no LAN address is dialled, saved ones included.
        set_interfaces(vec![iface("rmnet_data0", "10.45.7.9", 30, "cellular"), iface("tun0", "10.8.0.2", 24, "vpn")]);
        assert!(net().lock().unwrap().generation > g);
        assert_eq!(lan_route(lan), None);
        assert_eq!(lan_route("ws://[fd00::5]:7701/link"), None);
        assert!(tether_links().is_empty());

        // A USB-C Ethernet adapter, no Wi-Fi.
        set_interfaces(vec![iface("eth0", "192.168.1.30", 24, "ethernet")]);
        assert_eq!(lan_route(lan), Some(Some(Medium::Ethernet)));
        net().lock().unwrap().ifaces = None;
    }

    #[test]
    fn ipv4_of_link_urls() {
        assert_eq!(url_ipv4("ws://10.91.85.23:7701/link"), Some("10.91.85.23".parse().unwrap()));
        assert_eq!(url_ipv4("ws://10.91.85.23/link"), Some("10.91.85.23".parse().unwrap()));
        assert_eq!(url_ipv4("ws://[fd00::1]:7701/link"), None);
        assert_eq!(url_ipv4("unix:@mira-usb"), None);
        assert_eq!(url_ipv4("ws://desk.local:7701/link"), None);
    }

    fn dialer(pc_key: Option<secure::Key>, blocked: bool) -> Dialer {
        let (private, public) = generate_identity();
        Dialer {
            identity: identity_of(&private, &public),
            pc_key: Arc::new(Mutex::new(pc_key)),
            lan: Default::default(),
            pair_url: None,
            seen: Arc::new(Mutex::new(None)),
            pairing_blocked: Arc::new(std::sync::atomic::AtomicBool::new(blocked)),
            lan_via: Default::default(),
            tether: Default::default(),
            refused: Default::default(),
        }
    }

    /// Two ends of an in-memory transport.
    fn pipe() -> (secure::MsgPath, secure::MsgPath) {
        let (a_tx, b_rx) = mpsc::channel(64);
        let (b_tx, a_rx) = mpsc::channel(64);
        (secure::MsgPath { tx: a_tx, rx: a_rx }, secure::MsgPath { tx: b_tx, rx: b_rx })
    }

    /// Whatever answers on the other end: a "PC" (or an app pretending to
    /// be one) that trusts nobody and takes any pairing.
    fn fake_pc(io: secure::MsgPath) -> secure::Key {
        let id = secure::Identity::generate();
        let key = id.public;
        let policy = secure::ServerPolicy {
            identity: id,
            local: false,
            trusted: Arc::new(|_| false),
        };
        tokio::spawn(async move {
            let _ = secure::server(io, &policy, 64).await;
        });
        key
    }

    fn config(pair_url: Option<&str>) -> ClientConfig {
        ClientConfig {
            usb_url: "unix:@mira-usb|ws://127.0.0.1:7701/link".into(),
            lan_urls: vec![],
            device_name: "phone".into(),
            platform: "android".into(),
            app_version: "0".into(),
            screen_w: 1,
            screen_h: 1,
            form: "phone".into(),
            device_private: vec![],
            device_public: vec![],
            pc_key: Some(vec![7; 32]),
            pair_url: pair_url.map(String::from),
        }
    }

    /// Pairing is off when the link starts: only a PC the user picked to
    /// pair with turns it on.
    #[test]
    fn pairing_waits_for_the_user() {
        assert!(blocked_at_start(&config(None)));
        assert!(!blocked_at_start(&config(Some("192.168.1.5"))));
    }

    /// Paired with a PC: whoever else answers (another PC, or an app on
    /// the phone) fails Noise IK, and the phone doesn't pair with it
    /// instead unless the user asked.
    #[tokio::test]
    async fn a_paired_phone_never_pairs_by_itself() {
        let d = dialer(Some(secure::Identity::generate().public), true);
        let (io, pc) = pipe();
        fake_pc(pc);
        assert!(d.secure("unix:@mira-usb", io, d.may_pair()).await.is_err());
        assert!(d.seen.lock().unwrap().is_none(), "no pairing handshake");
    }

    /// adb reverse on loopback (Windows' USB link) pairs like the
    /// accessory: only once the user asked, never by itself.
    #[tokio::test]
    async fn loopback_pairs_only_when_asked() {
        for url in ["ws://127.0.0.1:7701/link", "unix:@mira-usb"] {
            // Not asked: nothing, paired with a PC or not.
            for pinned in [None, Some(secure::Identity::generate().public)] {
                let d = dialer(pinned, true);
                let (io, pc) = pipe();
                fake_pc(pc);
                assert!(d.secure(url, io, d.may_pair()).await.is_err(), "{url}");
                assert!(d.seen.lock().unwrap().is_none(), "{url}: no pairing handshake");
            }
            // Asked ("Pair over USB"): the code is shown.
            let d = dialer(None, false);
            let (io, pc) = pipe();
            let key = fake_pc(pc);
            assert!(d.secure(url, io, d.may_pair()).await.is_ok(), "{url}");
            let seen = *d.seen.lock().unwrap();
            assert_eq!(seen.map(|(k, _)| k), Some(key));
            // What the phone shows comes from that handshake, not the PC's say.
            let (code, fp) = pairing_shown(seen);
            assert_eq!(code.len(), 7);
            assert_eq!(fp, secure::fingerprint(&key));
        }
        assert_eq!(pairing_shown(None), (String::new(), String::new()));
    }

    /// Not paired: the tether dialler gives up at once (when not asked to
    /// wait), without probing anything. It never pairs.
    #[tokio::test]
    async fn tether_dialer_needs_a_paired_pc() {
        let d = Dialer {
            identity: identity_of(&generate_identity().0, &generate_identity().1),
            pc_key: Arc::new(Mutex::new(None)),
            lan: Default::default(),
            pair_url: None,
            seen: Arc::new(Mutex::new(None)),
            pairing_blocked: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            lan_via: Default::default(),
            tether: Default::default(),
            refused: Default::default(),
        };
        let t = std::time::Instant::now();
        assert_eq!(d.tether(false).await.err().as_deref(), Some("not paired yet"));
        assert!(t.elapsed() < Duration::from_millis(300));
    }
}
