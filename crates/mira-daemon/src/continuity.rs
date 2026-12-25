//! Phone Continuity for the PC's desktop: the paired phone's
//! notifications (calls and texts among them), its clipboard both ways,
//! whether it's linked, and whether it's near enough to count as "the
//! user is here" (for a desktop's lock screen).
//!
//! The desktop (Tessera, or any local program) reads it all from the admin
//! API under `/v1/` with the admin token: `GET /v1/state`, `GET /v1/events`
//! (Server-Sent Events), `GET /v1/notifications`, `POST
//! /v1/notifications/{id}/dismiss`, `POST /v1/notifications/{id}/action`,
//! `POST /v1/clipboard`, `GET /v1/trust`, `GET`/`PUT /v1/settings`.
//! Shapes and the token's place: docs/DESKTOP-API.md.
//!
//! * Only trusted sessions (`Peer::Device`: Noise IK with a paired key)
//!   are registered here; an update-only or pending session never is.
//! * Phone notifications are opt-in on the phone and filtered there per
//!   app; here they are capped (sizes, 100 per phone) and rate-limited
//!   again, and dropped when the phone's link goes.
//! * PC -> phone clipboard (`files.clipboard_to_phone`, off by default):
//!   the platform's clipboard watch (password managers' copies skipped),
//!   only while the setting is on and a phone is linked; never the text
//!   that just came from the phone; only to a live session, never queued.
//! * Notification buttons (Answer / Decline, Reply…): only ones the phone
//!   forwarded with that notification, rate-limited per phone; the phone
//!   checks again that it's still showing with that button before firing.

use crate::config::Config;
use crate::security::{Security, hex};
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{StatusCode, header};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use mira_link::secure::Key;
use mira_link::{PathKind, SessionHandle, SessionId};
use mira_proto::{ContinuityCaps, PhoneNotif, PhoneNotifAction, PhoneNotification, ServerMsg, encode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, watch};
use tokio::time::Instant;
use tracing::{debug, info};

/// `/v1/trust` counts the phone as here only if an authenticated frame
/// came from it this recently. The link pings every second on the path in
/// use (every 10 s on a standby one), so a live phone is well inside it.
pub const TRUST_FRESH: Duration = Duration::from_secs(15);
/// How long `/v1/trust` waits for a session's figures (else: not trusted).
const STATS_WAIT: Duration = Duration::from_millis(250);
/// Notifications kept per phone (the oldest go first).
const MAX_HELD: usize = 100;
/// Posted notifications per phone: a burst of this many, then
/// [`POST_PER_SEC`] (a group chat waking up, not a flood).
const POST_BURST: f64 = 20.0;
const POST_PER_SEC: f64 = 2.0;
/// Clipboard texts PC -> phone: longer copies aren't sent (the platform's
/// watch cuts at 16 KiB, so a longer one would arrive cut).
pub const CLIP_AUTO_MAX: usize = 8 * 1024;
/// `POST /v1/clipboard`: largest text.
const CLIP_API_MAX: usize = 64 * 1024;
/// Buttons kept per notification, and their labels' length.
const MAX_ACTIONS: usize = 3;
const ACTION_TITLE_MAX: usize = 40;
/// `POST /v1/notifications/{id}/action`: longest typed answer (characters).
pub const ACTION_TEXT_MAX: usize = 1000;

/// What this PC takes from phones (said after each Welcome).
pub const CAPS: ContinuityCaps = ContinuityCaps { notifications: true, dismiss: true, clipboard: true };

/// A phone notification as the desktop sees it.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct DeskNotification {
    /// Stable, URL-safe id (16 hex digits) for this phone and key: what
    /// `/v1/notifications/{id}/dismiss` takes.
    pub id: String,
    /// The phone's device id (its key, hex; as in `/api/devices`).
    pub device: String,
    pub device_name: String,
    /// Android's own key (for reference; dismiss by `id`).
    pub key: String,
    pub package: String,
    pub app: String,
    pub title: String,
    pub text: String,
    /// Posted at, Unix milliseconds (the phone's clock).
    pub time: u64,
    /// Android's category ("call", "msg", "email"…; may be empty).
    pub category: String,
    /// The phone lets it be dismissed.
    pub clearable: bool,
    /// An incoming or ongoing call (`category == "call"`).
    pub call: bool,
    /// A text / chat message (`category == "msg"`).
    pub message: bool,
    /// Its buttons (at most 3): `POST /v1/notifications/{id}/action`.
    pub actions: Vec<DeskAction>,
}

/// One of a phone notification's buttons.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct DeskAction {
    /// What `/v1/notifications/{id}/action` takes (the phone's number for
    /// it, not its place in this list).
    pub index: u8,
    /// Its label, plain text (≤ 40 characters).
    pub title: String,
    /// It takes typed text ("Reply"): send `text` with it.
    pub input: bool,
}

/// A linked phone (one live, trusted session).
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct PhoneInfo {
    pub id: String,
    pub name: String,
    /// The path in use: "usb", "tether" (USB tethering), "lan" (Wi-Fi or
    /// Ethernet), "remote" (Tailscale); null while the link is between
    /// paths (it may come back within a minute).
    pub link: Option<String>,
    /// USB or USB tethering.
    pub wired: bool,
    /// Always true: only Noise-authenticated sessions are listed.
    pub encrypted: bool,
    /// Linked since, Unix seconds.
    pub since: u64,
    /// It can ring when asked, and is ringing now (`/v1/ring`).
    pub can_ring: bool,
    pub ringing: bool,
}

/// What `/v1/events` streams (each SSE event's name is its `type`).
#[derive(Serialize, Clone, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DeskEvent {
    /// First on every stream (and again if the stream fell behind):
    /// everything now.
    Snapshot { state: Value, notifications: Vec<DeskNotification> },
    /// A phone linked (`up`), changed path, or went (`up: false`).
    Link { up: bool, phone: PhoneInfo },
    NotificationPosted { notification: DeskNotification },
    /// `reason`: "phone" (gone on the phone), "dismissed" (from the PC),
    /// "unlinked" (the phone's link went).
    NotificationRemoved { id: String, device: String, reason: &'static str },
    /// Text that came from the phone (its share sheet / Send → Clipboard).
    Clipboard { text: String, device: String, device_name: String },
}

impl DeskEvent {
    fn name(&self) -> &'static str {
        match self {
            DeskEvent::Snapshot { .. } => "snapshot",
            DeskEvent::Link { .. } => "link",
            DeskEvent::NotificationPosted { .. } => "notification_posted",
            DeskEvent::NotificationRemoved { .. } => "notification_removed",
            DeskEvent::Clipboard { .. } => "clipboard",
        }
    }
}

struct Link {
    key: Key,
    name: String,
    session: SessionHandle,
    active: Option<PathKind>,
    since: u64,
    can_ring: bool,
    /// Asked to ring at (it stops by itself after [`RING_FOR`]).
    ringing: Option<Instant>,
}

/// The phone rings at most this long, plus a little for the way.
const RING_FOR: Duration = Duration::from_secs(65);

impl Link {
    fn info(&self) -> PhoneInfo {
        PhoneInfo {
            id: hex(&self.key),
            name: self.name.clone(),
            link: self.active.map(|k| k.to_string()),
            wired: matches!(self.active, Some(PathKind::Usb | PathKind::Tether)),
            encrypted: true,
            since: self.since,
            can_ring: self.can_ring,
            ringing: self.ringing.is_some_and(|t| t.elapsed() < RING_FOR),
        }
    }
}

/// Token bucket (posted notifications per phone).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bucket {
    tokens: f64,
    at: Instant,
}

impl Bucket {
    pub(crate) fn new(now: Instant) -> Self {
        Self { tokens: POST_BURST, at: now }
    }

    pub(crate) fn take(&mut self, now: Instant) -> bool {
        let dt = now.saturating_duration_since(self.at).as_secs_f64();
        self.at = now;
        self.tokens = (self.tokens + dt * POST_PER_SEC).min(POST_BURST);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[derive(Default)]
struct Inner {
    links: HashMap<SessionId, Link>,
    notifs: HashMap<Key, Vec<DeskNotification>>,
    buckets: HashMap<Key, Bucket>,
    /// Buttons pressed from the desktop, per phone.
    act_buckets: HashMap<Key, Bucket>,
    /// The last text a phone sent (Mira may have put it on the PC's
    /// clipboard: the watch mustn't send it back).
    from_phone: Option<String>,
    /// The last text sent to phones (no repeats).
    to_phone: Option<String>,
}

pub struct Continuity {
    security: Arc<Security>,
    config: watch::Receiver<Arc<Config>>,
    inner: Mutex<Inner>,
    events: broadcast::Sender<DeskEvent>,
    /// Phones linked right now (the clipboard watch runs only then).
    linked: watch::Sender<usize>,
    /// Saves `clipboard_to_phone` the way Admin → Files does.
    files: Arc<crate::files::Files>,
}

/// Removes the session from [`Continuity`] however it ends.
pub struct LinkGuard {
    c: Arc<Continuity>,
    id: SessionId,
}

impl Drop for LinkGuard {
    fn drop(&mut self) {
        self.c.link_down(self.id);
    }
}

impl Continuity {
    pub fn new(security: Arc<Security>, config: watch::Receiver<Arc<Config>>, files: Arc<crate::files::Files>) -> Arc<Self> {
        Arc::new(Self {
            security,
            config,
            inner: Mutex::default(),
            events: broadcast::channel(256).0,
            linked: watch::Sender::new(0),
            files,
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DeskEvent> {
        self.events.subscribe()
    }

    fn emit(&self, e: DeskEvent) {
        let _ = self.events.send(e);
    }

    fn device_name(&self, key: &Key) -> String {
        let h = hex(key);
        self.security.devices().into_iter().find(|d| d.key == h).map(|d| d.name).filter(|n| !n.is_empty()).unwrap_or_else(|| "Phone".into())
    }

    /// A trusted device's session is up (call only for `Peer::Device`).
    pub fn link_up(self: &Arc<Self>, key: Key, session: SessionHandle) -> LinkGuard {
        let id = session.id();
        let link = Link { key, name: self.device_name(&key), session, active: None, since: crate::unix_now(), can_ring: false, ringing: None };
        let info = link.info();
        let n = {
            let mut i = self.inner.lock().unwrap();
            i.links.insert(id, link);
            i.links.len()
        };
        self.linked.send_replace(n);
        info!(device = %info.name, "phone linked (continuity)");
        self.emit(DeskEvent::Link { up: true, phone: info });
        LinkGuard { c: self.clone(), id }
    }

    /// The phone told its name (Hello).
    pub fn set_name(&self, id: SessionId, name: &str) {
        let name = clip_str(name.trim(), 64);
        if name.is_empty() {
            return;
        }
        let mut i = self.inner.lock().unwrap();
        if let Some(l) = i.links.get_mut(&id) {
            l.name = name.clone();
            let key = l.key;
            for n in i.notifs.get_mut(&key).into_iter().flatten() {
                n.device_name = name.clone();
            }
        }
    }

    /// The session's path in use changed (None: between paths).
    pub fn set_path(&self, id: SessionId, active: Option<PathKind>) {
        let info = {
            let mut i = self.inner.lock().unwrap();
            let Some(l) = i.links.get_mut(&id) else { return };
            if l.active == active {
                return;
            }
            l.active = active;
            l.info()
        };
        self.emit(DeskEvent::Link { up: true, phone: info });
    }

    fn link_down(&self, id: SessionId) {
        let (info, gone, n) = {
            let mut i = self.inner.lock().unwrap();
            let Some(l) = i.links.remove(&id) else { return };
            let mut info = l.info();
            info.link = None;
            info.wired = false;
            info.ringing = false;
            // Its notifications go with its last session (a resumed path
            // keeps the same session, so a Wi-Fi blip doesn't clear them).
            let still = i.links.values().any(|o| o.key == l.key);
            let gone = if still { Vec::new() } else { i.notifs.remove(&l.key).unwrap_or_default() };
            (info, gone, i.links.len())
        };
        self.linked.send_replace(n);
        info!(device = %info.name, "phone unlinked (continuity)");
        for g in gone {
            self.emit(DeskEvent::NotificationRemoved { id: g.id, device: g.device, reason: "unlinked" });
        }
        self.emit(DeskEvent::Link { up: false, phone: info });
    }

    /// Is this desktop notification one of a phone's own, shown here by a
    /// client of this API ("Chat on Alex's phone")? It isn't sent back.
    pub fn is_phones(&self, n: &mira_proto::PcNotification) -> bool {
        let i = self.inner.lock().unwrap();
        i.links.values().any(|l| {
            let of = |app: &str| app.strip_suffix(l.name.trim()).and_then(|a| a.strip_suffix(" on ")).is_some_and(|a| !a.is_empty());
            !l.name.trim().is_empty() && of(&n.app)
        }) || i.notifs.values().flatten().any(|p| p.app == n.app && p.title == n.title && !p.title.is_empty() && p.text == n.body)
    }

    fn change_link(&self, id: SessionId, f: impl FnOnce(&mut Link)) {
        let info = {
            let mut i = self.inner.lock().unwrap();
            let Some(l) = i.links.get_mut(&id) else { return };
            let before = l.info();
            f(l);
            let after = l.info();
            if before == after {
                return;
            }
            after
        };
        self.emit(DeskEvent::Link { up: true, phone: info });
    }

    pub fn set_caps(&self, id: SessionId, caps: mira_proto::PhoneCaps) {
        self.change_link(id, |l| l.can_ring = caps.ring);
    }

    pub fn ring_ended(&self, id: SessionId) {
        self.change_link(id, |l| l.ringing = None);
    }

    /// The linked phone with this device id.
    pub fn phone(&self, device: &str) -> Option<PhoneInfo> {
        let i = self.inner.lock().unwrap();
        i.links.values().filter(|l| hex(&l.key) == device).max_by_key(|l| (l.can_ring, l.since)).map(Link::info)
    }

    /// Would a phone lose the PC with the PC's Wi-Fi? Yes too when it isn't
    /// known how one of the `phones` connected is linked.
    pub fn on_wifi(&self, phones: usize) -> bool {
        let i = self.inner.lock().unwrap();
        i.links.is_empty() || i.links.len() < phones || i.links.values().any(|l| !l.info().wired)
    }

    pub fn ringing(&self) -> bool {
        self.inner.lock().unwrap().links.values().any(|l| l.info().ringing)
    }

    /// Find my phone: rings (or quiets) the phone with this device id, or
    /// every linked one. Ok: how many were asked.
    pub async fn ring(&self, device: Option<&str>, on: bool) -> Result<usize, &'static str> {
        let to: Vec<(SessionId, SessionHandle)> = {
            let i = self.inner.lock().unwrap();
            let linked: Vec<&Link> =
                i.links.values().filter(|l| l.active.is_some() && device.is_none_or(|d| d == hex(&l.key)) && self.security.is_trusted(&l.key)).collect();
            if linked.is_empty() {
                return Err("No phone is connected. Mira can only ring one that is, over Wi-Fi or USB.");
            }
            linked.iter().filter(|l| l.can_ring).map(|l| (l.session.id(), l.session.clone())).collect()
        };
        if to.is_empty() {
            return Err("The connected phone can't ring yet: open this PC in Mira on the phone, or update Mira there.");
        }
        let mut n = 0;
        for (id, s) in to {
            if s.send(encode(&ServerMsg::Ring { on })).await.is_ok() {
                n += 1;
                self.change_link(id, |l| l.ringing = on.then(Instant::now));
            }
        }
        if n == 0 { Err("The phone's link just ended.") } else { Ok(n) }
    }

    /// A notification message from a trusted device's session.
    pub fn on_phone(&self, key: Key, m: PhoneNotif) {
        self.on_phone_at(key, m, Instant::now());
    }

    fn on_phone_at(&self, key: Key, m: PhoneNotif, now: Instant) {
        let mut out = Vec::new();
        {
            let mut i = self.inner.lock().unwrap();
            let name = i.links.values().find(|l| l.key == key).map(|l| l.name.clone()).unwrap_or_else(|| self.device_name(&key));
            match m {
                PhoneNotif::Posted(n) => {
                    if !i.buckets.entry(key).or_insert_with(|| Bucket::new(now)).take(now) {
                        debug!("phone notification dropped (rate limit)");
                        return;
                    }
                    let Some(d) = desk(&key, &name, n) else { return };
                    let list = i.notifs.entry(key).or_default();
                    if let Some(p) = list.iter().position(|x| x.id == d.id) {
                        if list[p] == d {
                            return; // re-posted unchanged
                        }
                        list.remove(p);
                    }
                    list.push(d.clone());
                    if list.len() > MAX_HELD {
                        let old = list.remove(0);
                        out.push(DeskEvent::NotificationRemoved { id: old.id, device: old.device, reason: "phone" });
                    }
                    out.push(DeskEvent::NotificationPosted { notification: d });
                }
                PhoneNotif::Removed { key: k } => {
                    let id = id_of(&key, &k);
                    let list = i.notifs.entry(key).or_default();
                    if let Some(p) = list.iter().position(|x| x.id == id) {
                        let old = list.remove(p);
                        out.push(DeskEvent::NotificationRemoved { id: old.id, device: old.device, reason: "phone" });
                    }
                }
                PhoneNotif::Active(all) => {
                    if !i.buckets.entry(key).or_insert_with(|| Bucket::new(now)).take(now) {
                        debug!("phone notification list dropped (rate limit)");
                        return;
                    }
                    let mut new: Vec<DeskNotification> = Vec::new();
                    for d in all.into_iter().filter_map(|n| desk(&key, &name, n)) {
                        if let Some(p) = new.iter().position(|x| x.id == d.id) {
                            new.remove(p);
                        }
                        new.push(d);
                    }
                    if new.len() > MAX_HELD {
                        new.drain(..new.len() - MAX_HELD);
                    }
                    let old = i.notifs.insert(key, new.clone()).unwrap_or_default();
                    for o in &old {
                        if !new.iter().any(|n| n.id == o.id) {
                            out.push(DeskEvent::NotificationRemoved { id: o.id.clone(), device: o.device.clone(), reason: "phone" });
                        }
                    }
                    for n in new {
                        if !old.contains(&n) {
                            out.push(DeskEvent::NotificationPosted { notification: n });
                        }
                    }
                }
            }
        }
        for e in out {
            self.emit(e);
        }
    }

    /// Every phone notification held now (oldest first).
    pub fn notifications(&self) -> Vec<DeskNotification> {
        let i = self.inner.lock().unwrap();
        let mut v: Vec<_> = i.notifs.values().flatten().cloned().collect();
        v.sort_by_key(|n| n.time);
        v
    }

    /// The desktop dismissed `id`: gone here at once; the phone is asked to
    /// cancel it (it does if its user allowed that). Ok(sent to a phone).
    pub async fn dismiss(&self, id: &str) -> Result<bool, (StatusCode, &'static str)> {
        let (held, session) = {
            let mut i = self.inner.lock().unwrap();
            let Some((key, p)) = i.notifs.iter().find_map(|(k, v)| v.iter().position(|n| n.id == id).map(|p| (*k, p))) else {
                return Err((StatusCode::NOT_FOUND, "no such notification"));
            };
            if !i.notifs[&key][p].clearable {
                return Err((StatusCode::CONFLICT, "the phone doesn't let this one be dismissed"));
            }
            let held = i.notifs.get_mut(&key).unwrap().remove(p);
            let session = best(i.links.values().filter(|l| l.key == key && l.active.is_some())).map(|l| l.session.clone());
            (held, session)
        };
        let sent = match session {
            Some(s) => s.send(encode(&ServerMsg::PhoneNotifDismiss { key: held.key.clone() })).await.is_ok(),
            None => false,
        };
        self.emit(DeskEvent::NotificationRemoved { id: held.id, device: held.device, reason: "dismissed" });
        Ok(sent)
    }

    /// The desktop pressed button `index` of notification `id` (with `text`
    /// for an `input` one; the handler checked its size). Ok(true): sent
    /// to the phone, which fires it if it's still showing with that button.
    pub async fn act(&self, id: &str, index: u64, text: Option<String>) -> Result<bool, (StatusCode, &'static str)> {
        self.act_at(id, index, text, Instant::now()).await
    }

    async fn act_at(&self, id: &str, index: u64, text: Option<String>, now: Instant) -> Result<bool, (StatusCode, &'static str)> {
        let (msg, session) = {
            let mut i = self.inner.lock().unwrap();
            let Some((key, n)) = i.notifs.iter().find_map(|(k, v)| v.iter().find(|n| n.id == id).map(|n| (*k, n.clone()))) else {
                return Err((StatusCode::NOT_FOUND, "no such notification"));
            };
            let Some(a) = n.actions.iter().find(|a| u64::from(a.index) == index) else {
                return Err((StatusCode::NOT_FOUND, "no such action on this notification"));
            };
            if text.is_some() && !a.input {
                return Err((StatusCode::BAD_REQUEST, "this action takes no text"));
            }
            if !self.security.is_trusted(&key) {
                return Err((StatusCode::CONFLICT, "the phone isn't paired any more"));
            }
            let Some(session) = best(i.links.values().filter(|l| l.key == key && l.active.is_some())).map(|l| l.session.clone()) else {
                return Err((StatusCode::CONFLICT, "the phone isn't linked"));
            };
            if !i.act_buckets.entry(key).or_insert_with(|| Bucket::new(now)).take(now) {
                return Err((StatusCode::TOO_MANY_REQUESTS, "too many actions; try again in a moment"));
            }
            (ServerMsg::PhoneNotifAction { key: n.key.clone(), index: a.index, title: a.title.clone(), text }, session)
        };
        if session.send(encode(&msg)).await.is_err() {
            return Err((StatusCode::CONFLICT, "the phone's link just ended"));
        }
        Ok(true)
    }

    /// `GET /v1/settings`: the switches a desktop may show.
    pub fn settings(&self) -> Value {
        let c = self.config.borrow();
        json!({
            "clipboard_to_phone": c.files.clipboard_to_phone,
            "clipboard_from_phone": c.files.clipboard,
            "notifications": c.integrations.notifications != Some(false),
        })
    }

    /// Text that came from a phone (see `files.rs`): the desktop hears of
    /// it, and the clipboard watch won't send it back.
    pub fn clipboard_from_phone(&self, key: Key, text: &str) {
        let name = {
            let mut i = self.inner.lock().unwrap();
            i.from_phone = Some(text.to_string());
            i.links.values().find(|l| l.key == key).map(|l| l.name.clone())
        };
        let device_name = name.unwrap_or_else(|| self.device_name(&key));
        self.emit(DeskEvent::Clipboard { text: text.to_string(), device: hex(&key), device_name });
    }

    /// Sends `text` to every linked phone's clipboard (a live session
    /// only; nothing queues). The number of phones it went to.
    pub async fn send_clipboard(&self, text: &str) -> usize {
        let sessions: Vec<SessionHandle> = {
            let mut i = self.inner.lock().unwrap();
            i.to_phone = Some(text.to_string());
            i.links.values().filter(|l| l.active.is_some() && self.security.is_trusted(&l.key)).map(|l| l.session.clone()).collect()
        };
        let msg = encode(&ServerMsg::Clipboard { text: text.to_string() });
        let mut n = 0;
        for s in sessions {
            if s.send(msg.clone()).await.is_ok() {
                n += 1;
            }
        }
        n
    }

    /// Whether the watch should send this copy to the phone.
    fn clip_wanted(&self, text: &str) -> Result<(), &'static str> {
        let i = self.inner.lock().unwrap();
        clip_filter(text, i.from_phone.as_deref(), i.to_phone.as_deref())
    }

    /// The linked phones, best path first.
    fn phones(&self) -> Vec<PhoneInfo> {
        let i = self.inner.lock().unwrap();
        let mut v: Vec<&Link> = i.links.values().collect();
        v.sort_by_key(|l| (rank(l.active), std::cmp::Reverse(l.since)));
        v.into_iter().map(Link::info).collect()
    }

    /// `GET /v1/state`.
    pub fn state(&self) -> Value {
        let phones = self.phones();
        let main = phones.iter().find(|p| p.link.is_some()).cloned();
        json!({
            "linked": main.is_some(),
            "phone": main,
            "phones": phones,
            "notifications": self.inner.lock().unwrap().notifs.values().map(Vec::len).sum::<usize>(),
            "clipboard_to_phone": self.config.borrow().files.clipboard_to_phone,
            "clipboard_from_phone": self.config.borrow().files.clipboard,
        })
    }

    fn snapshot(&self) -> DeskEvent {
        DeskEvent::Snapshot { state: self.state(), notifications: self.notifications() }
    }

    /// `GET /v1/trust`: is a paired phone on an authenticated, encrypted
    /// link that it was heard on within `within` (at most [`TRUST_FRESH`])?
    /// Fails closed: a session that doesn't answer at once counts as not
    /// heard.
    pub async fn trust(&self, within: Duration) -> Value {
        let within = within.min(TRUST_FRESH);
        let links: Vec<(Key, String, SessionHandle, Option<PathKind>)> = {
            let i = self.inner.lock().unwrap();
            i.links.values().map(|l| (l.key, l.name.clone(), l.session.clone(), l.active)).collect()
        };
        // (age, at, key, name, path)
        let mut best_seen: Option<(Duration, SystemTime, Key, String, PathKind)> = None;
        let mut any_trusted_link = false;
        for (key, name, session, _) in links {
            if session.is_closed() || !self.security.is_trusted(&key) {
                continue;
            }
            let Ok(Ok(st)) = tokio::time::timeout(STATS_WAIT, session.stats()).await else { continue };
            let Some(active) = st.active else { continue };
            any_trusted_link = true;
            let paths: Vec<(bool, Duration, SystemTime)> = st.paths.iter().map(|p| (p.up, p.last_rx_ago, p.last_rx_at)).collect();
            if let Some((age, at)) = last_heard(SystemTime::now(), &paths)
                && best_seen.as_ref().is_none_or(|b| age < b.0)
            {
                best_seen = Some((age, at, key, name, active));
            }
        }
        let within_s = within.as_secs();
        match best_seen {
            Some((age, at, key, name, path)) => {
                let trusted = age <= within;
                json!({
                    "trusted": trusted,
                    "reason": if trusted { "" } else { "not heard from the phone recently" },
                    "device": { "id": hex(&key), "name": name },
                    "link": path.to_string(),
                    "wired": matches!(path, PathKind::Usb | PathKind::Tether),
                    "encrypted": true,
                    "last_auth_at": at.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0),
                    "last_auth_ago_ms": age.as_millis() as u64,
                    "within_s": within_s,
                })
            }
            None => json!({
                "trusted": false,
                "reason": if any_trusted_link { "not heard from the phone recently" } else { "no paired phone is linked" },
                "device": null,
                "link": null,
                "wired": false,
                "encrypted": false,
                "last_auth_at": null,
                "last_auth_ago_ms": null,
                "within_s": within_s,
            }),
        }
    }
}

/// The freshest up path's last receive: its age is the larger of the
/// monotonic age (immune to clock changes) and the wall-clock one (counts
/// time the PC was suspended, which the monotonic clock skips). A stamp in
/// the future (the clock went back) is treated as not heard.
pub(crate) fn last_heard(now: SystemTime, paths: &[(bool, Duration, SystemTime)]) -> Option<(Duration, SystemTime)> {
    paths
        .iter()
        .filter(|(up, ..)| *up)
        .filter_map(|&(_, ago, at)| {
            let wall = now.duration_since(at).ok()?;
            Some((ago.max(wall), at))
        })
        .min_by_key(|(age, _)| *age)
}

/// Path preference for "the" phone: wired first, none last.
fn rank(k: Option<PathKind>) -> u8 {
    match k {
        Some(PathKind::Usb) => 0,
        Some(PathKind::Tether) => 1,
        Some(PathKind::Lan) => 2,
        Some(PathKind::Remote) => 3,
        None => 4,
    }
}

fn best<'a>(it: impl Iterator<Item = &'a Link>) -> Option<&'a Link> {
    it.min_by_key(|l| (rank(l.active), std::cmp::Reverse(l.since)))
}

/// The URL-safe id of phone `device`'s notification `key`.
pub(crate) fn id_of(device: &Key, key: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"mira-phone-notif-v1");
    h.update(device);
    h.update(key.as_bytes());
    hex(&h.finalize()[..8])
}

/// At most `max` characters, without control characters (newlines and
/// tabs kept only where `multiline`).
fn clean(s: &str, max: usize, multiline: bool) -> String {
    s.chars()
        .filter(|c| !c.is_control() || (multiline && (*c == '\n' || *c == '\t')))
        .filter(|c| !matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
        .take(max)
        .collect()
}

fn clip_str(s: &str, max: usize) -> String {
    clean(s, max, false)
}

/// A phone's notification, checked and capped, as the desktop gets it.
/// None: no key.
pub(crate) fn desk(device: &Key, device_name: &str, n: PhoneNotification) -> Option<DeskNotification> {
    let key = clip_str(&n.key, 256);
    if key.is_empty() || key.len() != n.key.len() {
        return None; // a key we can't hand back unchanged
    }
    let category = clip_str(&n.category, 32).to_ascii_lowercase();
    Some(DeskNotification {
        id: id_of(device, &key),
        device: hex(device),
        device_name: device_name.to_string(),
        package: clip_str(&n.package, 128),
        app: clip_str(&n.app, 64),
        title: clip_str(&n.title, 200),
        text: clean(&n.text, 1000, true),
        time: n.time,
        call: category == "call",
        message: category == "msg",
        category,
        clearable: n.clearable,
        actions: desk_actions(n.actions),
        key,
    })
}

/// A notification's buttons as the desktop gets them: plain labels, no
/// empty ones, no index twice, at most [`MAX_ACTIONS`].
fn desk_actions(all: Vec<PhoneNotifAction>) -> Vec<DeskAction> {
    let mut out: Vec<DeskAction> = Vec::new();
    for a in all {
        let title = clip_str(a.title.trim(), ACTION_TITLE_MAX);
        if title.trim().is_empty() || out.iter().any(|o| o.index == a.index) {
            continue;
        }
        out.push(DeskAction { index: a.index, title: title.trim().to_string(), input: a.input });
        if out.len() == MAX_ACTIONS {
            break;
        }
    }
    out
}

/// Whether a PC copy goes to the phone: real text, not too long, not what
/// the phone itself just sent (Mira copied it here), not a repeat.
pub(crate) fn clip_filter(text: &str, from_phone: Option<&str>, to_phone: Option<&str>) -> Result<(), &'static str> {
    if text.trim().is_empty() {
        return Err("empty");
    }
    if text.len() > CLIP_AUTO_MAX {
        return Err("too long");
    }
    if from_phone == Some(text) {
        return Err("came from the phone");
    }
    if to_phone == Some(text) {
        return Err("already sent");
    }
    Ok(())
}

/// PC -> phone clipboard: watches the PC's clipboard while
/// `files.clipboard_to_phone` is on and a phone is linked (the watcher
/// process stops otherwise).
pub fn spawn(c: Arc<Continuity>) {
    tokio::spawn(async move {
        let mut cfg = c.config.clone();
        let mut linked = c.linked.subscribe();
        let mut warned = false;
        loop {
            let want = cfg.borrow_and_update().files.clipboard_to_phone && *linked.borrow_and_update() > 0;
            let mut rx = if want { mira_platform::desktop::clipboard_watch() } else { None };
            if want && rx.is_none() && !warned {
                warned = true;
                info!("clipboard to phone: no clipboard watch on this desktop (install wl-clipboard)");
            }
            loop {
                tokio::select! {
                    t = async { rx.as_mut()?.recv().await }, if rx.is_some() => match t {
                        Some(text) => match c.clip_wanted(&text) {
                            Ok(()) => {
                                let n = c.send_clipboard(&text).await;
                                debug!(phones = n, "PC clipboard sent to the phone");
                            }
                            Err(why) => debug!(why, "PC clipboard not sent"),
                        },
                        None => rx = None, // the watcher ended
                    },
                    r = cfg.changed() => { if r.is_err() { return } break }
                    r = linked.changed() => { if r.is_err() { return } break }
                }
            }
        }
    });
}

// ---- admin API (/v1, behind the admin token: see admin::protect) -----------------

type St = State<Arc<Continuity>>;

pub fn routes<S: Clone + Send + Sync + 'static>(c: Arc<Continuity>) -> Router<S> {
    Router::new()
        .route("/v1/state", get(state))
        .route("/v1/events", get(events))
        .route("/v1/notifications", get(notifications))
        .route("/v1/notifications/{id}/dismiss", post(dismiss))
        .route("/v1/notifications/{id}/action", post(action))
        .route("/v1/settings", get(settings).put(put_settings))
        .route("/v1/clipboard", post(clipboard))
        .route("/v1/ring", post(ring))
        .route("/v1/trust", get(trust))
        .with_state(c)
}

fn no_store(v: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
}

fn err(code: StatusCode, e: &str) -> Response {
    (code, [(header::CACHE_CONTROL, "no-store")], Json(json!({ "error": e }))).into_response()
}

async fn state(State(c): St) -> Response {
    no_store(c.state())
}

async fn notifications(State(c): St) -> Response {
    no_store(json!({ "notifications": c.notifications() }))
}

#[derive(Deserialize)]
struct RingBody {
    on: bool,
    /// A phone's id; every linked phone without it.
    #[serde(default)]
    device: Option<String>,
}

async fn ring(State(c): St, Json(b): Json<RingBody>) -> Response {
    match c.ring(b.device.as_deref(), b.on).await {
        Ok(n) => no_store(json!({ "ok": true, "phones": n })),
        Err(e) => err(StatusCode::CONFLICT, e),
    }
}

/// `mirad ring [stop]`
pub fn cli_ring(admin: std::net::SocketAddr, on: bool) -> anyhow::Result<()> {
    let (status, v) = crate::pairing::http(admin, "POST", "/v1/ring", Some(&json!({ "on": on }).to_string()))?;
    if status != 200 {
        anyhow::bail!("{}", v["error"].as_str().unwrap_or("Mira didn't do that"));
    }
    println!("{}", if on { "Ringing. Stop it on the phone, or with: mirad ring stop" } else { "Stopped." });
    Ok(())
}

async fn dismiss(State(c): St, UrlPath(id): UrlPath<String>) -> Response {
    match c.dismiss(&id).await {
        Ok(sent) => no_store(json!({ "ok": true, "sent": sent })),
        Err((code, e)) => err(code, e),
    }
}

#[derive(Deserialize)]
struct ActionBody {
    index: u64,
    #[serde(default)]
    text: Option<String>,
}

async fn action(State(c): St, UrlPath(id): UrlPath<String>, b: Result<Json<ActionBody>, JsonRejection>) -> Response {
    let Ok(Json(b)) = b else {
        return err(StatusCode::BAD_REQUEST, "body must be JSON: {\"index\": <number>, \"text\": \"…\"}");
    };
    if let Some(t) = &b.text
        && (t.trim().is_empty() || t.chars().count() > ACTION_TEXT_MAX)
    {
        return err(StatusCode::BAD_REQUEST, "text empty or too long (1000 characters at most)");
    }
    match c.act(&id, b.index, b.text).await {
        Ok(sent) => no_store(json!({ "ok": true, "sent": sent })),
        Err((code, e)) => err(code, e),
    }
}

async fn settings(State(c): St) -> Response {
    no_store(c.settings())
}

/// `PUT /v1/settings`: only `clipboard_to_phone` may change (anything else
/// is refused, not ignored).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsBody {
    clipboard_to_phone: Option<bool>,
}

async fn put_settings(State(c): St, b: Result<Json<SettingsBody>, JsonRejection>) -> Response {
    let Ok(Json(b)) = b else {
        return err(StatusCode::BAD_REQUEST, "body must be JSON: {\"clipboard_to_phone\": true|false} (the only setting that can change)");
    };
    let now = c.config.borrow().files.clipboard_to_phone;
    if let Some(on) = b.clipboard_to_phone
        && on != now
        && let Err(e) = c.files.set_clipboard_to_phone(on)
    {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &format!("not saved: {e}"));
    }
    no_store(c.settings())
}

#[derive(Deserialize)]
struct ClipBody {
    text: String,
}

async fn clipboard(State(c): St, Json(b): Json<ClipBody>) -> Response {
    if b.text.trim().is_empty() || b.text.len() > CLIP_API_MAX {
        return err(StatusCode::BAD_REQUEST, "empty or too long (64 KiB at most)");
    }
    match c.send_clipboard(&b.text).await {
        0 => err(StatusCode::CONFLICT, "no phone is linked"),
        n => no_store(json!({ "ok": true, "phones": n })),
    }
}

#[derive(Deserialize)]
struct TrustQuery {
    /// Seconds (1..=15): stricter than the default only.
    within: Option<u64>,
}

async fn trust(State(c): St, Query(q): Query<TrustQuery>) -> Response {
    let within = q.within.map(|s| Duration::from_secs(s.clamp(1, TRUST_FRESH.as_secs()))).unwrap_or(TRUST_FRESH);
    no_store(c.trust(within).await)
}

fn sse(e: &DeskEvent) -> SseEvent {
    SseEvent::default().event(e.name()).data(serde_json::to_string(e).unwrap_or_default())
}

async fn events(State(c): St) -> Response {
    let rx = c.subscribe();
    let first = c.snapshot();
    let stream = futures::stream::unfold((Some(first), rx, c), |(first, mut rx, c)| async move {
        if let Some(f) = first {
            return Some((Ok::<_, std::convert::Infallible>(sse(&f)), (None, rx, c)));
        }
        let e = match rx.recv().await {
            Ok(e) => e,
            // Fell behind: everything again rather than a gap.
            Err(broadcast::error::RecvError::Lagged(_)) => c.snapshot(),
            Err(broadcast::error::RecvError::Closed) => return None,
        };
        Some((Ok(sse(&e)), (None, rx, c)))
    });
    ([(header::CACHE_CONTROL, "no-store")], Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mira_link::secure::Peer;
    use mira_link::{Events, LinkConfig, LinkCutter, Server, connect, memory_pair};
    use mira_proto::decode;

    const PHONE: Key = [9u8; 32];

    struct Rig {
        c: Arc<Continuity>,
        dir: std::path::PathBuf,
        /// Where the Files saver writes the config (as the hub does).
        config_path: std::path::PathBuf,
        pc: SessionHandle,
        _phone: SessionHandle,
        phone_ev: Events,
        cut: LinkCutter,
        _keep: Events,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// A Continuity with `PHONE` paired, and a live session of it (USB).
    async fn rig(name: &str) -> Rig {
        let dir = std::env::temp_dir().join(format!("mira-continuity-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sec = Arc::new(Security::load(&dir).unwrap());
        sec.trust(&PHONE, "Pixel");
        let cfg = Arc::new(watch::Sender::new(Arc::new(Config::starter())));
        let config_path = dir.join("config.json");
        let files = crate::files::Files::new(cfg.subscribe(), sec.clone(), dir.join("outbox"));
        {
            // The hub's saver (hub.rs), on a config file of the test's own.
            let (cfg, path, lock) = (cfg.clone(), config_path.clone(), Arc::new(std::sync::Mutex::new(())));
            files.set_saver(move |f| {
                crate::hub::update_config_in(&lock, &cfg, &path, |c| {
                    let changed = c.files != f;
                    c.files = f;
                    changed
                })
            });
        }
        let c = Continuity::new(sec, cfg.subscribe(), files);
        let lc = LinkConfig::fast();
        let (server, mut incoming) = Server::new(lc.clone());
        let (a, b, cut) = memory_pair(lc.path_queue);
        tokio::spawn(async move { server.accept(b, Peer::Device(PHONE)).await });
        let (phone, phone_ev, _) = connect(a, PathKind::Usb, lc).await.unwrap();
        let acc = incoming.recv().await.unwrap();
        Rig { c, dir, config_path, pc: acc.session, _phone: phone, phone_ev, cut, _keep: acc.events }
    }

    #[tokio::test]
    async fn find_my_phone() {
        let mut r = rig("ring").await;
        let id = r.pc.id();
        assert!(r.c.ring(None, true).await.is_err(), "nothing linked");
        let _g = r.c.link_up(PHONE, r.pc.clone());
        assert!(r.c.ring(None, true).await.is_err(), "between paths");
        r.c.set_path(id, Some(PathKind::Lan));
        assert!(r.c.ring(None, true).await.unwrap_err().contains("update Mira"), "an older app is never asked");
        r.c.set_caps(id, mira_proto::PhoneCaps { ring: true });
        assert!(r.c.ring(Some("another"), true).await.is_err());
        assert_eq!(r.c.ring(Some(&hex(&PHONE)), true).await, Ok(1));
        assert!(r.c.ringing());
        let got = loop {
            if let Some(mira_link::Event::Message(b)) = r.phone_ev.recv().await {
                break decode::<ServerMsg>(&b).unwrap();
            }
        };
        assert_eq!(got, ServerMsg::Ring { on: true });
        r.c.ring_ended(id);
        assert!(!r.c.ringing());
    }

    #[tokio::test]
    async fn a_phones_own_notifications_arent_sent_back_to_it() {
        let r = rig("echo").await;
        let _g = r.c.link_up(PHONE, r.pc.clone());
        let pc = |app: &str, title: &str, body: &str| mira_proto::PcNotification { app: app.into(), title: title.into(), body: body.into(), time: 1 };
        assert!(r.c.is_phones(&pc("Chat on Pixel", "Alex", "hi")));
        assert!(!r.c.is_phones(&pc("Chat", "Alex", "hi")));
        assert!(!r.c.is_phones(&pc("Pixel", "Alex", "hi")));
        let n = note("k", "msg");
        let same = pc(&n.app, &n.title, &n.text);
        assert!(!r.c.is_phones(&same));
        r.c.on_phone(PHONE, PhoneNotif::Posted(n));
        assert!(r.c.is_phones(&same), "a client that keeps the app's own name");
    }

    fn note(key: &str, cat: &str) -> PhoneNotification {
        PhoneNotification {
            key: key.into(),
            package: "com.whatsapp".into(),
            app: "WhatsApp".into(),
            title: "Alex".into(),
            text: "On my way\nsee you".into(),
            time: 1_765_000_000_000,
            category: cat.into(),
            clearable: true,
            actions: Vec::new(),
        }
    }

    fn button(index: u8, title: &str, input: bool) -> PhoneNotifAction {
        PhoneNotifAction { index, title: title.into(), input }
    }

    /// A text with Reply (typed) and Mark as read, and a ringing call.
    fn with_buttons(r: &Rig) -> (String, String) {
        let mut m = note("0|com.whatsapp|7|null|1", "msg");
        m.actions = vec![button(0, "Mark as read", false), button(2, "Reply", true)];
        let mut call = note("0|com.android.dialer|1|null|2", "call");
        call.clearable = false;
        call.actions = vec![button(100, "Answer", false), button(101, "Decline", false)];
        r.c.on_phone(PHONE, PhoneNotif::Posted(m));
        r.c.on_phone(PHONE, PhoneNotif::Posted(call));
        (id_of(&PHONE, "0|com.whatsapp|7|null|1"), id_of(&PHONE, "0|com.android.dialer|1|null|2"))
    }

    fn act_body(index: u64, text: Option<&str>) -> Result<Json<ActionBody>, JsonRejection> {
        Ok(Json(ActionBody { index, text: text.map(String::from) }))
    }

    async fn heard(ev: &mut Events, ms: u64) -> Option<ServerMsg> {
        tokio::time::timeout(Duration::from_millis(ms), async {
            loop {
                if let mira_link::Event::Message(b) = ev.recv().await? {
                    return decode::<ServerMsg>(&b).ok();
                }
            }
        })
        .await
        .ok()
        .flatten()
    }

    #[test]
    fn rate_limit_allows_a_burst_then_two_a_second() {
        let t0 = Instant::now();
        let mut b = Bucket::new(t0);
        assert_eq!((0..40).filter(|_| b.take(t0)).count(), POST_BURST as usize);
        assert!(!b.take(t0));
        // Half a second: one more.
        assert!(b.take(t0 + Duration::from_millis(500)));
        assert!(!b.take(t0 + Duration::from_millis(500)));
        // A long pause refills to the burst, not beyond.
        let later = t0 + Duration::from_secs(3600);
        assert_eq!((0..40).filter(|_| b.take(later)).count(), POST_BURST as usize);
    }

    #[test]
    fn notifications_are_capped_and_cleaned() {
        let mut n = note("0|com.whatsapp|1|null|10", "MSG");
        n.title = format!("A\u{202E}gpj.exe\u{7}{}", "x".repeat(500));
        n.text = "line\nnext\u{1b}[31m".into();
        let d = desk(&PHONE, "Pixel", n).unwrap();
        assert_eq!(d.title.chars().count(), 200);
        assert!(!d.title.contains('\u{202E}') && !d.title.contains('\u{7}'));
        assert_eq!(d.text, "line\nnext[31m");
        assert_eq!((d.category.as_str(), d.message, d.call), ("msg", true, false));
        assert_eq!(d.id.len(), 16);
        assert!(d.id.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(d.id, id_of(&PHONE, "0|com.whatsapp|1|null|10"));
        assert_ne!(d.id, id_of(&[1u8; 32], "0|com.whatsapp|1|null|10"), "per phone");
        assert!(desk(&PHONE, "Pixel", note("", "msg")).is_none());
        assert!(desk(&PHONE, "Pixel", note(&"k".repeat(300), "msg")).is_none(), "a key we'd have to cut");
        assert!(desk(&PHONE, "Pixel", note("0|dialer|1", "call")).unwrap().call);
    }

    #[test]
    fn clipboard_filter() {
        assert!(clip_filter("hello", None, None).is_ok());
        assert_eq!(clip_filter("  \n", None, None), Err("empty"));
        assert_eq!(clip_filter(&"a".repeat(CLIP_AUTO_MAX + 1), None, None), Err("too long"));
        assert!(clip_filter(&"a".repeat(CLIP_AUTO_MAX), None, None).is_ok());
        assert_eq!(clip_filter("from phone", Some("from phone"), None), Err("came from the phone"));
        assert_eq!(clip_filter("again", None, Some("again")), Err("already sent"));
    }

    #[test]
    fn trust_freshness_uses_both_clocks() {
        let now = SystemTime::now();
        let s = Duration::from_secs;
        // Heard a second ago on the only path.
        assert_eq!(last_heard(now, &[(true, s(1), now - s(1))]).unwrap().0, s(1));
        // A path that's down doesn't count.
        assert!(last_heard(now, &[(false, s(0), now)]).is_none());
        // The PC slept 10 minutes: the monotonic age says 1 s, the wall
        // clock 601 s; the larger wins.
        assert_eq!(last_heard(now, &[(true, s(1), now - s(601))]).unwrap().0, s(601));
        // The clock went back (a stamp from the future): not heard.
        assert!(last_heard(now, &[(true, s(1), now + s(30))]).is_none());
        // The freshest path wins.
        let (age, _) = last_heard(now, &[(true, s(9), now - s(9)), (true, s(2), now - s(2))]).unwrap();
        assert_eq!(age, s(2));
    }

    #[tokio::test]
    async fn posted_removed_and_active_reach_the_desktop() {
        let r = rig("events").await;
        let _g = r.c.link_up(PHONE, r.pc.clone());
        let mut ev = r.c.subscribe();
        r.c.on_phone(PHONE, PhoneNotif::Posted(note("a", "msg")));
        let DeskEvent::NotificationPosted { notification: a } = ev.recv().await.unwrap() else { panic!() };
        assert_eq!((a.title.as_str(), a.device_name.as_str()), ("Alex", "Pixel"));
        // Re-posted unchanged: nothing new.
        r.c.on_phone(PHONE, PhoneNotif::Posted(note("a", "msg")));
        r.c.on_phone(PHONE, PhoneNotif::Posted(note("b", "call")));
        let DeskEvent::NotificationPosted { notification: b } = ev.recv().await.unwrap() else { panic!() };
        assert!(b.call);
        r.c.on_phone(PHONE, PhoneNotif::Removed { key: "a".into() });
        assert!(matches!(ev.recv().await.unwrap(), DeskEvent::NotificationRemoved { id, reason: "phone", .. } if id == a.id));
        // A full list replaces: b goes, c comes.
        r.c.on_phone(PHONE, PhoneNotif::Active(vec![note("c", "")]));
        assert!(matches!(ev.recv().await.unwrap(), DeskEvent::NotificationRemoved { id, .. } if id == b.id));
        assert!(matches!(ev.recv().await.unwrap(), DeskEvent::NotificationPosted { notification } if notification.key == "c"));
        assert_eq!(r.c.notifications().len(), 1);
        let st = r.c.state();
        assert_eq!(st["notifications"], 1);
        assert_eq!(st["clipboard_to_phone"], false, "off by default");
    }

    #[tokio::test]
    async fn flood_is_rate_limited_and_held_list_capped() {
        let r = rig("flood").await;
        let _g = r.c.link_up(PHONE, r.pc.clone());
        let t0 = Instant::now();
        for i in 0..50 {
            r.c.on_phone_at(PHONE, PhoneNotif::Posted(note(&format!("k{i}"), "")), t0);
        }
        assert_eq!(r.c.notifications().len(), POST_BURST as usize);
        // Over time, the list keeps the newest MAX_HELD.
        for i in 0..300u64 {
            r.c.on_phone_at(PHONE, PhoneNotif::Posted(note(&format!("m{i}"), "")), t0 + Duration::from_secs(i + 1));
        }
        let all = r.c.notifications();
        assert_eq!(all.len(), MAX_HELD);
        assert!(all.iter().any(|n| n.key == "m299") && !all.iter().any(|n| n.key == "m0"));
    }

    #[tokio::test]
    async fn dismiss_tells_the_phone_by_its_key() {
        let mut r = rig("dismiss").await;
        let _g = r.c.link_up(PHONE, r.pc.clone());
        r.c.set_path(r.pc.id(), Some(PathKind::Usb));
        let key = "0|com.whatsapp|7|null|10123";
        r.c.on_phone(PHONE, PhoneNotif::Posted(note(key, "msg")));
        let mut ongoing = note("call", "call");
        ongoing.clearable = false;
        r.c.on_phone(PHONE, PhoneNotif::Posted(ongoing));
        let id = id_of(&PHONE, key);
        let resp = dismiss(State(r.c.clone()), UrlPath(id.clone())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(heard(&mut r.phone_ev, 2000).await, Some(ServerMsg::PhoneNotifDismiss { key: key.into() }));
        assert!(!r.c.notifications().iter().any(|n| n.id == id));
        assert_eq!(dismiss(State(r.c.clone()), UrlPath(id)).await.status(), StatusCode::NOT_FOUND);
        let call = id_of(&PHONE, "call");
        assert_eq!(dismiss(State(r.c.clone()), UrlPath(call)).await.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn clipboard_goes_to_a_live_phone_only() {
        let mut r = rig("clip").await;
        // Not linked yet: nowhere to send.
        assert_eq!(clipboard(State(r.c.clone()), Json(ClipBody { text: "x".into() })).await.status(), StatusCode::CONFLICT);
        let _g = r.c.link_up(PHONE, r.pc.clone());
        r.c.set_path(r.pc.id(), Some(PathKind::Lan));
        assert_eq!(clipboard(State(r.c.clone()), Json(ClipBody { text: "  ".into() })).await.status(), StatusCode::BAD_REQUEST);
        assert_eq!(clipboard(State(r.c.clone()), Json(ClipBody { text: "hello".into() })).await.status(), StatusCode::OK);
        assert_eq!(heard(&mut r.phone_ev, 2000).await, Some(ServerMsg::Clipboard { text: "hello".into() }));
        // The watch won't repeat it, nor bounce back what the phone sent.
        assert_eq!(r.c.clip_wanted("hello"), Err("already sent"));
        let mut ev = r.c.subscribe();
        r.c.clipboard_from_phone(PHONE, "from the phone");
        assert!(matches!(ev.recv().await.unwrap(), DeskEvent::Clipboard { text, device_name, .. } if text == "from the phone" && device_name == "Pixel"));
        assert_eq!(r.c.clip_wanted("from the phone"), Err("came from the phone"));
    }

    #[tokio::test]
    async fn state_and_link_events() {
        let r = rig("state").await;
        let mut ev = r.c.subscribe();
        assert_eq!(r.c.state()["linked"], false);
        let g = r.c.link_up(PHONE, r.pc.clone());
        assert!(matches!(ev.recv().await.unwrap(), DeskEvent::Link { up: true, phone } if phone.link.is_none()));
        r.c.set_name(r.pc.id(), "Pixel 8");
        r.c.set_path(r.pc.id(), Some(PathKind::Usb));
        assert!(matches!(ev.recv().await.unwrap(), DeskEvent::Link { up: true, phone } if phone.link.as_deref() == Some("usb") && phone.wired));
        let st = r.c.state();
        assert_eq!(st["linked"], true);
        assert_eq!(st["phone"]["name"], "Pixel 8");
        assert_eq!(st["phone"]["encrypted"], true);
        assert_eq!(st["phone"]["id"], hex(&PHONE));
        r.c.on_phone(PHONE, PhoneNotif::Posted(note("a", "")));
        ev.recv().await.unwrap();
        drop(g);
        assert!(matches!(ev.recv().await.unwrap(), DeskEvent::NotificationRemoved { reason: "unlinked", .. }));
        assert!(matches!(ev.recv().await.unwrap(), DeskEvent::Link { up: false, .. }));
        assert_eq!(r.c.state()["linked"], false);
        assert!(r.c.notifications().is_empty());
        // The event JSON the desktop parses.
        let j = serde_json::to_value(DeskEvent::NotificationRemoved { id: "ab".into(), device: "cd".into(), reason: "phone" }).unwrap();
        assert_eq!(j, json!({ "type": "notification_removed", "id": "ab", "device": "cd", "reason": "phone" }));
    }

    #[tokio::test]
    async fn trust_needs_a_live_authenticated_paired_phone() {
        let r = rig("trust").await;
        // Nothing linked.
        let t = r.c.trust(TRUST_FRESH).await;
        assert_eq!((t["trusted"].clone(), t["reason"].clone()), (json!(false), json!("no paired phone is linked")));
        let g = r.c.link_up(PHONE, r.pc.clone());
        tokio::time::sleep(Duration::from_millis(100)).await; // a few pings
        let t = r.c.trust(TRUST_FRESH).await;
        assert_eq!(t["trusted"], true, "{t}");
        assert_eq!(t["device"]["id"], hex(&PHONE));
        assert_eq!(t["link"], "usb");
        assert_eq!(t["encrypted"], true);
        assert!(t["last_auth_ago_ms"].as_u64().unwrap() < 1000);
        assert!(t["last_auth_at"].as_u64().unwrap() > 1_700_000_000_000);
        // A path gone silent for 250 ms fails a 200 ms window (it passed
        // just before).
        assert_eq!(r.c.trust(Duration::from_millis(200)).await["trusted"], true);
        r.cut.blackhole(true);
        tokio::time::sleep(Duration::from_millis(250)).await;
        let t = r.c.trust(Duration::from_millis(200)).await;
        assert_eq!(t["trusted"], false, "{t}");
        r.cut.blackhole(false);
        // Revoked: never trusted, even with the session still up.
        r.c.security.revoke(&hex(&PHONE)).await;
        let t = r.c.trust(TRUST_FRESH).await;
        assert_eq!(t["trusted"], false, "{t}");
        drop(g);
    }

    #[test]
    fn actions_are_capped_and_plain() {
        let mut n = note("k", "msg");
        n.actions = vec![
            button(0, "  ", false),
            button(1, "Re\u{202E}ply\u{7}", true),
            button(1, "Again", false),
            button(4, &"x".repeat(100), false),
            button(5, "Archive", false),
            button(6, "Fourth", false),
        ];
        let d = desk(&PHONE, "Pixel", n).unwrap();
        let got: Vec<(u8, &str, bool)> = d.actions.iter().map(|a| (a.index, a.title.as_str(), a.input)).collect();
        assert_eq!(got.len(), MAX_ACTIONS);
        assert_eq!(got[0], (1, "Reply", true), "empty labels go, control and bidi characters too");
        assert_eq!((got[1].0, got[1].1.chars().count()), (4, ACTION_TITLE_MAX), "an index once; labels capped");
        assert_eq!(got[2], (5, "Archive", false));
        // As the desktop gets it.
        let j = serde_json::to_value(&d).unwrap();
        assert_eq!(j["actions"][0], json!({ "index": 1, "title": "Reply", "input": true }));
        assert_eq!(serde_json::to_value(desk(&PHONE, "Pixel", note("k", "")).unwrap()).unwrap()["actions"], json!([]));
    }

    #[tokio::test]
    async fn actions_reach_the_phone_and_are_checked() {
        let mut r = rig("action").await;
        let _g = r.c.link_up(PHONE, r.pc.clone());
        let (msg, call) = with_buttons(&r);
        // Linked, but between paths: nowhere to send it.
        let a = action(State(r.c.clone()), UrlPath(call.clone()), act_body(100, None)).await;
        assert_eq!(a.status(), StatusCode::CONFLICT);
        r.c.set_path(r.pc.id(), Some(PathKind::Usb));
        // Answer the call.
        let a = action(State(r.c.clone()), UrlPath(call.clone()), act_body(100, None)).await;
        assert_eq!(a.status(), StatusCode::OK);
        assert_eq!(a.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(
            heard(&mut r.phone_ev, 2000).await,
            Some(ServerMsg::PhoneNotifAction { key: "0|com.android.dialer|1|null|2".into(), index: 100, title: "Answer".into(), text: None })
        );
        // Reply with text.
        let a = action(State(r.c.clone()), UrlPath(msg.clone()), act_body(2, Some("on my way"))).await;
        assert_eq!(a.status(), StatusCode::OK);
        assert_eq!(
            heard(&mut r.phone_ev, 2000).await,
            Some(ServerMsg::PhoneNotifAction { key: "0|com.whatsapp|7|null|1".into(), index: 2, title: "Reply".into(), text: Some("on my way".into()) })
        );
        // It stays listed until the phone says otherwise.
        assert!(r.c.notifications().iter().any(|n| n.id == msg));
        let st = |resp: Response| resp.status();
        // Unknown id; an index the notification doesn't have (its place
        // in the list isn't its index: 1 isn't one).
        assert_eq!(st(action(State(r.c.clone()), UrlPath("0011223344556677".into()), act_body(0, None)).await), StatusCode::NOT_FOUND);
        assert_eq!(st(action(State(r.c.clone()), UrlPath(msg.clone()), act_body(1, None)).await), StatusCode::NOT_FOUND);
        assert_eq!(st(action(State(r.c.clone()), UrlPath(msg.clone()), act_body(256, None)).await), StatusCode::NOT_FOUND);
        // Text only for a button that takes it, and not empty or too long.
        assert_eq!(st(action(State(r.c.clone()), UrlPath(msg.clone()), act_body(0, Some("hi"))).await), StatusCode::BAD_REQUEST);
        assert_eq!(st(action(State(r.c.clone()), UrlPath(call.clone()), act_body(101, Some("hi"))).await), StatusCode::BAD_REQUEST);
        assert_eq!(st(action(State(r.c.clone()), UrlPath(msg.clone()), act_body(2, Some(" \n"))).await), StatusCode::BAD_REQUEST);
        let long = "é".repeat(ACTION_TEXT_MAX + 1);
        assert_eq!(st(action(State(r.c.clone()), UrlPath(msg.clone()), act_body(2, Some(&long))).await), StatusCode::BAD_REQUEST);
        let most = "é".repeat(ACTION_TEXT_MAX);
        assert_eq!(st(action(State(r.c.clone()), UrlPath(msg.clone()), act_body(2, Some(&most))).await), StatusCode::OK);
        // An update that drops the button: pressing it is a 404 now.
        let mut m = note("0|com.whatsapp|7|null|1", "msg");
        m.actions = vec![button(0, "Mark as read", false)];
        r.c.on_phone(PHONE, PhoneNotif::Posted(m));
        assert_eq!(st(action(State(r.c.clone()), UrlPath(msg.clone()), act_body(2, Some("x"))).await), StatusCode::NOT_FOUND);
        // Revoked: nothing goes.
        r.c.security.revoke(&hex(&PHONE)).await;
        assert_eq!(st(action(State(r.c.clone()), UrlPath(call), act_body(100, None)).await), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn actions_are_rate_limited_per_phone() {
        let r = rig("act-flood").await;
        let _g = r.c.link_up(PHONE, r.pc.clone());
        r.c.set_path(r.pc.id(), Some(PathKind::Lan));
        let (msg, _) = with_buttons(&r);
        let t0 = Instant::now();
        let mut ok = 0;
        for _ in 0..30 {
            match r.c.act_at(&msg, 0, None, t0).await {
                Ok(true) => ok += 1,
                Err((code, _)) => assert_eq!(code, StatusCode::TOO_MANY_REQUESTS),
                Ok(false) => panic!(),
            }
        }
        assert_eq!(ok, POST_BURST as usize);
        // Bad requests don't use it up, and half a second gives one more.
        assert_eq!(r.c.act_at(&msg, 9, None, t0).await.unwrap_err().0, StatusCode::NOT_FOUND);
        assert!(r.c.act_at(&msg, 0, None, t0 + Duration::from_millis(500)).await.is_ok());
        assert_eq!(r.c.act_at(&msg, 0, None, t0 + Duration::from_millis(500)).await.unwrap_err().0, StatusCode::TOO_MANY_REQUESTS);
    }

    /// Settings over HTTP (through admin::protect): the token, bad bodies,
    /// and `clipboard_to_phone` saved to the config file like the panel's
    /// switch.
    #[tokio::test]
    async fn settings_and_actions_over_http() {
        let mut r = rig("http").await;
        let _g = r.c.link_up(PHONE, r.pc.clone());
        r.c.set_path(r.pc.id(), Some(PathKind::Usb));
        let (msg, _) = with_buttons(&r);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let app = crate::admin::protect(routes::<()>(r.c.clone()), addr, Arc::new("tok".into()));
        tokio::spawn(async move { axum::serve(l, app).await });
        let http = reqwest::Client::new();
        let set = format!("http://{addr}/v1/settings");
        let act = format!("http://{addr}/v1/notifications/{msg}/action");
        // No token: nothing.
        assert_eq!(http.get(&set).send().await.unwrap().status(), 401);
        assert_eq!(http.put(&set).json(&json!({ "clipboard_to_phone": true })).send().await.unwrap().status(), 401);
        assert_eq!(http.post(&act).json(&json!({ "index": 0 })).send().await.unwrap().status(), 401);
        assert!(!r.c.config.borrow().files.clipboard_to_phone);
        // Read.
        let v: Value = http.get(&set).bearer_auth("tok").send().await.unwrap().json().await.unwrap();
        assert_eq!(v, json!({ "clipboard_to_phone": false, "clipboard_from_phone": true, "notifications": true }));
        // Bad bodies: 400 with {"error"}, not axum's 415/422.
        for (body, ct) in [("{}", "application/json"), ("{\"index\": \"0\"}", "application/json"), ("nope", "application/json"), ("{\"index\": 0}", "text/plain")] {
            let resp = http.post(&act).bearer_auth("tok").header("content-type", ct).body(body).send().await.unwrap();
            assert_eq!(resp.status(), 400, "{body} as {ct}");
            assert!(resp.json::<Value>().await.unwrap()["error"].is_string());
        }
        let resp = http.post(&act).bearer_auth("tok").json(&json!({ "index": 0, "text": "x" })).send().await.unwrap();
        assert_eq!(resp.status(), 400, "text on a button without input");
        let resp = http.post(&act).bearer_auth("tok").json(&json!({ "index": 0 })).send().await.unwrap();
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.json::<Value>().await.unwrap(), json!({ "ok": true, "sent": true }));
        assert!(matches!(heard(&mut r.phone_ev, 2000).await, Some(ServerMsg::PhoneNotifAction { index: 0, .. })));
        // Only clipboard_to_phone may change.
        for body in [json!({ "notifications": false }), json!({ "clipboard_to_phone": "yes" }), json!({ "clipboard_from_phone": false })] {
            let resp = http.put(&set).bearer_auth("tok").json(&body).send().await.unwrap();
            assert_eq!(resp.status(), 400, "{body}");
        }
        // Switch it on: answered, live, and saved to the config file.
        let resp = http.put(&set).bearer_auth("tok").json(&json!({ "clipboard_to_phone": true })).send().await.unwrap();
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.headers()[header::CACHE_CONTROL.as_str()], "no-store");
        assert_eq!(resp.json::<Value>().await.unwrap()["clipboard_to_phone"], true);
        assert_eq!(http.get(&set).bearer_auth("tok").send().await.unwrap().json::<Value>().await.unwrap()["clipboard_to_phone"], true);
        assert_eq!(r.c.state()["clipboard_to_phone"], true);
        assert!(Config::load_or_init(&r.config_path).unwrap().files.clipboard_to_phone, "persisted");
        // An empty body changes nothing; off again is saved too.
        assert_eq!(http.put(&set).bearer_auth("tok").json(&json!({})).send().await.unwrap().status(), 200);
        assert!(Config::load_or_init(&r.config_path).unwrap().files.clipboard_to_phone);
        http.put(&set).bearer_auth("tok").json(&json!({ "clipboard_to_phone": false })).send().await.unwrap();
        assert!(!Config::load_or_init(&r.config_path).unwrap().files.clipboard_to_phone);
        assert_eq!(r.c.settings()["clipboard_to_phone"], false);
    }

    /// `/v1/*` needs the admin token like `/api/*` (through admin::protect),
    /// and answers with no-store.
    #[tokio::test]
    async fn v1_needs_the_token() {
        let r = rig("token").await;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let app = crate::admin::protect(routes::<()>(r.c.clone()), addr, Arc::new("tok".into()));
        tokio::spawn(async move { axum::serve(l, app).await });
        let http = reqwest::Client::new();
        let url = format!("http://{addr}/v1/trust");
        assert_eq!(http.get(&url).send().await.unwrap().status(), 401);
        assert_eq!(http.get(&url).bearer_auth("nope").send().await.unwrap().status(), 401);
        let ok = http.get(&url).bearer_auth("tok").header(crate::auth::NONCE, "n1").send().await.unwrap();
        assert_eq!(ok.status(), 200);
        assert_eq!(ok.headers()[header::CACHE_CONTROL.as_str()], "no-store");
        // The proof that it's the real mirad (see auth.rs).
        assert_eq!(ok.headers()[crate::auth::PROOF].to_str().unwrap(), crate::auth::proof("tok", "n1"));
        let v: Value = ok.json().await.unwrap();
        assert_eq!(v["trusted"], false);
        let s = http.post(format!("http://{addr}/v1/clipboard")).json(&json!({ "text": "x" })).send().await.unwrap();
        assert_eq!(s.status(), 401);
    }
}
