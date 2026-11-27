use std::time::Duration;

/// Timing and buffer settings. Defaults are tuned for USB + home Wi-Fi.
#[derive(Debug, Clone)]
pub struct LinkConfig {
    /// Internal timer resolution (acks, health checks).
    pub tick: Duration,
    /// Ping interval on every path, idle or not.
    pub heartbeat: Duration,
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
    /// Hello/Welcome must finish within this time.
    pub handshake_timeout: Duration,
    /// Back-pressure: the sender blocks while this many bytes are unacked.
    pub max_unacked_bytes: usize,
    /// Back-pressure: the sender blocks while this many frames are unacked.
    pub max_unacked_frames: usize,
    /// Per-path outbound queue. A path that can't absorb this many frames
    /// counts as broken.
    pub path_queue: usize,
}

impl Default for LinkConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_millis(20),
            heartbeat: Duration::from_millis(250),
            suspect_after: Duration::from_millis(600),
            dead_after: Duration::from_secs(3),
            upgrade_stable: Duration::from_secs(1),
            linger: Duration::from_secs(60),
            handshake_timeout: Duration::from_secs(5),
            max_unacked_bytes: 8 * 1024 * 1024,
            max_unacked_frames: 2048,
            path_queue: 8192,
        }
    }
}

impl LinkConfig {
    /// Aggressive timings for tests.
    pub fn fast() -> Self {
        Self {
            tick: Duration::from_millis(5),
            heartbeat: Duration::from_millis(20),
            suspect_after: Duration::from_millis(80),
            dead_after: Duration::from_millis(300),
            upgrade_stable: Duration::from_millis(100),
            linger: Duration::from_millis(500),
            handshake_timeout: Duration::from_secs(1),
            ..Self::default()
        }
    }
}
