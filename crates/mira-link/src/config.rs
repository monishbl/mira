use std::time::Duration;

/// Timing and buffer settings. Defaults are tuned for USB + home Wi-Fi.
#[derive(Debug, Clone)]
pub struct LinkConfig {
    /// How long a received message may wait for its ack (acks are batched).
    pub tick: Duration,
    /// Ping interval on the active path.
    pub heartbeat: Duration,
    /// Ping interval on standby paths (e.g. Wi-Fi while USB carries the
    /// traffic): just enough to know they're there.
    pub standby_heartbeat: Duration,
    /// A standby path that's been silent this long is dropped.
    pub standby_dead_after: Duration,
    /// After this long without receiving anything, traffic moves to another
    /// healthy path (the path itself is kept).
    pub suspect_after: Duration,
    /// After this long without receiving anything, the path is dropped.
    pub dead_after: Duration,
    /// A better path (e.g. USB re-plugged) must be up this long before
    /// traffic moves to it. Prevents flapping.
    pub upgrade_stable: Duration,
    /// How long a session with no paths survives, waiting for a resume.
    pub linger: Duration,
    /// The same, when the last path was closed by its transport (the peer's
    /// socket closed: an app that was killed, an unplugged cable) rather
    /// than going silent. A peer that is still alive usually has another
    /// path or redials within seconds; a dead one never comes back, so its
    /// session needn't stay listed for the full [`Self::linger`].
    pub linger_closed: Duration,
    /// Hello/Welcome must finish within this time.
    pub handshake_timeout: Duration,
    /// Back-pressure: the sender blocks while this many bytes are unacked.
    pub max_unacked_bytes: usize,
    /// Back-pressure: the sender blocks while this many frames are unacked.
    pub max_unacked_frames: usize,
    /// Bulk lane ([`crate::SessionHandle::send_bulk`], file transfers): a
    /// bulk message goes out only while fewer bytes than this are unacked
    /// (all traffic counted) and no reliable message is waiting…
    pub max_bulk_unacked_bytes: usize,
    /// …and while the oldest unacked message is younger than this. On a
    /// slow path acks come late, so bulk data stops before it can queue
    /// up in front of a tap for longer than about this.
    pub bulk_max_delay: Duration,
    /// Per-path outbound queue. A path that can't absorb this many frames
    /// counts as broken.
    pub path_queue: usize,
    /// Datagrams are dropped while this many frames wait on the path: late
    /// audio and video are worse than a gap.
    pub max_queued_datagrams: usize,
}

impl Default for LinkConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_millis(20),
            // Light on purpose: the session sleeps until something is due, so
            // an idle phone's radio can sleep too. A pulled cable is noticed
            // at once anyway (its connection breaks); these catch silent drops.
            heartbeat: Duration::from_secs(1),
            standby_heartbeat: Duration::from_secs(10),
            standby_dead_after: Duration::from_secs(35),
            suspect_after: Duration::from_millis(2500),
            dead_after: Duration::from_secs(8),
            upgrade_stable: Duration::from_secs(1),
            linger: Duration::from_secs(60),
            linger_closed: Duration::from_secs(60),
            handshake_timeout: Duration::from_secs(5),
            max_unacked_bytes: 8 * 1024 * 1024,
            max_unacked_frames: 2048,
            max_bulk_unacked_bytes: 1024 * 1024,
            bulk_max_delay: Duration::from_millis(60),
            path_queue: 8192,
            max_queued_datagrams: 32,
        }
    }
}

impl LinkConfig {
    /// Aggressive timings for tests.
    pub fn fast() -> Self {
        Self {
            tick: Duration::from_millis(5),
            heartbeat: Duration::from_millis(20),
            standby_heartbeat: Duration::from_millis(40),
            standby_dead_after: Duration::from_millis(600),
            suspect_after: Duration::from_millis(80),
            dead_after: Duration::from_millis(300),
            upgrade_stable: Duration::from_millis(100),
            linger: Duration::from_millis(500),
            linger_closed: Duration::from_millis(500),
            handshake_timeout: Duration::from_secs(1),
            ..Self::default()
        }
    }
}
