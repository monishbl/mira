use futures::future::BoxFuture;
use mira_link::SessionHandle;
use mira_proto::FileMsg;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant};
use tracing::{debug, info, warn};

/// Bytes per chunk message (well under Noise's 64 KiB frame pieces once
/// reassembled; small enough that a tap never waits long behind one).
pub const CHUNK: usize = 60 * 1024;
/// How far the sender may run ahead of the receiver's last [`FileMsg::Ack`].
pub const WINDOW: u64 = 4 << 20;
/// The receiver acks after this many bytes (and at the end).
pub const ACK_EVERY: u64 = 256 << 10;
/// Finished transfers kept in the list.
const HISTORY: usize = 50;
/// After the peer is back, a half-received file it doesn't offer again
/// within this long is given up (the peer restarted and forgot it).
const RESUME_GRACE: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(30) };
/// Progress is published at most this often (status changes at once).
const PUBLISH_EVERY: Duration = Duration::from_millis(250);
/// [`FileMsg::Decline`] reason for "the user cancelled it".
const CANCELLED: &str = "Cancelled";

/// Where the engine's messages go: the current session to the peer.
pub trait Link: Send + Sync + 'static {
    /// A control message (reliable, ordinary priority).
    fn send(&self, m: FileMsg) -> BoxFuture<'static, bool>;
    /// A chunk or `Done` (reliable, bulk lane: waits for room, and lets
    /// everything else go first).
    fn send_bulk(&self, m: FileMsg) -> BoxFuture<'static, bool>;
}

/// [`Link`] over a mira-link session; `wrap` puts a [`FileMsg`] into this
/// side's message type (`ClientMsg::File` / `ServerMsg::File`) and encodes it.
pub struct SessionLink {
    pub session: SessionHandle,
    pub wrap: fn(FileMsg) -> Vec<u8>,
}

impl Link for SessionLink {
    fn send(&self, m: FileMsg) -> BoxFuture<'static, bool> {
        let (s, b) = (self.session.clone(), (self.wrap)(m));
        Box::pin(async move { s.send(b).await.is_ok() })
    }
    fn send_bulk(&self, m: FileMsg) -> BoxFuture<'static, bool> {
        let (s, b) = (self.session.clone(), (self.wrap)(m));
        Box::pin(async move { s.send_bulk(b).await.is_ok() })
    }
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Outgoing, behind another file.
    Queued,
    /// For the link, for the peer to accept, or (incoming) for the peer to
    /// come back and carry on.
    Waiting,
    /// Incoming: this side's user decides ([`Engine::accept`] / [`Engine::decline`]).
    Asking,
    /// Bytes are moving.
    Active,
    Done,
    Failed,
    Cancelled,
}

impl Status {
    pub fn finished(self) -> bool {
        matches!(self, Status::Done | Status::Failed | Status::Cancelled)
    }
}

/// One transfer, as lists show it.
#[derive(Serialize, Clone, Debug)]
pub struct Transfer {
    /// Picked by the sender; below 2^53 so JavaScript reads it exactly.
    pub id: u64,
    pub outgoing: bool,
    /// File name (incoming: already [`crate::name::sanitize`]d).
    pub name: String,
    pub size: u64,
    pub mime: String,
    /// Bytes the receiver has (outgoing: as far as it acked).
    pub done: u64,
    pub status: Status,
    /// Why it failed, or what it waits for.
    pub note: String,
    /// Where it is on this side (the saved file, or the file being sent).
    pub path: String,
    /// A shared text or link (no file).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Unix seconds when it started.
    pub at: u64,
    /// Bytes per second while active.
    pub rate: u64,
}

/// The engine's state for lists.
#[derive(Serialize, Clone, Debug, Default)]
pub struct Snapshot {
    /// The peer is connected and can share files.
    pub ready: bool,
    /// The peer's limit (bytes), once it said.
    pub peer_max: u64,
    /// In progress first (in order), then finished ones, newest first.
    pub transfers: Vec<Transfer>,
}

/// A file the peer offers (its name already sanitized).
#[derive(Clone, Debug)]
pub struct Offered {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub mime: String,
}

pub enum Decision {
    /// Write it to `file` (empty, from the start). `path`: where, for lists.
    Accept { file: File, path: String },
    Decline(String),
    /// The user decides; call [`Engine::accept`] or [`Engine::decline`].
    Ask,
}

/// The app's side: where received files go, what happens with them.
/// Called from the engine's task; keep it quick (spawn anything slow).
pub trait Host: Send + Sync + 'static {
    /// The peer offers a file (within this side's size limit).
    fn offer(&self, offer: &Offered) -> Decision;
    /// A received file was verified, synced and closed: put it in place.
    /// Returns where it is now (shown in lists), or why it couldn't be.
    fn received(&self, t: &Transfer) -> Result<String, String>;
    /// An accepted incoming file won't complete: drop what was written.
    fn discard(&self, t: &Transfer);
    /// A text or link from the peer.
    fn text(&self, id: u64, text: &str);
    /// A file this side sent ended: `ok` = the peer saved it.
    fn sent(&self, _t: &Transfer, _ok: bool) {}
    /// The list changed (at most every 250 ms for progress).
    fn changed(&self, _s: &Snapshot) {}
}

enum Cmd {
    Link(Option<Arc<dyn Link>>),
    Peer(FileMsg),
    SendFile { id: u64, file: File, name: String, size: u64, mime: String, path: String, cleanup: Option<PathBuf> },
    SendText { id: u64, text: String },
    Accept { id: u64, file: File, path: String },
    Decline { id: u64, reason: String },
    Cancel { id: u64 },
    Clear,
    MaxSize(u64),
    PeerName(String),
    Pump { id: u64, generation: u64, end: PumpEnd },
}

enum PumpEnd {
    /// Everything and `Done` sent: waiting for the peer's verdict.
    Sent,
    /// The link went away (the transfer resumes on the next one).
    Lost,
    Failed(String),
}

/// Handle to an engine (cheap to clone). Dropping every handle stops it.
#[derive(Clone)]
pub struct Engine {
    tx: mpsc::UnboundedSender<Cmd>,
    snap: watch::Receiver<Snapshot>,
}

fn new_id() -> u64 {
    rand::random::<u64>() >> 11
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Engine {
    /// Starts an engine (needs a tokio runtime). `max_size`: the largest
    /// file accepted; `peer`: how notes name the other side ("the PC").
    pub fn new(host: Arc<dyn Host>, max_size: u64, peer: &str) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let (snap_tx, snap) = watch::channel(Snapshot::default());
        let actor = Actor {
            host,
            peer: peer.to_string(),
            link: None,
            peer_ready: false,
            peer_max: 0,
            max_size,
            outs: VecDeque::new(),
            ins: HashMap::new(),
            history: VecDeque::new(),
            texts_seen: VecDeque::new(),
            tx: tx.downgrade(),
            snap: snap_tx,
            dirty: false,
            last_pub: Instant::now(),
            pump_gen: 0,
        };
        tokio::spawn(actor.run(rx));
        Self { tx, snap }
    }

    fn cmd(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }

    /// The session to the peer (a trusted one), or `None` when it ended.
    pub fn set_link(&self, link: Option<Arc<dyn Link>>) {
        self.cmd(Cmd::Link(link));
    }

    /// A message from the peer.
    pub fn peer(&self, m: FileMsg) {
        self.cmd(Cmd::Peer(m));
    }

    /// Queues `file` (`size` bytes) for the peer. `path`: what lists show
    /// as its place here; `cleanup`: a staged copy to delete once it ends.
    pub fn send_file(&self, file: File, name: &str, size: u64, mime: &str, path: &str, cleanup: Option<PathBuf>) -> u64 {
        let id = new_id();
        self.cmd(Cmd::SendFile {
            id,
            file,
            name: name.to_string(),
            size,
            mime: mime.to_string(),
            path: path.to_string(),
            cleanup,
        });
        id
    }

    /// Sends a text or link (queued while the peer isn't there).
    pub fn send_text(&self, text: &str) -> u64 {
        let id = new_id();
        self.cmd(Cmd::SendText { id, text: text.to_string() });
        id
    }

    /// Accepts an offer the host [`Decision::Ask`]ed about.
    pub fn accept(&self, id: u64, file: File, path: &str) {
        self.cmd(Cmd::Accept { id, file, path: path.to_string() });
    }

    pub fn decline(&self, id: u64, reason: &str) {
        self.cmd(Cmd::Decline { id, reason: reason.to_string() });
    }

    /// Stops a transfer either way (the peer is told).
    pub fn cancel(&self, id: u64) {
        self.cmd(Cmd::Cancel { id });
    }

    /// Forgets finished transfers.
    pub fn clear(&self) {
        self.cmd(Cmd::Clear);
    }

    pub fn set_max_size(&self, bytes: u64) {
        self.cmd(Cmd::MaxSize(bytes));
    }

    pub fn set_peer_name(&self, name: &str) {
        self.cmd(Cmd::PeerName(name.to_string()));
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snap.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<Snapshot> {
        self.snap.clone()
    }
}

struct Out {
    t: Transfer,
    file: Option<File>,
    text: Option<String>,
    cleanup: Option<PathBuf>,
    offered: bool,
    /// A pump has started since it was queued (a pipe can't go back).
    pumped: bool,
    acked: Option<watch::Sender<u64>>,
    pump: Option<(u64, JoinHandle<()>)>,
    since: Option<(Instant, u64)>,
}

impl Out {
    fn stop_pump(&mut self) {
        if let Some((_, h)) = self.pump.take() {
            h.abort();
        }
        self.acked = None;
    }
}

struct In {
    t: Transfer,
    file: Option<File>,
    hasher: Sha256,
    written: u64,
    unacked: u64,
    /// The `written` we last asked the sender to resume from (a gap).
    resync: Option<u64>,
    /// Given up unless the peer offers it again by then.
    deadline: Option<Instant>,
    since: Option<(Instant, u64)>,
}

struct Actor {
    host: Arc<dyn Host>,
    peer: String,
    link: Option<Arc<dyn Link>>,
    peer_ready: bool,
    peer_max: u64,
    max_size: u64,
    outs: VecDeque<Out>,
    ins: HashMap<u64, In>,
    history: VecDeque<Transfer>,
    texts_seen: VecDeque<u64>,
    tx: mpsc::WeakUnboundedSender<Cmd>,
    snap: watch::Sender<Snapshot>,
    dirty: bool,
    last_pub: Instant,
    pump_gen: u64,
}

impl Actor {
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Cmd>) {
        loop {
            let deadline = self.ins.values().filter_map(|i| i.deadline).min();
            let publish_at = self.dirty.then(|| self.last_pub + PUBLISH_EVERY);
            let wake = [deadline, publish_at].into_iter().flatten().min();
            tokio::select! {
                c = rx.recv() => match c {
                    Some(c) => self.on_cmd(c).await,
                    None => break,
                },
                _ = tokio::time::sleep_until(wake.unwrap_or_else(Instant::now)), if wake.is_some() => {
                    self.expire();
                    self.publish(false);
                }
            }
        }
        for o in &mut self.outs {
            o.stop_pump();
        }
    }

    // ---- commands ----------------------------------------------------------------

    async fn on_cmd(&mut self, c: Cmd) {
        match c {
            Cmd::Link(link) => {
                self.peer_ready = false;
                for o in &mut self.outs {
                    o.stop_pump();
                    o.offered = false;
                    if o.t.status == Status::Active || o.t.status == Status::Waiting {
                        o.t.status = Status::Waiting;
                        o.t.note = format!("Waiting for {}", self.peer);
                        o.since = None;
                    }
                }
                for i in self.ins.values_mut() {
                    i.deadline = None;
                    if i.t.status == Status::Active {
                        i.t.status = Status::Waiting;
                        i.t.note = format!("Interrupted: carries on when {} is back", self.peer);
                        i.since = None;
                    }
                }
                self.link = link;
                if self.link.is_some() {
                    self.ctl(FileMsg::Ready { max_size: self.max_size }).await;
                }
                self.publish(true);
            }
            Cmd::Peer(m) => self.on_peer(m).await,
            Cmd::SendFile { id, file, name, size, mime, path, cleanup } => {
                let queued = self.outs.iter().any(|o| o.text.is_none());
                self.outs.push_back(Out {
                    t: Transfer {
                        id,
                        outgoing: true,
                        name,
                        size,
                        mime,
                        done: 0,
                        status: if queued { Status::Queued } else { Status::Waiting },
                        note: if queued { String::new() } else { format!("Waiting for {}", self.peer) },
                        path,
                        text: None,
                        at: unix_now(),
                        rate: 0,
                    },
                    file: Some(file),
                    text: None,
                    cleanup,
                    offered: false,
                    pumped: false,
                    acked: None,
                    pump: None,
                    since: None,
                });
                self.kick().await;
                self.publish(true);
            }
            Cmd::SendText { id, text } => {
                self.outs.push_back(Out {
                    t: Transfer {
                        id,
                        outgoing: true,
                        name: String::new(),
                        size: text.len() as u64,
                        mime: "text/plain".into(),
                        done: 0,
                        status: Status::Waiting,
                        note: format!("Waiting for {}", self.peer),
                        path: String::new(),
                        text: Some(text.clone()),
                        at: unix_now(),
                        rate: 0,
                    },
                    file: None,
                    text: Some(text),
                    cleanup: None,
                    offered: false,
                    pumped: false,
                    acked: None,
                    pump: None,
                    since: None,
                });
                self.kick().await;
                self.publish(true);
            }
            Cmd::Accept { id, file, path } => {
                let ready = self.link.is_some() && self.peer_ready;
                match self.ins.get_mut(&id) {
                    Some(i) if i.t.status == Status::Asking => {
                        i.file = Some(file);
                        i.t.path = path;
                        if ready {
                            i.t.status = Status::Active;
                            i.t.note.clear();
                            i.since = Some((Instant::now(), 0));
                            self.ctl(FileMsg::Accept { id, offset: 0 }).await;
                        } else {
                            i.t.status = Status::Waiting;
                            i.t.note = format!("Waiting for {}", self.peer);
                        }
                    }
                    _ => {
                        // Gone meanwhile (cancelled by the peer): drop the file made for it.
                        drop(file);
                        let t = Transfer {
                            id,
                            outgoing: false,
                            name: String::new(),
                            size: 0,
                            mime: String::new(),
                            done: 0,
                            status: Status::Cancelled,
                            note: String::new(),
                            path,
                            text: None,
                            at: unix_now(),
                            rate: 0,
                        };
                        self.host.discard(&t);
                    }
                }
                self.publish(true);
            }
            Cmd::Decline { id, reason } => {
                if self.ins.contains_key(&id) {
                    self.ctl(FileMsg::Decline { id, reason: reason.clone() }).await;
                    self.finish_in(id, Status::Cancelled, &reason);
                }
            }
            Cmd::Cancel { id } => {
                if let Some(o) = self.outs.iter().find(|o| o.t.id == id) {
                    if o.offered {
                        self.ctl(FileMsg::Cancel { id, reason: CANCELLED.into() }).await;
                    }
                    self.finish_out(id, Status::Cancelled, "").await;
                } else if self.ins.contains_key(&id) {
                    self.ctl(FileMsg::Decline { id, reason: CANCELLED.into() }).await;
                    self.finish_in(id, Status::Cancelled, "");
                }
            }
            Cmd::Clear => {
                self.history.clear();
                self.publish(true);
            }
            Cmd::MaxSize(n) => {
                if n != self.max_size {
                    self.max_size = n;
                    if self.link.is_some() {
                        self.ctl(FileMsg::Ready { max_size: n }).await;
                    }
                }
            }
            Cmd::PeerName(n) => self.peer = n,
            Cmd::Pump { id, generation, end } => self.on_pump(id, generation, end).await,
        }
    }

    // ---- from the peer ------------------------------------------------------------

    async fn on_peer(&mut self, m: FileMsg) {
        if !matches!(m, FileMsg::Chunk { .. } | FileMsg::Ack { .. }) {
            debug!(?m, linked = self.link.is_some(), ready = self.peer_ready, "file message");
        }
        match m {
            FileMsg::Ready { max_size } => {
                // Only on a link of ours (a Ready that came before it, e.g.
                // before the phone's Welcome, is answered once it's there).
                if self.link.is_none() {
                    return;
                }
                let first = !self.peer_ready;
                self.peer_ready = true;
                self.peer_max = max_size;
                if first {
                    // Answer, in case ours went out before the peer listened.
                    self.ctl(FileMsg::Ready { max_size: self.max_size }).await;
                    // Whatever we were receiving should be offered again soon.
                    let by = Instant::now() + RESUME_GRACE;
                    for i in self.ins.values_mut() {
                        if matches!(i.t.status, Status::Waiting | Status::Asking) {
                            i.deadline = Some(by);
                        }
                    }
                }
                self.kick().await;
                self.publish(true);
            }
            FileMsg::Offer { id, name, size, mime } => self.on_offer(id, name, size, mime).await,
            FileMsg::Accept { id, offset } => {
                let Some(link) = self.link.clone() else { return };
                let Some(o) = self.outs.iter_mut().find(|o| o.t.id == id && o.offered) else {
                    return;
                };
                if offset > o.t.size {
                    self.ctl(FileMsg::Cancel { id, reason: "Bad offset".into() }).await;
                    return self.finish_out(id, Status::Failed, "The other side asked for a bad offset").await;
                }
                // A seekable file can go back; a pipe only starts once.
                let Some(file) = o.file.as_ref().and_then(|f| f.try_clone().ok()) else {
                    self.ctl(FileMsg::Cancel { id, reason: "Can't read the file".into() }).await;
                    return self.finish_out(id, Status::Failed, "Can't read the file any more").await;
                };
                o.stop_pump();
                self.pump_gen += 1;
                let generation = self.pump_gen;
                let (acked_tx, acked_rx) = watch::channel(offset);
                let tx = self.tx.clone();
                let (size, fresh) = (o.t.size, !o.pumped);
                o.pumped = true;
                o.acked = Some(acked_tx);
                o.t.status = Status::Active;
                o.t.note.clear();
                o.t.done = offset;
                o.since = Some((Instant::now(), offset));
                o.pump = Some((
                    generation,
                    tokio::spawn(async move {
                        let end = pump(link, file, id, size, offset, fresh, acked_rx).await;
                        if let Some(tx) = tx.upgrade() {
                            let _ = tx.send(Cmd::Pump { id, generation, end });
                        }
                    }),
                ));
                info!(id, offset, size, "file transfer: sending");
                self.publish(true);
            }
            FileMsg::Ack { id, offset } => {
                if let Some(o) = self.outs.iter_mut().find(|o| o.t.id == id) {
                    o.t.done = offset.min(o.t.size);
                    if let Some(a) = &o.acked {
                        a.send_replace(o.t.done);
                    }
                    self.publish(false);
                }
            }
            FileMsg::Decline { id, reason } => {
                if self.outs.iter().any(|o| o.t.id == id) {
                    let st = if reason == CANCELLED { Status::Cancelled } else { Status::Failed };
                    let note = if reason == CANCELLED { format!("Cancelled on {}", self.peer) } else { reason };
                    self.finish_out(id, st, &note).await;
                }
            }
            FileMsg::Finished { id, ok, reason } => {
                if self.outs.iter().any(|o| o.t.id == id) {
                    if ok {
                        info!(id, "file transfer: sent and saved");
                    }
                    self.finish_out(id, if ok { Status::Done } else { Status::Failed }, &reason).await;
                }
            }
            FileMsg::Chunk { id, offset, data } => self.on_chunk(id, offset, &data).await,
            FileMsg::Done { id, sha256 } => self.on_done(id, sha256).await,
            FileMsg::Cancel { id, reason } => {
                if self.ins.contains_key(&id) {
                    let note = if reason == CANCELLED { format!("Cancelled on {}", self.peer) } else { reason };
                    self.finish_in(id, Status::Cancelled, &note);
                }
            }
            FileMsg::Text { id, text } => {
                if self.texts_seen.contains(&id) {
                    return;
                }
                self.texts_seen.push_back(id);
                if self.texts_seen.len() > 64 {
                    self.texts_seen.pop_front();
                }
                // Texts are for the clipboard: a sane size only.
                let text: String = text.chars().take(1 << 20).collect();
                self.host.text(id, &text);
                self.push_history(Transfer {
                    id,
                    outgoing: false,
                    name: String::new(),
                    size: text.len() as u64,
                    mime: "text/plain".into(),
                    done: text.len() as u64,
                    status: Status::Done,
                    note: String::new(),
                    path: String::new(),
                    text: Some(text),
                    at: unix_now(),
                    rate: 0,
                });
                self.publish(true);
            }
        }
    }

    async fn on_offer(&mut self, id: u64, name: String, size: u64, mime: String) {
        // The same transfer again (the link came back): carry on.
        if let Some(i) = self.ins.get_mut(&id) {
            i.deadline = None;
            if i.file.is_some() && i.written <= size && i.t.size == size {
                i.t.status = Status::Active;
                i.t.note.clear();
                i.resync = None;
                i.since = Some((Instant::now(), i.written));
                let offset = i.written;
                info!(id, offset, "file transfer: resuming");
                self.ctl(FileMsg::Accept { id, offset }).await;
                self.publish(true);
            }
            return; // still asking the user, or nothing to do
        }
        if let Some(h) = self.history.iter().find(|t| t.id == id && !t.outgoing) {
            // Finished here, but the verdict was lost with the old link.
            let (ok, reason) = (h.status == Status::Done, h.note.clone());
            let m = if ok {
                FileMsg::Finished { id, ok, reason: String::new() }
            } else {
                FileMsg::Decline { id, reason: if reason.is_empty() { CANCELLED.into() } else { reason } }
            };
            self.ctl(m).await;
            return;
        }
        let name = crate::name::sanitize(&name);
        let mime: String = mime.chars().filter(|c| !c.is_control()).take(100).collect();
        let mut t = Transfer {
            id,
            outgoing: false,
            name,
            size,
            mime,
            done: 0,
            status: Status::Asking,
            note: String::new(),
            path: String::new(),
            text: None,
            at: unix_now(),
            rate: 0,
        };
        if size > self.max_size {
            let reason = format!("Too big: the limit is {}", human(self.max_size));
            self.ctl(FileMsg::Decline { id, reason: reason.clone() }).await;
            t.status = Status::Failed;
            t.note = reason;
            self.push_history(t);
            return self.publish(true);
        }
        let offered = Offered { id, name: t.name.clone(), size, mime: t.mime.clone() };
        let mut i = In {
            t,
            file: None,
            hasher: Sha256::new(),
            written: 0,
            unacked: 0,
            resync: None,
            deadline: None,
            since: None,
        };
        match self.host.offer(&offered) {
            Decision::Accept { file, path } => {
                i.file = Some(file);
                i.t.path = path;
                i.t.status = Status::Active;
                i.since = Some((Instant::now(), 0));
                self.ins.insert(id, i);
                info!(id, size, "file transfer: receiving");
                self.ctl(FileMsg::Accept { id, offset: 0 }).await;
            }
            Decision::Decline(reason) => {
                self.ctl(FileMsg::Decline { id, reason: reason.clone() }).await;
                i.t.status = Status::Failed;
                i.t.note = reason;
                self.push_history(i.t);
            }
            Decision::Ask => {
                i.t.note = "Waiting for you to accept".into();
                self.ins.insert(id, i);
            }
        }
        self.publish(true);
    }

    async fn on_chunk(&mut self, id: u64, offset: u64, data: &[u8]) {
        let Some(i) = self.ins.get_mut(&id) else { return };
        if i.t.status != Status::Active {
            return;
        }
        if offset != i.written {
            // A duplicate (ignored), or a gap: ask once to resume from here.
            if offset > i.written && i.resync != Some(i.written) {
                i.resync = Some(i.written);
                let offset = i.written;
                warn!(id, offset, "file transfer: gap; asking to resume");
                self.ctl(FileMsg::Accept { id, offset }).await;
            }
            return;
        }
        if i.written + data.len() as u64 > i.t.size {
            self.ctl(FileMsg::Decline { id, reason: "More data than offered".into() }).await;
            return self.finish_in(id, Status::Failed, "The other side sent more than it offered");
        }
        let Some(f) = i.file.as_mut() else { return };
        if let Err(e) = f.write_all(data) {
            let reason = format!("Couldn't save the file: {e}");
            self.ctl(FileMsg::Decline { id, reason: reason.clone() }).await;
            return self.finish_in(id, Status::Failed, &reason);
        }
        i.hasher.update(data);
        i.written += data.len() as u64;
        i.t.done = i.written;
        i.unacked += data.len() as u64;
        if i.unacked >= ACK_EVERY || i.written == i.t.size {
            i.unacked = 0;
            let offset = i.written;
            self.ctl(FileMsg::Ack { id, offset }).await;
        }
        self.publish(false);
    }

    async fn on_done(&mut self, id: u64, sha256: [u8; 32]) {
        let Some(i) = self.ins.get_mut(&id) else { return };
        if i.t.status != Status::Active {
            return;
        }
        let complete = i.written == i.t.size;
        let digest: [u8; 32] = std::mem::take(&mut i.hasher).finalize().into();
        let mut file = i.file.take();
        let synced = file.as_mut().map(|f| f.sync_all());
        drop(file);
        let fail = if !complete {
            Some("The file arrived incomplete".to_string())
        } else if digest != sha256 {
            Some("The file arrived damaged (checksum mismatch)".to_string())
        } else if let Some(Err(e)) = synced {
            Some(format!("Couldn't save the file: {e}"))
        } else {
            None
        };
        if let Some(reason) = fail {
            warn!(id, %reason, "file transfer failed");
            self.ctl(FileMsg::Finished { id, ok: false, reason: reason.clone() }).await;
            return self.finish_in(id, Status::Failed, &reason);
        }
        let t = i.t.clone();
        match self.host.received(&t) {
            Ok(path) => {
                info!(id, size = t.size, "file transfer: received and verified");
                self.ctl(FileMsg::Finished { id, ok: true, reason: String::new() }).await;
                if let Some(mut i) = self.ins.remove(&id) {
                    i.t.path = path;
                    i.t.status = Status::Done;
                    i.t.note.clear();
                    i.t.rate = 0;
                    self.push_history(i.t);
                }
                self.publish(true);
            }
            Err(reason) => {
                self.ctl(FileMsg::Finished { id, ok: false, reason: reason.clone() }).await;
                if let Some(mut i) = self.ins.remove(&id) {
                    i.t.status = Status::Failed;
                    i.t.note = reason;
                    self.push_history(i.t);
                }
                self.publish(true);
            }
        }
    }

    // ---- outgoing ------------------------------------------------------------------

    /// Sends what can go now: texts, and the next file if none is under way.
    async fn kick(&mut self) {
        if self.link.is_none() || !self.peer_ready {
            return;
        }
        // Texts go at once.
        let texts: Vec<(u64, String)> = self
            .outs
            .iter()
            .filter_map(|o| o.text.clone().map(|t| (o.t.id, t)))
            .collect();
        for (id, text) in texts {
            if self.ctl(FileMsg::Text { id, text }).await {
                self.finish_out(id, Status::Done, "").await;
            }
        }
        // One file at a time, in order.
        let Some(o) = self.outs.iter_mut().find(|o| o.text.is_none()) else { return };
        if o.offered {
            return;
        }
        if self.peer_max > 0 && o.t.size > self.peer_max {
            let (id, note) = (o.t.id, format!("Too big for {}: the limit there is {}", self.peer, human(self.peer_max)));
            return Box::pin(self.finish_out(id, Status::Failed, &note)).await;
        }
        o.offered = true;
        o.t.status = Status::Waiting;
        o.t.note = format!("Waiting for {} to accept", self.peer);
        let fid = o.t.id;
        let m = FileMsg::Offer { id: fid, name: o.t.name.clone(), size: o.t.size, mime: o.t.mime.clone() };
        for q in self.outs.iter_mut() {
            if q.t.id != fid && q.text.is_none() && q.t.status != Status::Queued {
                q.t.status = Status::Queued;
                q.t.note.clear();
            }
        }
        self.ctl(m).await;
    }

    async fn on_pump(&mut self, id: u64, generation: u64, end: PumpEnd) {
        let Some(o) = self.outs.iter_mut().find(|o| o.t.id == id) else { return };
        if o.pump.as_ref().map(|p| p.0) != Some(generation) {
            return; // an old pump
        }
        o.pump = None;
        match end {
            PumpEnd::Sent => {
                o.t.note = "Checking…".into();
                self.publish(true);
            }
            PumpEnd::Lost => {
                debug!(id, "file transfer: link lost while sending");
            }
            PumpEnd::Failed(reason) => {
                self.ctl(FileMsg::Cancel { id, reason: reason.clone() }).await;
                self.finish_out(id, Status::Failed, &reason).await;
            }
        }
    }

    async fn finish_out(&mut self, id: u64, status: Status, note: &str) {
        let Some(pos) = self.outs.iter().position(|o| o.t.id == id) else { return };
        let mut o = self.outs.remove(pos).expect("found");
        o.stop_pump();
        o.file = None;
        o.t.status = status;
        o.t.note = note.to_string();
        o.t.rate = 0;
        if status == Status::Done {
            o.t.done = o.t.size;
        }
        if o.text.is_none() {
            self.host.sent(&o.t, status == Status::Done);
        }
        if let Some(p) = o.cleanup.take() {
            let _ = std::fs::remove_file(p);
        }
        self.push_history(o.t);
        Box::pin(self.kick()).await;
        self.publish(true);
    }

    fn finish_in(&mut self, id: u64, status: Status, note: &str) {
        let Some(mut i) = self.ins.remove(&id) else { return };
        let accepted = i.file.take().is_some() || i.written > 0 || i.t.status != Status::Asking;
        i.t.status = status;
        i.t.note = note.to_string();
        i.t.rate = 0;
        if accepted {
            self.host.discard(&i.t);
        }
        self.push_history(i.t);
        self.publish(true);
    }

    /// Half-received files the peer didn't come back for.
    fn expire(&mut self) {
        let now = Instant::now();
        let gone: Vec<u64> = self
            .ins
            .values()
            .filter(|i| i.deadline.is_some_and(|d| d <= now))
            .map(|i| i.t.id)
            .collect();
        for id in gone {
            let note = format!("{} stopped sending it", capitalize(&self.peer));
            self.finish_in(id, Status::Failed, &note);
        }
    }

    // ---- plumbing --------------------------------------------------------------------

    /// A control message to the peer (false: no link, or it's gone).
    async fn ctl(&self, m: FileMsg) -> bool {
        match &self.link {
            Some(l) => l.send(m).await,
            None => false,
        }
    }

    fn push_history(&mut self, t: Transfer) {
        self.history.push_back(t);
        while self.history.len() > HISTORY {
            self.history.pop_front();
        }
    }

    fn publish(&mut self, now: bool) {
        if !now && self.last_pub.elapsed() < PUBLISH_EVERY {
            self.dirty = true;
            return;
        }
        self.dirty = false;
        self.last_pub = Instant::now();
        let rate = |since: Option<(Instant, u64)>, done: u64| match since {
            Some((at, from)) if at.elapsed() > Duration::from_millis(300) => {
                (done.saturating_sub(from) as f64 / at.elapsed().as_secs_f64()) as u64
            }
            _ => 0,
        };
        let mut transfers: Vec<Transfer> = Vec::new();
        for o in &self.outs {
            let mut t = o.t.clone();
            if t.status == Status::Active {
                t.rate = rate(o.since, t.done);
            }
            transfers.push(t);
        }
        let mut ins: Vec<&In> = self.ins.values().collect();
        ins.sort_by_key(|i| (i.t.at, i.t.id));
        for i in ins {
            let mut t = i.t.clone();
            if t.status == Status::Active {
                t.rate = rate(i.since, t.done);
            }
            transfers.push(t);
        }
        transfers.extend(self.history.iter().rev().cloned());
        let s = Snapshot { ready: self.link.is_some() && self.peer_ready, peer_max: self.peer_max, transfers };
        self.host.changed(&s);
        self.snap.send_replace(s);
    }
}

/// Reads the file from `offset` and sends it, `WINDOW` at most ahead of the
/// receiver's acks; then `Done` with the SHA-256 of the whole file (the
/// part before `offset` is read again for that).
async fn pump(
    link: Arc<dyn Link>,
    file: File,
    id: u64,
    size: u64,
    offset: u64,
    fresh: bool,
    mut acked: watch::Receiver<u64>,
) -> PumpEnd {
    let mut f = tokio::fs::File::from_std(file);
    // A pipe can't seek: fine for its first (and only) run from 0.
    if f.seek(SeekFrom::Start(0)).await.is_err() && !(fresh && offset == 0) {
        return PumpEnd::Failed("This file can't be resumed".into());
    }
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut pos = 0u64;
    while pos < offset {
        let want = CHUNK.min((offset - pos) as usize);
        match read_full(&mut f, &mut buf[..want]).await {
            Ok(0) => return PumpEnd::Failed("The file got shorter".into()),
            Ok(n) => {
                hasher.update(&buf[..n]);
                pos += n as u64;
            }
            Err(e) => return PumpEnd::Failed(format!("Couldn't read the file: {e}")),
        }
    }
    while pos < size {
        while pos.saturating_sub(*acked.borrow_and_update()) >= WINDOW {
            if acked.changed().await.is_err() {
                return PumpEnd::Lost;
            }
        }
        let want = CHUNK.min((size - pos) as usize);
        let n = match read_full(&mut f, &mut buf[..want]).await {
            Ok(0) => return PumpEnd::Failed("The file changed while it was being sent".into()),
            Ok(n) => n,
            Err(e) => return PumpEnd::Failed(format!("Couldn't read the file: {e}")),
        };
        hasher.update(&buf[..n]);
        let data = bytes::Bytes::copy_from_slice(&buf[..n]);
        if !link.send_bulk(FileMsg::Chunk { id, offset: pos, data }).await {
            return PumpEnd::Lost;
        }
        pos += n as u64;
    }
    let sha256: [u8; 32] = hasher.finalize().into();
    if !link.send_bulk(FileMsg::Done { id, sha256 }).await {
        return PumpEnd::Lost;
    }
    PumpEnd::Sent
}

async fn read_full(f: &mut tokio::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]).await? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// 4 GiB, 512 MB, 12 KB.
pub fn human(n: u64) -> String {
    const GIB: u64 = 1 << 30;
    const MIB: u64 = 1 << 20;
    if n >= GIB && n.is_multiple_of(GIB) {
        format!("{} GB", n / GIB)
    } else if n >= GIB {
        format!("{:.1} GB", n as f64 / GIB as f64)
    } else if n >= MIB {
        format!("{} MB", n / MIB)
    } else {
        format!("{} KB", n.div_ceil(1024))
    }
}

#[cfg(test)]
mod tests;
