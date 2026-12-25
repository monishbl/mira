use crate::config::LinkConfig;
use crate::error::LinkError;
use crate::frame::{Frame, PROTOCOL_VERSION, PathKind, Resume, SessionId, Token};
use crate::path::PathHandle;
use bytes::Bytes;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::{debug, info, warn};

/// What a session reports to the application.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Reliable message, exactly once and in order.
    Message(Bytes),
    /// Best-effort datagram.
    Datagram {
        stream: u8,
        payload: Bytes,
    },
    PathUp(PathKind),
    PathDown(PathKind),
    /// The path now carrying traffic. `None` = no path, session is lingering.
    ActivePath(Option<PathKind>),
    Closed(CloseReason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseReason {
    /// Closed by this side.
    Local,
    /// Closed by the peer.
    Remote,
    /// No path came back within `linger`.
    Expired,
    /// The peer refused to resume (it no longer knows the session).
    Rejected(String),
}

/// Bounded, but the session never waits on it: a slow consumer can't
/// stall heartbeats. A datagram that doesn't fit is dropped (best effort
/// anyway); a reliable message that doesn't fit closes the session, since
/// a consumer [EVENTS_CAP] events behind is stuck, and an unbounded queue
/// would only grow until the daemon runs out of memory.
pub type Events = mpsc::Receiver<Event>;

/// Room for bursts: an app update's chunks, a long touchpad drag while the
/// consumer does something slow.
pub const EVENTS_CAP: usize = 4096;

#[derive(Debug, Clone)]
pub struct PathInfo {
    pub kind: PathKind,
    pub up: bool,
    pub active: bool,
    pub rtt: Option<Duration>,
    /// How long ago this path last received a frame (data, ack or ping:
    /// any frame that came through the path's transport, which on a
    /// secured path means it decrypted under the peer's key). Monotonic,
    /// so it doesn't count time the PC spent suspended: see `last_rx_at`.
    pub last_rx_ago: Duration,
    /// When that was, by the wall clock (counts suspend; may jump with the
    /// clock). Callers that need "heard from the peer within N seconds"
    /// should check both.
    pub last_rx_at: std::time::SystemTime,
}

#[derive(Debug, Clone)]
pub struct Stats {
    pub session_id: SessionId,
    pub paths: Vec<PathInfo>,
    pub active: Option<PathKind>,
    pub unacked_frames: usize,
    pub unacked_bytes: usize,
    pub tx_seq: u64,
    pub rx_seq: u64,
}

/// Resolves when a path attached with [`SessionHandle::attach`] is gone.
pub struct PathWatch(oneshot::Receiver<()>);

impl PathWatch {
    pub async fn closed(self) {
        let _ = self.0.await;
    }
}

pub(crate) enum AttachMode {
    /// Server side: Hello already received, reply with Welcome.
    SendWelcome { peer_last_rx: u64, resumed: bool },
    /// Client side, extra path: send Hello(resume), wait for Welcome.
    SendHello,
    /// Client side, first path: handshake already done.
    Established { peer_last_rx: u64 },
}

pub(crate) enum Cmd {
    Attach {
        path: PathHandle,
        kind: PathKind,
        mode: AttachMode,
        watch: Option<oneshot::Sender<()>>,
    },
    Datagram {
        stream: u8,
        payload: Bytes,
    },
    Stats(oneshot::Sender<Stats>),
    Close,
}

/// Cheap, cloneable handle to a running session.
#[derive(Clone)]
pub struct SessionHandle {
    id: SessionId,
    cmd: mpsc::Sender<Cmd>,
    data: mpsc::Sender<Outgoing>,
    bulk: mpsc::Sender<Bytes>,
}

/// A reliable message and, for one that is pointless late, its deadline.
type Outgoing = (Bytes, Option<Instant>);

impl SessionHandle {
    pub fn id(&self) -> SessionId {
        self.id
    }

    /// Reliable send. Waits while too much data is unacked (back-pressure).
    pub async fn send(&self, payload: impl Into<Bytes>) -> Result<(), LinkError> {
        self.data
            .send((payload.into(), None))
            .await
            .map_err(|_| LinkError::Closed)
    }

    /// Reliable send of something that must not happen late (a button
    /// press, a key): delivered in order like [`Self::send`], but not sent
    /// at all while no path answers, and not repeated on another path once
    /// it is older than `ttl`. The peer's application never hears of one
    /// that was given up.
    pub async fn send_expiring(&self, payload: impl Into<Bytes>, ttl: Duration) -> Result<(), LinkError> {
        self.data
            .send((payload.into(), Some(Instant::now() + ttl)))
            .await
            .map_err(|_| LinkError::Closed)
    }

    /// Reliable, low-priority send (file transfers): same ordering and
    /// delivery guarantees as [`Self::send`] among bulk messages, but a
    /// bulk message only goes out while no [`Self::send`] message is
    /// waiting and less than `max_bulk_unacked_bytes` is in flight, so
    /// input and controls overtake it. Waits (back-pressure) meanwhile, and
    /// while no path is up. A [`Self::send`] message may overtake bulk
    /// messages queued before it.
    pub async fn send_bulk(&self, payload: impl Into<Bytes>) -> Result<(), LinkError> {
        self.bulk
            .send(payload.into())
            .await
            .map_err(|_| LinkError::Closed)
    }

    /// Best-effort send. Silently dropped if no path is ready or queues are full.
    pub fn send_datagram(&self, stream: u8, payload: impl Into<Bytes>) {
        let _ = self.cmd.try_send(Cmd::Datagram {
            stream,
            payload: payload.into(),
        });
    }

    /// Client side: attach another path (e.g. Wi-Fi next to USB, or a
    /// reconnect after a drop). Resolves to a watch that fires when it dies.
    pub async fn attach(&self, path: PathHandle, kind: PathKind) -> Result<PathWatch, LinkError> {
        self.attach_with(path, kind, AttachMode::SendHello).await
    }

    pub(crate) async fn attach_with(
        &self,
        path: PathHandle,
        kind: PathKind,
        mode: AttachMode,
    ) -> Result<PathWatch, LinkError> {
        let (tx, rx) = oneshot::channel();
        self.cmd
            .send(Cmd::Attach {
                path,
                kind,
                mode,
                watch: Some(tx),
            })
            .await
            .map_err(|_| LinkError::Closed)?;
        Ok(PathWatch(rx))
    }

    pub async fn stats(&self) -> Result<Stats, LinkError> {
        let (tx, rx) = oneshot::channel();
        self.cmd
            .send(Cmd::Stats(tx))
            .await
            .map_err(|_| LinkError::Closed)?;
        rx.await.map_err(|_| LinkError::Closed)
    }

    pub async fn close(&self) {
        let _ = self.cmd.send(Cmd::Close).await;
    }

    pub fn is_closed(&self) -> bool {
        self.cmd.is_closed()
    }
}

/// `changes` is bumped when the session's active path changes or it
/// closes (the server's [crate::Server::changes]).
pub(crate) fn spawn(
    id: SessionId,
    token: Token,
    cfg: LinkConfig,
    changes: Option<std::sync::Arc<tokio::sync::watch::Sender<u64>>>,
) -> (SessionHandle, Events) {
    let (cmd_tx, cmd_rx) = mpsc::channel(256);
    let (data_tx, data_rx) = mpsc::channel(256);
    // Short: a bulk message waiting here isn't in anyone's way.
    let (bulk_tx, bulk_rx) = mpsc::channel(2);
    let (ev_tx, ev_rx) = mpsc::channel(EVENTS_CAP);
    let (in_tx, in_rx) = mpsc::channel(1024);
    let actor = Actor {
        linger_deadline: Some(Instant::now() + cfg.linger),
        cfg,
        id,
        token,
        next_seq: 1,
        unacked: VecDeque::new(),
        sent_at: VecDeque::new(),
        unacked_bytes: 0,
        peer_acked: 0,
        rx_seq: 0,
        reorder: BTreeMap::new(),
        reorder_bytes: 0,
        ack_due: None,
        last_tick: Instant::now(),
        paths: HashMap::new(),
        next_path_id: 0,
        active: None,
        inbound_tx: in_tx,
        inbound_rx: in_rx,
        cmd_rx,
        data_rx,
        data_open: true,
        bulk_rx,
        bulk_open: true,
        events: ev_tx,
        overflowed: std::cell::Cell::new(false),
        changes,
        closed: None,
    };
    tokio::spawn(actor.run());
    (
        SessionHandle {
            id,
            cmd: cmd_tx,
            data: data_tx,
            bulk: bulk_tx,
        },
        ev_rx,
    )
}

type PathId = u64;

/// The timer's work is done at most this often.
const MIN_SLEEP: Duration = Duration::from_millis(1);

/// Why a path went down when its transport ended (vs. a heartbeat timeout).
const CLOSED: &str = "transport closed";

struct PathState {
    kind: PathKind,
    tx: mpsc::Sender<Frame>,
    up: bool,
    created: Instant,
    up_since: Instant,
    last_rx: Instant,
    /// [`Self::last_rx`] by the wall clock (see [`PathInfo::last_rx_at`]).
    last_rx_wall: std::time::SystemTime,
    last_ping: Instant,
    ping: Option<(u64, Instant)>,
    rtt: Option<Duration>,
    reader: JoinHandle<()>,
    _watch: Option<oneshot::Sender<()>>,
}

impl Drop for PathState {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

struct Actor {
    cfg: LinkConfig,
    id: SessionId,
    token: Token,

    next_seq: u64,
    /// (seq, payload, deadline): see [`SessionHandle::send_expiring`].
    unacked: VecDeque<(u64, Bytes, Option<Instant>)>,
    /// When each unacked message was first sent (seq, time): the bulk lane
    /// waits while the oldest is too old (see `LinkConfig::bulk_max_delay`).
    sent_at: VecDeque<(u64, Instant)>,
    unacked_bytes: usize,
    peer_acked: u64,

    rx_seq: u64,
    reorder: BTreeMap<u64, Bytes>,
    /// Bytes held in `reorder` (capped: a peer can't make us buffer more
    /// than its own send window allows).
    reorder_bytes: usize,
    /// An ack is owed by then (unless a message carries it first).
    ack_due: Option<Instant>,
    /// When [`Actor::on_tick`] last ran.
    last_tick: Instant,

    paths: HashMap<PathId, PathState>,
    next_path_id: PathId,
    active: Option<PathId>,
    linger_deadline: Option<Instant>,

    inbound_tx: mpsc::Sender<(PathId, Option<Frame>)>,
    inbound_rx: mpsc::Receiver<(PathId, Option<Frame>)>,
    cmd_rx: mpsc::Receiver<Cmd>,
    data_rx: mpsc::Receiver<Outgoing>,
    data_open: bool,
    bulk_rx: mpsc::Receiver<Bytes>,
    bulk_open: bool,
    events: mpsc::Sender<Event>,
    /// A reliable message didn't fit in `events` (see [Events]).
    overflowed: std::cell::Cell<bool>,
    changes: Option<std::sync::Arc<tokio::sync::watch::Sender<u64>>>,
    closed: Option<CloseReason>,
}

impl Actor {
    async fn run(mut self) {
        while self.closed.is_none() {
            if self.overflowed.get() {
                warn!(session = %self.id, "the application stopped reading this session's messages; closing it");
                self.close_local();
                break;
            }
            // Sleep until something is due (a ping, a deadline, an ack),
            // not on a fixed beat.
            let mut now = Instant::now();
            let mut due = self.next_due(now);
            // Messages come before the timer below, so a flood of them would
            // keep it from ever firing: no acks, no pings, and the peer
            // gives up on a path that works. What's overdue is done here.
            if now >= due && now - self.last_tick >= MIN_SLEEP {
                self.on_tick();
                if self.closed.is_some() {
                    break;
                }
                now = Instant::now();
                due = self.next_due(now);
            }
            let wake = due.max(now + MIN_SLEEP);
            let can_send = self.data_open
                && self.unacked_bytes < self.cfg.max_unacked_bytes
                && self.unacked.len() < self.cfg.max_unacked_frames;
            // Bulk only on a live path, with little in flight, and only
            // when no reliable message waits (`biased`: data comes first).
            let can_bulk = self.bulk_open
                && self.active.is_some()
                && self.unacked_bytes < self.cfg.max_bulk_unacked_bytes
                && self.unacked.len() < self.cfg.max_unacked_frames
                && self.sent_at.front().is_none_or(|(_, t)| now - *t < self.cfg.bulk_max_delay);
            tokio::select! {
                biased;
                cmd = self.cmd_rx.recv() => match cmd {
                    Some(cmd) => self.on_cmd(cmd),
                    None => self.close_local(), // every handle dropped
                },
                Some((pid, frame)) = self.inbound_rx.recv() => self.on_frame(pid, frame),
                data = self.data_rx.recv(), if can_send => match data {
                    Some((payload, expires)) => self.send_reliable(payload, expires),
                    None => self.data_open = false,
                },
                bulk = self.bulk_rx.recv(), if can_bulk => match bulk {
                    Some(payload) => self.send_reliable(payload, None),
                    None => self.bulk_open = false,
                },
                _ = tokio::time::sleep_until(wake) => self.on_tick(),
            }
        }
        debug!(session = %self.id, reason = ?self.closed, "session actor stopped");
    }

    fn emit(&self, ev: Event) {
        let notify = matches!(ev, Event::ActivePath(_) | Event::Closed(_));
        if self.overflowed.get() && matches!(ev, Event::Message(_)) {
            return; // past a gap: nothing more in order to deliver
        }
        match self.events.try_send(ev) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(Event::Message(_))) => self.overflowed.set(true),
            // Datagrams and path news: best effort; Closed on a full queue
            // still reaches the consumer as the queue's end.
            Err(_) => {}
        }
        if notify && let Some(c) = &self.changes {
            c.send_modify(|n| *n = n.wrapping_add(1));
        }
    }

    fn finish(&mut self, reason: CloseReason) {
        if self.closed.is_none() {
            info!(session = %self.id, ?reason, "session closed");
            self.emit(Event::Closed(reason.clone()));
            self.closed = Some(reason);
        }
    }

    fn close_local(&mut self) {
        for p in self.paths.values() {
            let _ = p.tx.try_send(Frame::Close);
        }
        self.finish(CloseReason::Local);
    }

    // ---- commands ------------------------------------------------------

    fn on_cmd(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Attach {
                path,
                kind,
                mode,
                watch,
            } => self.attach(path, kind, mode, watch),
            Cmd::Datagram { stream, payload } => {
                if let Some(p) = self.active.and_then(|a| self.paths.get(&a)) {
                    // A path that isn't draining: live media queued on it would
                    // only arrive late (and hold up reliable traffic).
                    if p.tx.max_capacity() - p.tx.capacity() < self.cfg.max_queued_datagrams {
                        let _ = p.tx.try_send(Frame::Datagram { stream, payload });
                    }
                }
            }
            Cmd::Stats(reply) => {
                let _ = reply.send(self.stats());
            }
            Cmd::Close => self.close_local(),
        }
    }

    fn attach(
        &mut self,
        path: PathHandle,
        kind: PathKind,
        mode: AttachMode,
        watch: Option<oneshot::Sender<()>>,
    ) {
        let pid = self.next_path_id;
        self.next_path_id += 1;
        let PathHandle { tx, mut rx } = path;
        let inbound = self.inbound_tx.clone();
        let reader = tokio::spawn(async move {
            while let Some(f) = rx.recv().await {
                if inbound.send((pid, Some(f))).await.is_err() {
                    return;
                }
            }
            let _ = inbound.send((pid, None)).await;
        });
        let now = Instant::now();
        let (up, first, peer_last_rx) = match mode {
            AttachMode::SendWelcome {
                peer_last_rx,
                resumed,
            } => (
                true,
                Frame::Welcome {
                    session_id: self.id,
                    token: self.token,
                    last_rx: self.rx_seq,
                    resumed,
                },
                Some(peer_last_rx),
            ),
            AttachMode::SendHello => (
                false,
                Frame::Hello {
                    version: PROTOCOL_VERSION,
                    resume: Some(Resume {
                        session_id: self.id,
                        token: self.token,
                    }),
                    kind,
                    last_rx: self.rx_seq,
                },
                None,
            ),
            AttachMode::Established { peer_last_rx } => {
                (true, Frame::Ping { nonce: 0 }, Some(peer_last_rx))
            }
        };
        if tx.try_send(first).is_err() {
            return; // dead on arrival; dropping `watch` notifies the caller
        }
        self.paths.insert(
            pid,
            PathState {
                kind,
                tx,
                up,
                created: now,
                up_since: now,
                // The path's handshake just completed.
                last_rx: now,
                last_rx_wall: std::time::SystemTime::now(),
                last_ping: now,
                ping: None,
                rtt: None,
                reader,
                _watch: watch,
            },
        );
        debug!(session = %self.id, %kind, up, "path attached");
        if up {
            self.on_path_up(pid, peer_last_rx.unwrap_or(0));
        }
    }

    fn on_path_up(&mut self, pid: PathId, peer_last_rx: u64) {
        let Some(p) = self.paths.get_mut(&pid) else {
            return;
        };
        p.up = true;
        p.up_since = Instant::now();
        let kind = p.kind;
        self.linger_deadline = None;
        self.process_ack(peer_last_rx);
        info!(session = %self.id, %kind, "path up");
        self.emit(Event::PathUp(kind));
        self.reselect();
    }

    // ---- inbound -------------------------------------------------------

    fn on_frame(&mut self, pid: PathId, frame: Option<Frame>) {
        let Some(frame) = frame else {
            self.kill_path(pid, CLOSED);
            return;
        };
        let Some(p) = self.paths.get_mut(&pid) else {
            return;
        }; // stale frame from a removed path
        let now = Instant::now();
        p.last_rx = now;
        p.last_rx_wall = std::time::SystemTime::now();
        match frame {
            Frame::Welcome { last_rx, .. } if !p.up => self.on_path_up(pid, last_rx),
            Frame::Reject { reason } => {
                warn!(session = %self.id, %reason, "resume rejected");
                self.kill_path(pid, "rejected");
                self.finish(CloseReason::Rejected(reason));
            }
            Frame::Data { seq, ack, payload } => {
                self.process_ack(ack);
                self.on_data(seq, payload);
            }
            Frame::Ack { ack } => self.process_ack(ack),
            Frame::Datagram { stream, payload } => self.emit(Event::Datagram { stream, payload }),
            Frame::Ping { nonce } => {
                let _ = p.tx.try_send(Frame::Pong { nonce });
            }
            Frame::Pong { nonce } => {
                if let Some((n, sent)) = p.ping
                    && n == nonce
                {
                    let sample = now - sent;
                    p.rtt = Some(match p.rtt {
                        Some(old) => (old * 7 + sample) / 8,
                        None => sample,
                    });
                    p.ping = None;
                }
            }
            Frame::Close => self.finish(CloseReason::Remote),
            Frame::Hello { .. } | Frame::Welcome { .. } => {
                debug!(session = %self.id, "ignoring unexpected handshake frame");
            }
        }
    }

    /// Empty = input the sender gave up on (see `switch_to`).
    fn deliver(&self, payload: Bytes) {
        if !payload.is_empty() {
            self.emit(Event::Message(payload));
        }
    }

    fn on_data(&mut self, seq: u64, payload: Bytes) {
        // From the first unacked message on: later traffic must not keep
        // pushing the ack back.
        self.ack_due.get_or_insert_with(|| Instant::now() + self.cfg.tick);
        if seq <= self.rx_seq {
            return; // duplicate from a retransmit
        }
        if seq == self.rx_seq + 1 {
            self.rx_seq = seq;
            self.deliver(payload);
            while let Some(next) = self.reorder.remove(&(self.rx_seq + 1)) {
                self.rx_seq += 1;
                self.reorder_bytes -= next.len();
                self.deliver(next);
            }
        } else if self.reorder.len() < self.cfg.max_unacked_frames * 2
            // An honest peer is never further ahead than its window: keep
            // nothing beyond it (it's retransmitted if it was real).
            && seq - self.rx_seq <= (self.cfg.max_unacked_frames * 2) as u64
            && self.reorder_bytes + payload.len() <= self.cfg.max_unacked_bytes * 2
            && !self.reorder.contains_key(&seq)
        {
            self.reorder_bytes += payload.len();
            self.reorder.insert(seq, payload);
        }
    }

    fn process_ack(&mut self, ack: u64) {
        let ack = ack.min(self.next_seq - 1);
        if ack <= self.peer_acked {
            return;
        }
        self.peer_acked = ack;
        while self.sent_at.front().is_some_and(|(seq, _)| *seq <= ack) {
            self.sent_at.pop_front();
        }
        while let Some((seq, b, _)) = self.unacked.front() {
            if *seq > ack {
                break;
            }
            self.unacked_bytes -= b.len();
            self.unacked.pop_front();
        }
    }

    // ---- outbound ------------------------------------------------------

    fn send_frame(&self, pid: PathId, frame: Frame) -> bool {
        self.paths
            .get(&pid)
            .is_some_and(|p| p.tx.try_send(frame).is_ok())
    }

    fn send_reliable(&mut self, payload: Bytes, expires: Option<Instant>) {
        // Input goes out only on a path that still answers: otherwise it
        // would sit in a dead connection and happen whenever that recovers.
        if let Some(deadline) = expires {
            let now = Instant::now();
            let answering = self.active.and_then(|a| self.paths.get(&a)).is_some_and(|p| self.healthy(p, now));
            if !answering || now >= deadline {
                debug!(session = %self.id, "no answering path: input dropped");
                return;
            }
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        self.unacked_bytes += payload.len();
        self.unacked.push_back((seq, payload.clone(), expires));
        self.sent_at.push_back((seq, Instant::now()));
        if let Some(a) = self.active {
            self.ack_due = None;
            if !self.send_frame(
                a,
                Frame::Data {
                    seq,
                    ack: self.rx_seq,
                    payload,
                },
            ) {
                // Queue full or transport gone. Failover retransmits this frame.
                self.kill_path(a, "send failed");
            }
        }
    }

    // ---- path management -----------------------------------------------

    fn kill_path(&mut self, pid: PathId, why: &str) {
        let Some(p) = self.paths.remove(&pid) else {
            return;
        };
        info!(session = %self.id, kind = %p.kind, why, "path down");
        if p.up {
            self.emit(Event::PathDown(p.kind));
        }
        if self.paths.is_empty() && self.linger_deadline.is_none() {
            let linger = if why == CLOSED { self.cfg.linger_closed } else { self.cfg.linger };
            self.linger_deadline = Some(Instant::now() + linger);
        }
        if self.active == Some(pid) {
            self.active = None;
            self.reselect();
            if self.active.is_none() {
                info!(session = %self.id, "no path left; lingering");
                self.emit(Event::ActivePath(None));
            }
        }
    }

    fn healthy(&self, p: &PathState, now: Instant) -> bool {
        p.up && now - p.last_rx < self.suspect_after(p)
    }

    fn is_active(&self, p: &PathState) -> bool {
        self.active.and_then(|a| self.paths.get(&a)).is_some_and(|a| std::ptr::eq(a, p))
    }

    /// (ping every, suspect after, dead after) for this path.
    fn timing(&self, p: &PathState) -> (Duration, Duration, Duration) {
        if self.is_active(p) || self.active.is_none() {
            (self.cfg.heartbeat, self.cfg.suspect_after, self.cfg.dead_after)
        } else {
            (
                self.cfg.standby_heartbeat,
                self.cfg.standby_heartbeat + self.cfg.suspect_after,
                self.cfg.standby_dead_after,
            )
        }
    }

    fn suspect_after(&self, p: &PathState) -> Duration {
        self.timing(p).1
    }

    /// When the next thing is due.
    fn next_due(&self, now: Instant) -> Instant {
        let mut t = now + Duration::from_secs(60);
        for p in self.paths.values() {
            if !p.up {
                t = t.min(p.created + self.cfg.handshake_timeout);
                continue;
            }
            let (ping, suspect, dead) = self.timing(p);
            t = t.min(p.last_ping + ping).min(p.last_rx + dead);
            if self.is_active(p) {
                t = t.min(p.last_rx + suspect); // look for another path
            } else if now < p.up_since + self.cfg.upgrade_stable {
                t = t.min(p.up_since + self.cfg.upgrade_stable); // maybe switch to it
            }
        }
        if let Some(due) = self.ack_due
            && self.active.is_some()
        {
            t = t.min(due);
        }
        if let Some(d) = self.linger_deadline {
            t = t.min(d);
        }
        t
    }

    fn rank(p: &PathState) -> (PathKind, Duration) {
        (p.kind, p.rtt.unwrap_or(Duration::from_secs(1)))
    }

    fn reselect(&mut self) {
        let now = Instant::now();
        let best_healthy = self
            .paths
            .iter()
            .filter(|(_, p)| self.healthy(p, now))
            .min_by_key(|(_, p)| Self::rank(p))
            .map(|(id, _)| *id);

        let target = match (self.active, best_healthy) {
            (Some(a), Some(b)) if a == b => Some(a),
            (Some(a), Some(b)) => {
                let (pa, pb) = (&self.paths[&a], &self.paths[&b]);
                let active_quiet = !self.healthy(pa, now);
                let better_and_stable =
                    pb.kind < pa.kind && now - pb.up_since >= self.cfg.upgrade_stable;
                if active_quiet || better_and_stable {
                    Some(b)
                } else {
                    Some(a)
                }
            }
            (Some(a), None) => Some(a), // nothing better; keep a suspect path
            (None, Some(b)) => Some(b),
            (None, None) => self
                .paths
                .iter()
                .filter(|(_, p)| p.up)
                .min_by_key(|(_, p)| Self::rank(p))
                .map(|(id, _)| *id),
        };
        if target != self.active {
            self.switch_to(target);
        }
    }

    fn switch_to(&mut self, mut target: Option<PathId>) {
        loop {
            self.active = target;
            let kind = target.map(|t| self.paths[&t].kind);
            info!(session = %self.id, active = ?kind, unacked = self.unacked.len(), "active path changed");
            self.emit(Event::ActivePath(kind));
            let Some(pid) = target else { return };
            // The last ack may have gone down with the old path, after the
            // peer already repeated its messages here: say it again, or a
            // peer with a full window (or a file transfer) waits forever.
            if self.rx_seq > 0 {
                self.ack_due = Some(Instant::now());
            }

            // Resend everything the peer hasn't acked. It drops duplicates.
            // Input that got too old keeps its place in the sequence but
            // goes out empty, which the peer skips.
            let now = Instant::now();
            for (_, payload, expires) in self.unacked.iter_mut() {
                if expires.is_some_and(|t| now >= t) {
                    self.unacked_bytes -= payload.len();
                    *payload = Bytes::new();
                    *expires = None;
                }
            }
            let rx_seq = self.rx_seq;
            let ok = self.unacked.iter().all(|(seq, payload, _)| {
                self.send_frame(
                    pid,
                    Frame::Data {
                        seq: *seq,
                        ack: rx_seq,
                        payload: payload.clone(),
                    },
                )
            });
            if ok {
                return;
            }
            if let Some(p) = self.paths.remove(&pid) {
                self.emit(Event::PathDown(p.kind));
            }
            target = self
                .paths
                .iter()
                .filter(|(_, p)| p.up)
                .min_by_key(|(_, p)| Self::rank(p))
                .map(|(id, _)| *id);
        }
    }

    fn on_tick(&mut self) {
        let now = Instant::now();
        self.last_tick = now;
        let mut dead = Vec::new();
        // The active path went quiet: check the others right away (they're
        // only pinged now and then), so traffic can move without waiting.
        let probe = self.active.and_then(|a| self.paths.get(&a)).is_some_and(|a| !self.healthy(a, now));
        let timings: HashMap<PathId, (Duration, Duration, Duration)> =
            self.paths.iter().map(|(id, p)| (*id, self.timing(p))).collect();
        for (pid, p) in self.paths.iter_mut() {
            if !p.up {
                if now - p.created > self.cfg.handshake_timeout {
                    dead.push((*pid, "handshake timeout"));
                }
                continue;
            }
            let (ping_every, _, dead_after) = timings[pid];
            if now - p.last_rx > dead_after {
                dead.push((*pid, "heartbeat timeout"));
                continue;
            }
            let probing = probe && Some(*pid) != self.active && now - p.last_ping >= self.cfg.tick * 10;
            if now - p.last_ping >= ping_every || probing {
                let nonce = rand::random();
                if p.tx.try_send(Frame::Ping { nonce }).is_ok() {
                    p.ping = Some((nonce, now));
                }
                p.last_ping = now;
            }
        }
        for (pid, why) in dead {
            self.kill_path(pid, why);
        }
        self.reselect();

        if self.ack_due.is_some_and(|due| now >= due)
            && let Some(a) = self.active
            && self.send_frame(a, Frame::Ack { ack: self.rx_seq })
        {
            self.ack_due = None;
        }

        if self.paths.is_empty()
            && let Some(deadline) = self.linger_deadline
            && now >= deadline
        {
            self.finish(CloseReason::Expired);
        }
    }

    fn stats(&self) -> Stats {
        Stats {
            session_id: self.id,
            paths: self
                .paths
                .iter()
                .map(|(id, p)| PathInfo {
                    kind: p.kind,
                    up: p.up,
                    active: self.active == Some(*id),
                    rtt: p.rtt,
                    last_rx_ago: p.last_rx.elapsed(),
                    last_rx_at: p.last_rx_wall,
                })
                .collect(),
            active: self.active.map(|a| self.paths[&a].kind),
            unacked_frames: self.unacked.len(),
            unacked_bytes: self.unacked_bytes,
            tx_seq: self.next_seq - 1,
            rx_seq: self.rx_seq,
        }
    }
}
