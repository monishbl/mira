//! Pairing, the PC side: what a session gets before its device is trusted,
//! the prompt on the PC (desktop notification, admin panel, tray,
//! `mirad pair`), and the admin API for it. Device trust itself lives in
//! crate::security; the handshake in `mira_link::secure`.
//!
//! A session's peer decides what it gets ([`admit`]):
//! * a trusted key (Noise IK): everything;
//! * [`Peer::Unverified`] (Noise XX, unknown key): only the pairing exchange.
//!   It is told [`ServerMsg::PairPending`] and waits while the PC's user
//!   types the code its phone shows. Nothing else it sends is acted on, and
//!   nothing about the PC (layout, state, media, input) is sent to it;
//! * [`Peer::Local`] (plain, from loopback: apps before 1.13 over USB):
//!   only "update this app", served over the link, since an old app can't
//!   pair the new way.

use crate::security::{PairOutcome, Security};
use crate::update::Apk;
use tokio::sync::watch;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use mira_link::secure::{Peer, fingerprint};
use mira_link::{Event, Events, SessionHandle};
use mira_proto::{ClientMsg, ServerMsg, decode, encode};
use serde::Deserialize;
use std::sync::Arc;
use std::time::Duration;
use tracing::{debug, info, warn};

/// Largest message an unpaired device may send (a Hello is ~100 bytes).
const PENDING_MAX_MSG: usize = 4096;

async fn send(session: &SessionHandle, msg: ServerMsg) -> bool {
    session.send(encode(&msg)).await.is_ok()
}

/// Lets the last message out before the session closes.
async fn close_soon(session: &SessionHandle) {
    tokio::time::sleep(Duration::from_millis(300)).await;
    session.close().await;
}

/// Decides what a new session may do. Returns the peer to run it as (with
/// full capabilities), or None once the session has been handled here
/// (pairing failed, or a legacy app was offered its update) and closed.
/// `apk`: the phone app update on offer (all a legacy app may get).
pub async fn admit(
    sec: &Security,
    apk: &watch::Sender<Option<Arc<Apk>>>,
    session: &SessionHandle,
    events: &mut Events,
    peer: Peer,
) -> Option<Peer> {
    match peer {
        Peer::Device(_) => Some(peer),
        Peer::Unverified { key, sas } => pair(sec, session, events, key, sas).await.then_some(Peer::Device(key)),
        Peer::Local => {
            legacy(sec, apk, session, events).await;
            None
        }
    }
}

/// The pending-pairing phase of a session. True once the PC's user typed
/// the right code (the device is trusted now).
async fn pair(sec: &Security, session: &SessionHandle, events: &mut Events, key: [u8; 32], sas: u32) -> bool {
    // Unknown source (dropped from the list, or never noted): refuse
    // rather than guess, so the PC's prompt never mislabels where it is.
    let Some((path, addr)) = sec.source_of(&key) else {
        warn!("pairing request with no known source refused");
        send(session, ServerMsg::PairResult { ok: false, reason: "Couldn't tell where this phone connected from. Try again.".into() }).await;
        close_soon(session).await;
        return false;
    };
    let (id, mut outcome) = match sec.request_pairing(key, sas, &path, &addr) {
        Ok(x) => x,
        Err(reason) => {
            warn!(%addr, %reason, "pairing request refused");
            send(session, ServerMsg::PairResult { ok: false, reason }).await;
            close_soon(session).await;
            return false;
        }
    };
    send(
        session,
        ServerMsg::PairPending {
            host: crate::hostname(),
            os: std::env::consts::OS.into(),
            fingerprint: fingerprint(&sec.identity.public),
            path: path.clone(),
            expires_in: crate::security::REQUEST_TTL.as_secs() as u32,
        },
    )
    .await;
    notify_desktop(&path);
    let deadline = tokio::time::sleep(crate::security::REQUEST_TTL + Duration::from_secs(1));
    tokio::pin!(deadline);
    let result = loop {
        tokio::select! {
            ev = events.recv() => match ev {
                // Only a Hello or a cancel matters here: anything big is
                // dropped before it's even decoded.
                Some(Event::Message(b)) if b.len() > PENDING_MAX_MSG => {}
                Some(Event::Message(b)) => match decode::<ClientMsg>(&b) {
                    Ok(ClientMsg::Hello { device_name, .. }) => sec.name_request(id, &device_name),
                    Ok(ClientMsg::PairCancel) => {
                        sec.reject_pairing(id, "Cancelled on the phone");
                        break Err("Cancelled".to_string());
                    }
                    // Anything else waits for trust: dropped, not queued.
                    Ok(other) => debug!(?other, "ignored from an unpaired device"),
                    Err(_) => {}
                },
                Some(Event::Closed(_)) | None => {
                    sec.reject_pairing(id, "The phone went away");
                    return false;
                }
                // Media from an unpaired device goes nowhere.
                Some(_) => {}
            },
            r = outcome.changed() => {
                let o = if r.is_ok() { outcome.borrow_and_update().clone() } else { None };
                match o {
                    Some(PairOutcome::Accepted) => break Ok(()),
                    Some(PairOutcome::Rejected(r)) => break Err(r),
                    None => break Err("The pairing request ended".into()),
                }
            }
            _ = &mut deadline => {
                sec.reject_pairing(id, "timed out");
                break Err("The pairing request timed out".into());
            }
        }
    };
    match result {
        Ok(()) => {
            info!(%addr, "device paired");
            send(session, ServerMsg::PairResult { ok: true, reason: String::new() }).await;
            true
        }
        Err(reason) => {
            info!(%addr, %reason, "pairing failed");
            send(session, ServerMsg::PairResult { ok: false, reason }).await;
            close_soon(session).await;
            false
        }
    }
}

/// An app from before 1.13 over USB (plain loopback): it can't pair the
/// new way and isn't authenticated, so all it gets is the Welcome it needs,
/// a note to update, and the update itself when one is on offer.
async fn legacy(sec: &Security, apk: &watch::Sender<Option<Arc<Apk>>>, session: &SessionHandle, events: &mut Events) {
    const UPDATE: &str = "Update Mira on this phone: this PC now pairs phones with a code (Admin → Update phones, or install the new app)";
    while let Some(ev) = events.recv().await {
        let Event::Message(b) = ev else {
            if matches!(ev, Event::Closed(_)) {
                return;
            }
            continue;
        };
        match decode::<ClientMsg>(&b) {
            Ok(ClientMsg::Hello { device_name, app_version, .. }) => {
                info!(device_name, app_version, "older app over USB: offered the update only");
                send(
                    session,
                    ServerMsg::Welcome {
                        daemon_version: env!("CARGO_PKG_VERSION").into(),
                        host: crate::hostname(),
                        os: std::env::consts::OS.into(),
                        lan_urls: vec![],
                        pubkey: sec.identity.public.to_vec(),
                    },
                )
                .await;
                send(session, ServerMsg::Toast { text: UPDATE.into() }).await;
                let offer = apk.borrow().clone();
                if let Some(a) = offer {
                    send(
                        session,
                        ServerMsg::AppUpdate {
                            version: a.version.clone(),
                            size: a.bytes.len() as u64,
                            sha256: a.sha256.clone(),
                        },
                    )
                    .await;
                }
            }
            Ok(ClientMsg::ApkChunk { offset }) => {
                let offer = apk.borrow().clone();
                if let Some(a) = offer {
                    let total = a.bytes.len() as u64;
                    let start = offset.min(total) as usize;
                    let end = (start + crate::update::APK_CHUNK).min(a.bytes.len());
                    send(
                        session,
                        ServerMsg::ApkChunk {
                            offset: start as u64,
                            total,
                            bytes: a.bytes[start..end].to_vec(),
                        },
                    )
                    .await;
                }
            }
            Ok(ClientMsg::RegisterDevice { .. }) => {
                warn!("device registration over plain USB refused (pairing needs the code now)");
            }
            _ => {}
        }
    }
}

// ---- the prompt on the PC -----------------------------------------------------------

const NOTE_TITLE: &str = "Mira: a phone wants to pair";
const NOTE_BODY: &str = "Enter the code shown on the phone in Mira (tray → Pair a phone…, or Admin → Devices).";

/// A desktop notification. Fixed text only: nothing the phone sent ends up
/// in a command line or markup.
fn notify_desktop(path: &str) {
    let body = format!("{NOTE_BODY} ({})", if path == "usb" { "USB" } else { "Wi-Fi" });
    tokio::spawn(async move {
        if let Err(e) = notify_impl(&body).await {
            debug!(%e, "pairing notification not shown");
        }
    });
}

#[cfg(target_os = "linux")]
async fn notify_impl(body: &str) -> anyhow::Result<()> {
    use std::collections::HashMap;
    let conn = zbus::Connection::session().await?;
    let hints: HashMap<&str, zbus::zvariant::Value> = HashMap::from([("urgency", zbus::zvariant::Value::U8(2))]);
    conn.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "Notify",
        &("Mira", 0u32, "smartphone", NOTE_TITLE, body, Vec::<&str>::new(), hints, 120_000i32),
    )
    .await?;
    Ok(())
}

#[cfg(target_os = "macos")]
async fn notify_impl(body: &str) -> anyhow::Result<()> {
    // Fixed strings (no quotes in them), so no AppleScript injection.
    let script = format!("display notification \"{body}\" with title \"{NOTE_TITLE}\"");
    tokio::process::Command::new("osascript").args(["-e", &script]).status().await?;
    Ok(())
}

#[cfg(windows)]
async fn notify_impl(body: &str) -> anyhow::Result<()> {
    // A toast through PowerShell's own app id; fixed text, passed through
    // the environment rather than spliced into the script.
    const PS: &str = r#"
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null
$t = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02)
$x = $t.GetElementsByTagName('text')
$x.Item(0).AppendChild($t.CreateTextNode($env:MIRA_NOTE_TITLE)) > $null
$x.Item(1).AppendChild($t.CreateTextNode($env:MIRA_NOTE_BODY)) > $null
$id = '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe'
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($id).Show([Windows.UI.Notifications.ToastNotification]::new($t))
"#;
    let mut c = tokio::process::Command::new("powershell.exe");
    c.args(["-NoProfile", "-NonInteractive", "-Command", PS])
        .env("MIRA_NOTE_TITLE", NOTE_TITLE)
        .env("MIRA_NOTE_BODY", body)
        .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    c.status().await?;
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
async fn notify_impl(_body: &str) -> anyhow::Result<()> {
    Ok(())
}

// ---- admin API ------------------------------------------------------------------------

type St = State<Arc<crate::AppState>>;

/// `/api/pair/*`: the pending requests, typing a code, declining one, and
/// the discovery switch.
pub fn router() -> Router<Arc<crate::AppState>> {
    Router::new()
        .route("/api/pair", get(state))
        .route("/api/pair/confirm", post(confirm))
        .route("/api/pair/reject", post(reject))
        .route("/api/pair/discovery", post(set_discovery))
}

async fn state(State(st): St) -> Json<serde_json::Value> {
    let sec = &st.hub.security;
    let devices: serde_json::Map<String, serde_json::Value> = sec
        .devices()
        .into_iter()
        .filter_map(|d| {
            let k = crate::security::unhex(&d.key)?;
            Some((d.key, fingerprint(&k).into()))
        })
        .collect();
    Json(serde_json::json!({
        "requests": sec.pair_requests(),
        "fingerprint": fingerprint(&sec.identity.public),
        "discovery": st.hub.config.borrow().discovery,
        "device_fingerprints": devices,
    }))
}

#[derive(Deserialize)]
struct Confirm {
    #[serde(default)]
    id: Option<u64>,
    code: String,
}

fn bad(status: StatusCode, msg: impl ToString) -> Response {
    (status, Json(serde_json::json!({ "error": msg.to_string() }))).into_response()
}

async fn confirm(State(st): St, Json(c): Json<Confirm>) -> Response {
    match st.hub.security.confirm_pairing(c.id, &c.code) {
        Ok(name) => Json(serde_json::json!({ "ok": true, "name": name })).into_response(),
        Err(e @ crate::security::ConfirmError::NoRequest) => bad(StatusCode::NOT_FOUND, e),
        Err(e) => bad(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct Reject {
    id: u64,
}

async fn reject(State(st): St, Json(r): Json<Reject>) -> Response {
    if st.hub.security.reject_pairing(r.id, "Declined on the PC") {
        Json(serde_json::json!({ "ok": true })).into_response()
    } else {
        bad(StatusCode::NOT_FOUND, "no such request")
    }
}

#[derive(Deserialize)]
struct Toggle {
    on: bool,
}

async fn set_discovery(State(st): St, Json(t): Json<Toggle>) -> Response {
    let res = st.hub.update_config(|c| {
        let changed = c.discovery != t.on;
        c.discovery = t.on;
        changed
    });
    match res {
        Ok(()) => Json(serde_json::json!({ "ok": true, "discovery": t.on })).into_response(),
        Err(e) => bad(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

// ---- CLI ------------------------------------------------------------------------------

/// One request to the running daemon's admin API (loopback, no Origin:
/// allowed by the admin API's browser checks).
pub(crate) fn http(admin: std::net::SocketAddr, method: &str, path: &str, body: Option<&str>) -> anyhow::Result<(u16, serde_json::Value)> {
    use anyhow::Context;
    use std::io::{Read, Write};
    let token = crate::auth::read().context("can't read Mira's admin token (start mirad once as this user)")?;
    let nonce = crate::auth::nonce();
    let mut s = std::net::TcpStream::connect_timeout(&admin, Duration::from_secs(2)).context("is mirad running?")?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let body = body.unwrap_or("");
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: {admin}\r\n{}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        crate::auth::headers(&token, &nonce),
        body.len()
    )?;
    let mut reply = String::new();
    let _ = s.read_to_string(&mut reply);
    let head = reply.split("\r\n\r\n").next().unwrap_or_default();
    if !crate::auth::proven(head, &token, &nonce) {
        anyhow::bail!("the program answering on {admin} isn't this user's mirad");
    }
    let status = reply.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let text = reply.split("\r\n\r\n").nth(1).unwrap_or_default();
    // Chunked bodies: take the JSON between the size lines.
    let json = text.find(['{', '[']).map(|i| &text[i..]).unwrap_or("");
    let json = json.rfind(['}', ']']).map(|j| &json[..=j]).unwrap_or("");
    Ok((status, serde_json::from_str(json).unwrap_or(serde_json::Value::Null)))
}

fn err_of(v: &serde_json::Value) -> String {
    v["error"].as_str().unwrap_or("failed").to_string()
}

/// `mirad pair [code]`: lists waiting phones, or types the code one shows.
pub fn cli_pair(admin: std::net::SocketAddr, code: Option<&str>, id: Option<u64>) -> anyhow::Result<()> {
    let Some(code) = code else {
        let (_, v) = http(admin, "GET", "/api/pair", None)?;
        println!("this PC's key fingerprint: {}", v["fingerprint"].as_str().unwrap_or("?"));
        let reqs = v["requests"].as_array().cloned().unwrap_or_default();
        if reqs.is_empty() {
            println!("no phone is waiting to pair (start pairing on the phone)");
        }
        for r in reqs {
            println!(
                "#{} {} over {} ({}), key {}, {} s left — run `mirad pair <code>`",
                r["id"], r["name"].as_str().unwrap_or("?"), r["path"].as_str().unwrap_or("?"),
                r["addr"].as_str().unwrap_or("?"), r["fingerprint"].as_str().unwrap_or("?"), r["expires_in"]
            );
        }
        return Ok(());
    };
    let body = serde_json::json!({ "id": id, "code": code }).to_string();
    let (status, v) = http(admin, "POST", "/api/pair/confirm", Some(&body))?;
    if status == 200 {
        println!("paired: {}", v["name"].as_str().unwrap_or("phone"));
        Ok(())
    } else {
        anyhow::bail!("{}", err_of(&v))
    }
}

/// `mirad devices [list | revoke <key prefix or name>]`.
pub fn cli_devices(admin: std::net::SocketAddr, revoke: Option<&str>) -> anyhow::Result<()> {
    let (status, v) = http(admin, "GET", "/api/devices", None)?;
    if status != 200 {
        anyhow::bail!("{}", err_of(&v));
    }
    let list = v["devices"].as_array().cloned().unwrap_or_default();
    let Some(which) = revoke else {
        if list.is_empty() {
            println!("no paired devices");
        }
        for d in &list {
            let key = d["key"].as_str().unwrap_or_default();
            let fp = crate::security::unhex(key).map(|k| fingerprint(&k)).unwrap_or_default();
            println!(
                "{}  {}  fingerprint {}  last seen {}",
                &key[..key.len().min(12)],
                d["name"].as_str().unwrap_or("?"),
                fp,
                seen(d["last_seen"].as_u64().unwrap_or(0))
            );
        }
        return Ok(());
    };
    let hits: Vec<&serde_json::Value> = list
        .iter()
        .filter(|d| {
            let key = d["key"].as_str().unwrap_or_default();
            (which.len() >= 6 && key.starts_with(which)) || d["name"].as_str() == Some(which)
        })
        .collect();
    let [d] = hits[..] else {
        anyhow::bail!(
            "{} devices match `{which}` (give at least 6 characters of the key, or the exact name)",
            hits.len()
        );
    };
    let key = d["key"].as_str().unwrap_or_default();
    let (status, v) = http(admin, "DELETE", &format!("/api/devices/{key}"), None)?;
    if status != 200 {
        anyhow::bail!("{}", err_of(&v));
    }
    println!("revoked {} (its sessions are closed)", d["name"].as_str().unwrap_or("device"));
    Ok(())
}

fn seen(t: u64) -> String {
    if t == 0 {
        return "never".into();
    }
    let ago = crate::unix_now().saturating_sub(t);
    match ago {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", ago / 60),
        3600..86400 => format!("{} h ago", ago / 3600),
        _ => format!("{} days ago", ago / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mira_link::{LinkConfig, LinkCutter, PathKind, Server, connect, memory_pair};
    use mira_proto::InputMsg;

    struct Rig {
        sec: Arc<Security>,
        dir: std::path::PathBuf,
        phone: SessionHandle,
        phone_ev: Events,
        admitted: tokio::task::JoinHandle<Option<Peer>>,
        _cut: LinkCutter,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// A PC session whose path's handshake gave `peer`, run through
    /// [`admit`], and the phone's end of it.
    async fn rig(name: &str, peer: impl FnOnce(&Security) -> Peer) -> Rig {
        let dir = std::env::temp_dir().join(format!("mira-pairing-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sec = Arc::new(Security::load(&dir).unwrap());
        let peer = peer(&sec);
        let cfg = LinkConfig::fast();
        let (server, mut incoming) = Server::new(cfg.clone());
        let (c, s, cut) = memory_pair(cfg.path_queue);
        tokio::spawn(async move { server.accept(s, peer).await });
        let (phone, phone_ev, _) = connect(c, PathKind::Usb, cfg).await.unwrap();
        let acc = incoming.recv().await.unwrap();
        let s2 = sec.clone();
        let apk = watch::Sender::new(None);
        let admitted = tokio::spawn(async move {
            let mut ev = acc.events;
            let got = admit(&s2, &apk, &acc.session, &mut ev, acc.peer).await;
            // Like session::run, keep the session going a moment after.
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                drop((acc.session, ev));
            });
            got
        });
        Rig { sec, dir, phone, phone_ev, admitted, _cut: cut }
    }

    async fn say(r: &Rig, m: ClientMsg) {
        r.phone.send(encode(&m)).await.unwrap();
    }

    /// The next message the phone gets within `ms` (None: nothing).
    async fn heard(r: &mut Rig, ms: u64) -> Option<ServerMsg> {
        tokio::time::timeout(Duration::from_millis(ms), async {
            loop {
                match r.phone_ev.recv().await? {
                    Event::Message(b) => return decode::<ServerMsg>(&b).ok(),
                    Event::Closed(_) => return None,
                    _ => {}
                }
            }
        })
        .await
        .ok()
        .flatten()
    }

    fn hello(name: &str) -> ClientMsg {
        ClientMsg::Hello {
            device_name: name.into(),
            platform: "android".into(),
            app_version: "1.13.0".into(),
            screen: (1, 1),
            form: "phone".into(),
        }
    }

    const PHONE: [u8; 32] = [7u8; 32];

    /// An unknown device (over USB, or a PC found on the LAN: it's the
    /// same handshake) is told to show its code and gets nothing else:
    /// taps, typing, system commands and media requests are dropped and no
    /// state is sent, until the PC's user types the code.
    #[tokio::test]
    async fn pending_session_has_no_capabilities_until_the_code() {
        let mut r = rig("pending", |s| {
            s.note_source(PHONE, "wifi", "192.168.1.20");
            Peer::Unverified { key: PHONE, sas: 4321 }
        })
        .await;
        let Some(ServerMsg::PairPending { path, fingerprint: fp, .. }) = heard(&mut r, 2000).await else {
            panic!("expected PairPending");
        };
        assert_eq!(path, "wifi");
        assert_eq!(fp, fingerprint(&r.sec.identity.public));
        say(&r, hello("Pixel")).await;
        say(&r, ClientMsg::Press { tile: "lock".into() }).await;
        say(&r, ClientMsg::Input(InputMsg::Text("secret".into()))).await;
        say(&r, ClientMsg::System { cmd: mira_proto::SystemCmd::Lock }).await;
        say(&r, ClientMsg::MediaOpen { stream: 1, kind: mira_proto::MediaKind::Mic { rate: 48000, channels: 1 } }).await;
        say(&r, ClientMsg::ApkChunk { offset: 0 }).await;
        assert!(heard(&mut r, 300).await.is_none(), "nothing reaches an unpaired device");
        assert!(!r.admitted.is_finished());
        let req = r.sec.pair_requests()[0].clone();
        assert_eq!((req.name.as_str(), req.addr.as_str()), ("Pixel", "192.168.1.20"));
        assert!(!r.sec.is_trusted(&PHONE));

        assert!(r.sec.confirm_pairing(None, "1234").is_err());
        assert!(heard(&mut r, 200).await.is_none());
        r.sec.confirm_pairing(Some(req.id), "004 321").unwrap();
        assert_eq!(heard(&mut r, 2000).await, Some(ServerMsg::PairResult { ok: true, reason: String::new() }));
        assert_eq!((&mut r.admitted).await.unwrap(), Some(Peer::Device(PHONE)));
        assert!(r.sec.is_trusted(&PHONE));
    }

    #[tokio::test]
    async fn three_wrong_codes_end_the_session() {
        let mut r = rig("wrong", |s| {
            s.note_source(PHONE, "usb", "USB");
            Peer::Unverified { key: PHONE, sas: 1 }
        })
        .await;
        assert!(matches!(heard(&mut r, 2000).await, Some(ServerMsg::PairPending { .. })));
        for _ in 0..3 {
            let _ = r.sec.confirm_pairing(None, "999999");
        }
        assert!(matches!(heard(&mut r, 2000).await, Some(ServerMsg::PairResult { ok: false, .. })));
        assert_eq!((&mut r.admitted).await.unwrap(), None);
        assert!(!r.sec.is_trusted(&PHONE));
    }

    #[tokio::test]
    async fn the_phone_can_cancel() {
        let mut r = rig("cancel", |s| {
            s.note_source(PHONE, "usb", "USB");
            Peer::Unverified { key: PHONE, sas: 1 }
        })
        .await;
        assert!(matches!(heard(&mut r, 2000).await, Some(ServerMsg::PairPending { .. })));
        say(&r, ClientMsg::PairCancel).await;
        assert!(matches!(heard(&mut r, 2000).await, Some(ServerMsg::PairResult { ok: false, .. })));
        assert_eq!((&mut r.admitted).await.unwrap(), None);
        assert!(r.sec.pair_requests().is_empty());
    }

    /// A pairing request whose source wasn't noted is refused, not
    /// shown as "USB".
    #[tokio::test]
    async fn unknown_source_is_refused() {
        let mut r = rig("nosource", |_| Peer::Unverified { key: PHONE, sas: 1 }).await;
        assert!(matches!(heard(&mut r, 2000).await, Some(ServerMsg::PairResult { ok: false, .. })));
        assert_eq!((&mut r.admitted).await.unwrap(), None);
        assert!(r.sec.pair_requests().is_empty());
    }

    /// Plugging in an old app over USB (plain loopback) no longer trusts
    /// it: it gets a Welcome, a note to update and nothing else, and its
    /// key registration is refused.
    #[tokio::test]
    async fn usb_no_longer_auto_trusts() {
        let mut r = rig("legacy", |_| Peer::Local).await;
        say(&r, hello("Old phone")).await;
        assert!(matches!(heard(&mut r, 2000).await, Some(ServerMsg::Welcome { .. })));
        assert!(matches!(heard(&mut r, 2000).await, Some(ServerMsg::Toast { .. })));
        say(&r, ClientMsg::RegisterDevice { pubkey: PHONE.to_vec(), name: "Old phone".into() }).await;
        say(&r, ClientMsg::Press { tile: "lock".into() }).await;
        assert!(heard(&mut r, 300).await.is_none());
        assert!(!r.sec.is_trusted(&PHONE));
        assert!(r.sec.devices().is_empty());
        assert!(!r.admitted.is_finished(), "never gets a full session");
    }

    /// Devices trusted before (Noise IK) go straight through.
    #[tokio::test]
    async fn trusted_devices_are_unaffected() {
        let mut r = rig("trusted", |s| {
            s.trust(&PHONE, "Pixel");
            Peer::Device(PHONE)
        })
        .await;
        let got = tokio::time::timeout(Duration::from_secs(2), &mut r.admitted).await.unwrap().unwrap();
        assert_eq!(got, Some(Peer::Device(PHONE)));
        assert!(r.sec.pair_requests().is_empty());
    }

    /// A phone that lost this PC's key (reinstalled, or a changed key)
    /// confirms a code again, even though the PC still knows the phone.
    #[tokio::test]
    async fn a_phone_that_forgot_the_pc_pairs_again() {
        let mut r = rig("forgot", |s| {
            s.trust(&PHONE, "Pixel");
            s.note_source(PHONE, "usb", "USB");
            Peer::Unverified { key: PHONE, sas: 5 }
        })
        .await;
        assert!(matches!(heard(&mut r, 2000).await, Some(ServerMsg::PairPending { .. })));
        assert!(!r.admitted.is_finished());
        r.sec.confirm_pairing(None, "000005").unwrap();
        assert_eq!((&mut r.admitted).await.unwrap(), Some(Peer::Device(PHONE)));
        assert_eq!(r.sec.devices().len(), 1, "still one entry");
    }
}
