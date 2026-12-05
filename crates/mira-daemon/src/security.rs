//! Device trust (M6): the PC's identity key, paired devices, pairing.
//!
//! Nothing pairs silently, over USB or Wi-Fi:
//! * Known devices authenticate with their trusted key (Noise IK).
//! * An unknown device runs Noise XX; both ends derive a 6-digit code (see
//!   `mira_link::secure`). The phone shows it; its session waits here as a
//!   [pending request](Security::request_pairing) with no capabilities
//!   until the PC's user types the code (admin panel, tray, `mirad pair`).
//!   Three wrong codes reject it, it expires after two minutes, and each
//!   source may open only a few requests a minute.
//! * Legacy: apps before 1.13 pair with a code the admin panel shows
//!   (Noise XXpsk3), only while the PC's user has that window open.

use anyhow::{Context, Result};
use mira_link::SessionHandle;
use mira_link::secure::{Identity, Key};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tracing::{info, warn};

const PAIR_TTL: Duration = Duration::from_secs(120);
const PAIR_ATTEMPTS: u32 = 3;
/// A pending request (phone shows the code) lives this long.
pub const REQUEST_TTL: Duration = Duration::from_secs(120);
/// Wrong codes typed for one request before it is rejected.
pub const REQUEST_TRIES: u32 = 3;
/// New requests per source (an IP address, or USB) per minute.
const REQUESTS_PER_MINUTE: usize = 3;
/// Requests waiting at once (all sources).
const MAX_PENDING: usize = 4;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Device {
    /// Public key, hex.
    pub key: String,
    pub name: String,
    pub added: u64,
    #[serde(default)]
    pub last_seen: u64,
    /// How it was paired: "code" (a code checked on both sides). Empty for
    /// devices trusted before 1.21, when USB registered keys silently;
    /// those are dropped at start and pair again with a code.
    #[serde(default)]
    pub via: String,
}

/// Keeps only devices paired with a code; the others are moved aside to
/// devices.pre-1.21.json and logged.
fn drop_uncoded(dir: &Path, devices: Vec<Device>) -> Vec<Device> {
    let (keep, old): (Vec<_>, Vec<_>) = devices.into_iter().partition(|d| !d.via.is_empty());
    if !old.is_empty() {
        if let Ok(text) = serde_json::to_string_pretty(&old) {
            let _ = write_private(&dir.join("devices.pre-1.21.json"), &text);
        }
        for d in &old {
            warn!(device = %d.name, key = &d.key[..12.min(d.key.len())], "trusted without a pairing code (before 1.21): pair it again");
        }
        if let Ok(text) = serde_json::to_string_pretty(&keep) {
            let _ = write_private(&dir.join("devices.json"), &text);
        }
    }
    keep
}

#[derive(Serialize, Deserialize)]
struct IdentityFile {
    private: String,
    public: String,
}

struct Pairing {
    code: String,
    expires: Instant,
    attempts: u32,
}

/// How a pending pairing ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairOutcome {
    Accepted,
    Rejected(String),
}

/// A device waiting for its code to be typed on the PC (as the admin panel
/// sees it: never the code itself).
#[derive(Serialize, Clone, Debug)]
pub struct PairRequest {
    pub id: u64,
    pub name: String,
    /// "usb" or "wifi".
    pub path: String,
    /// The source address ("USB" for the cable).
    pub addr: String,
    /// The device key's fingerprint (`mira_link::secure::fingerprint`).
    pub fingerprint: String,
    pub expires_in: u64,
    pub tries_left: u32,
}

struct Pending {
    id: u64,
    key: Key,
    code: String,
    name: String,
    path: String,
    addr: String,
    expires: Instant,
    wrong: u32,
    done: tokio::sync::watch::Sender<Option<PairOutcome>>,
}

impl Pending {
    fn finish(&self, o: PairOutcome) {
        self.done.send_replace(Some(o));
    }
}

/// Why typing a code didn't pair anything.
#[derive(Debug, PartialEq, Eq)]
pub enum ConfirmError {
    /// No such (live) request.
    NoRequest,
    /// Wrong code; `tries_left` for that request (0: it was rejected).
    Wrong { tries_left: u32 },
}

impl std::fmt::Display for ConfirmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfirmError::NoRequest => write!(f, "no phone is waiting to pair (or it timed out)"),
            ConfirmError::Wrong { tries_left: 0 } => {
                write!(f, "wrong code: request rejected, start again on the phone")
            }
            ConfirmError::Wrong { tries_left } => write!(f, "wrong code ({tries_left} tries left)"),
        }
    }
}

/// Compares secrets without an early exit on the first difference.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// "123 456", "123-456" -> "123456".
fn digits(code: &str) -> String {
    code.chars().filter(char::is_ascii_digit).collect()
}

pub struct Security {
    pub identity: Identity,
    dir: PathBuf,
    devices: Mutex<Vec<Device>>,
    pairing: Mutex<Option<Pairing>>,
    pending: Mutex<Vec<Pending>>,
    /// When each source last opened requests (rate limit).
    recent: Mutex<HashMap<String, Vec<Instant>>>,
    next_id: std::sync::atomic::AtomicU64,
    /// Bumped when the pending list changes (admin panel, tray).
    pub pending_changed: tokio::sync::watch::Sender<u64>,
    /// Where each unverified key's path came from ("usb"/"wifi", address),
    /// noted by the link handler for the pairing request.
    sources: Mutex<HashMap<Key, (String, String)>>,
    /// Live sessions per device key, so revoking cuts them off.
    sessions: Mutex<HashMap<Key, Vec<SessionHandle>>>,
}

pub fn hex(k: &[u8]) -> String {
    k.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Key> {
    if s.len() != 64 {
        return None;
    }
    let mut k = [0u8; 32];
    for (i, b) in k.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(k)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(tmp, path)?;
    Ok(())
}

impl Security {
    /// Loads (or creates) the identity and the trusted-device list in `dir`.
    pub fn load(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let id_path = dir.join("identity.json");
        let identity = match std::fs::read_to_string(&id_path) {
            Ok(text) => {
                let f: IdentityFile = serde_json::from_str(&text).context("identity.json")?;
                Identity::from_parts(
                    unhex(&f.private).context("identity.json: bad private key")?,
                    unhex(&f.public).context("identity.json: bad public key")?,
                )
            }
            Err(_) => {
                let id = Identity::generate();
                let f = IdentityFile {
                    private: hex(&id.private),
                    public: hex(&id.public),
                };
                write_private(&id_path, &serde_json::to_string_pretty(&f)?)?;
                info!(path = %id_path.display(), "created this PC's identity key");
                id
            }
        };
        let devices: Vec<Device> = std::fs::read_to_string(dir.join("devices.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let devices = drop_uncoded(dir, devices);
        Ok(Self {
            identity,
            dir: dir.to_path_buf(),
            devices: Mutex::new(devices),
            pairing: Mutex::new(None),
            pending: Mutex::new(Vec::new()),
            recent: Mutex::new(HashMap::new()),
            next_id: std::sync::atomic::AtomicU64::new(1),
            pending_changed: tokio::sync::watch::Sender::new(0),
            sources: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
        })
    }

    fn save(&self, devices: &[Device]) {
        if let Ok(text) = serde_json::to_string_pretty(devices) {
            let _ = write_private(&self.dir.join("devices.json"), &text);
        }
    }

    pub fn is_trusted(&self, key: &Key) -> bool {
        let h = hex(key);
        self.devices.lock().unwrap().iter().any(|d| d.key == h)
    }

    pub fn devices(&self) -> Vec<Device> {
        self.devices.lock().unwrap().clone()
    }

    /// Adds (or renames) a trusted device.
    pub fn trust(&self, key: &Key, name: &str) {
        let h = hex(key);
        let mut d = self.devices.lock().unwrap();
        match d.iter_mut().find(|x| x.key == h) {
            Some(x) => {
                if !name.is_empty() {
                    x.name = name.to_string();
                }
                x.last_seen = now();
            }
            None => {
                info!(device = name, key = &h[..12], "device paired");
                d.push(Device {
                    key: h,
                    name: name.to_string(),
                    added: now(),
                    last_seen: now(),
                    via: "code".into(),
                });
            }
        }
        self.save(&d);
    }

    pub fn seen(&self, key: &Key) {
        let h = hex(key);
        let mut d = self.devices.lock().unwrap();
        if let Some(x) = d.iter_mut().find(|x| x.key == h) {
            x.last_seen = now();
            self.save(&d);
        }
    }

    pub fn rename(&self, key: &str, name: &str) -> bool {
        let mut d = self.devices.lock().unwrap();
        let Some(x) = d.iter_mut().find(|x| x.key == key) else {
            return false;
        };
        x.name = name.to_string();
        self.save(&d);
        true
    }

    /// Removes a device and closes its sessions.
    pub async fn revoke(&self, key: &str) -> bool {
        let removed = {
            let mut d = self.devices.lock().unwrap();
            let before = d.len();
            d.retain(|x| x.key != key);
            self.save(&d);
            d.len() != before
        };
        if let Some(k) = unhex(key) {
            let sessions = self.sessions.lock().unwrap().remove(&k).unwrap_or_default();
            for s in sessions {
                s.close().await;
            }
        }
        removed
    }

    /// Remembers which device owns a session (for revocation).
    pub fn bind_session(&self, key: Key, session: SessionHandle) {
        let mut m = self.sessions.lock().unwrap();
        let v = m.entry(key).or_default();
        v.retain(|s| !s.is_closed());
        v.push(session);
    }

    /// The live sessions of a device (hex key).
    pub fn sessions_of(&self, key: &str) -> Vec<SessionHandle> {
        unhex(key)
            .and_then(|k| self.sessions.lock().unwrap().get(&k).cloned())
            .unwrap_or_default()
            .into_iter()
            .filter(|s| !s.is_closed())
            .collect()
    }

    pub fn is_connected(&self, key: &str) -> bool {
        unhex(key).is_some_and(|k| {
            self.sessions
                .lock()
                .unwrap()
                .get(&k)
                .is_some_and(|v| v.iter().any(|s| !s.is_closed()))
        })
    }

    // ---- pairing requests (code shown on the phone) ---------------------------------

    fn bump(&self) {
        self.pending_changed.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Drops expired requests and those whose session went away.
    fn prune(&self, p: &mut Vec<Pending>) {
        let now = Instant::now();
        let before = p.len();
        p.retain(|x| {
            let live = now < x.expires && !x.done.is_closed();
            if !live {
                x.finish(PairOutcome::Rejected("The pairing request timed out".into()));
            }
            live
        });
        if p.len() != before {
            self.bump();
        }
    }

    /// Remembers where an unverified key connected from.
    pub fn note_source(&self, key: Key, path: &str, addr: &str) {
        let mut m = self.sources.lock().unwrap();
        if m.len() > 64 {
            m.clear();
        }
        m.insert(key, (path.to_string(), addr.to_string()));
    }

    pub fn source_of(&self, key: &Key) -> (String, String) {
        self.sources
            .lock()
            .unwrap()
            .remove(key)
            .unwrap_or_else(|| ("usb".into(), "USB".into()))
    }

    /// An unknown device (key `key`, code `sas` from its handshake) asks to
    /// pair. Returns the request id and a watch that ends with the outcome.
    /// Refused when its source opened too many requests in the last minute
    /// or too many are waiting.
    pub fn request_pairing(
        &self,
        key: Key,
        sas: u32,
        path: &str,
        addr: &str,
    ) -> Result<(u64, tokio::sync::watch::Receiver<Option<PairOutcome>>), String> {
        {
            let mut recent = self.recent.lock().unwrap();
            let now = Instant::now();
            recent.retain(|_, v| {
                v.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
                !v.is_empty()
            });
            let v = recent.entry(addr.to_string()).or_default();
            if v.len() >= REQUESTS_PER_MINUTE {
                return Err("Too many pairing attempts. Wait a minute and try again.".into());
            }
            v.push(now);
        }
        let mut p = self.pending.lock().unwrap();
        self.prune(&mut p);
        // The same device asking again (a new code) replaces its old request.
        p.retain(|x| {
            let same = x.key == key;
            if same {
                x.finish(PairOutcome::Rejected("Replaced by a newer request".into()));
            }
            !same
        });
        if p.len() >= MAX_PENDING {
            return Err("Too many phones are waiting to pair. Try again later.".into());
        }
        let id = self.next_id.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = tokio::sync::watch::channel(None);
        info!(id, path, addr, "pairing requested");
        p.push(Pending {
            id,
            key,
            code: format!("{sas:06}"),
            name: "New device".into(),
            path: path.to_string(),
            addr: addr.to_string(),
            expires: Instant::now() + REQUEST_TTL,
            wrong: 0,
            done: tx,
        });
        drop(p);
        self.bump();
        Ok((id, rx))
    }

    /// The device's name, once its Hello says it.
    pub fn name_request(&self, id: u64, name: &str) {
        let mut p = self.pending.lock().unwrap();
        if let Some(x) = p.iter_mut().find(|x| x.id == id) {
            x.name = name.chars().take(64).collect();
        }
        drop(p);
        self.bump();
    }

    pub fn pair_requests(&self) -> Vec<PairRequest> {
        let mut p = self.pending.lock().unwrap();
        self.prune(&mut p);
        let now = Instant::now();
        p.iter()
            .map(|x| PairRequest {
                id: x.id,
                name: x.name.clone(),
                path: x.path.clone(),
                addr: x.addr.clone(),
                fingerprint: mira_link::secure::fingerprint(&x.key),
                expires_in: x.expires.saturating_duration_since(now).as_secs(),
                tries_left: REQUEST_TRIES - x.wrong,
            })
            .collect()
    }

    /// The PC's user typed `code` for request `id` (None: whichever is
    /// waiting, as `mirad pair <code>` does). A match trusts the device and
    /// tells its session; returns the device's name. A wrong code counts
    /// against the request (against every waiting one when `id` is None),
    /// and the third rejects it.
    pub fn confirm_pairing(&self, id: Option<u64>, code: &str) -> Result<String, ConfirmError> {
        let code = digits(code);
        let mut p = self.pending.lock().unwrap();
        self.prune(&mut p);
        let candidates: Vec<usize> = (0..p.len())
            .filter(|&i| id.is_none_or(|id| p[i].id == id))
            .collect();
        if candidates.is_empty() {
            return Err(ConfirmError::NoRequest);
        }
        // Compare against every candidate (constant time each), then act.
        let hits: Vec<usize> = candidates
            .iter()
            .copied()
            .filter(|&i| ct_eq(p[i].code.as_bytes(), code.as_bytes()))
            .collect();
        if let Some(&i) = hits.first() {
            let x = p.remove(i);
            drop(p);
            self.trust(&x.key, &x.name);
            x.finish(PairOutcome::Accepted);
            self.bump();
            return Ok(x.name);
        }
        let mut left = REQUEST_TRIES;
        for &i in &candidates {
            p[i].wrong += 1;
            left = left.min(REQUEST_TRIES.saturating_sub(p[i].wrong));
        }
        p.retain(|x| {
            let over = x.wrong >= REQUEST_TRIES;
            if over {
                info!(id = x.id, "pairing rejected after too many wrong codes");
                x.finish(PairOutcome::Rejected(
                    "The code was typed wrong on the PC too many times".into(),
                ));
            }
            !over
        });
        drop(p);
        self.bump();
        Err(ConfirmError::Wrong { tries_left: left })
    }

    /// The PC's user declined, or the phone cancelled.
    pub fn reject_pairing(&self, id: u64, reason: &str) -> bool {
        let mut p = self.pending.lock().unwrap();
        let before = p.len();
        p.retain(|x| {
            let hit = x.id == id;
            if hit {
                x.finish(PairOutcome::Rejected(reason.into()));
            }
            !hit
        });
        let removed = p.len() != before;
        drop(p);
        if removed {
            self.bump();
        }
        removed
    }

    // ---- legacy pairing codes (shown by the PC, typed on an old app) -------------

    /// Opens a pairing window and returns the code.
    pub fn start_pairing(&self) -> (String, u64) {
        let code = format!("{:06}", rand_u32() % 1_000_000);
        *self.pairing.lock().unwrap() = Some(Pairing {
            code: code.clone(),
            expires: Instant::now() + PAIR_TTL,
            attempts: 0,
        });
        (code, PAIR_TTL.as_secs())
    }

    pub fn stop_pairing(&self) {
        *self.pairing.lock().unwrap() = None;
    }

    /// The code for one pairing attempt, if the window is open. Each call
    /// counts as an attempt; the window closes after a few.
    pub fn pairing_attempt(&self) -> Option<String> {
        let mut p = self.pairing.lock().unwrap();
        let open = p
            .as_mut()
            .filter(|x| Instant::now() < x.expires && x.attempts < PAIR_ATTEMPTS)?;
        open.attempts += 1;
        Some(open.code.clone())
    }

    /// Successful pairing: close the window.
    pub fn paired(&self) {
        self.stop_pairing();
    }

    pub fn pairing_status(&self) -> Option<(String, u64)> {
        let p = self.pairing.lock().unwrap();
        p.as_ref()
            .filter(|x| Instant::now() < x.expires && x.attempts < PAIR_ATTEMPTS)
            .map(|x| {
                (
                    x.code.clone(),
                    x.expires
                        .saturating_duration_since(Instant::now())
                        .as_secs(),
                )
            })
    }
}

fn rand_u32() -> u32 {
    // OS randomness via a fresh key pair; avoids another dependency.
    let id = Identity::generate();
    u32::from_le_bytes(id.private[..4].try_into().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_persists_and_devices_round_trip() {
        let dir = std::env::temp_dir().join(format!("mira-sec-{}", std::process::id()));
        let a = Security::load(&dir).unwrap();
        let b = Security::load(&dir).unwrap();
        assert_eq!(a.identity.public, b.identity.public);
        let k = Identity::generate().public;
        assert!(!a.is_trusted(&k));
        a.trust(&k, "Pixel");
        assert!(Security::load(&dir).unwrap().is_trusted(&k));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("identity.json"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mira-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn right_code_trusts_the_device_and_tells_the_session() {
        let dir = temp("req-ok");
        let s = Security::load(&dir).unwrap();
        let k = Identity::generate().public;
        let (id, rx) = s.request_pairing(k, 42, "usb", "USB").unwrap();
        s.name_request(id, "Pixel");
        assert_eq!(s.pair_requests()[0].name, "Pixel");
        assert!(!s.is_trusted(&k), "nothing is trusted before the code");
        assert_eq!(s.confirm_pairing(Some(id), "000 042"), Ok("Pixel".into()));
        assert!(s.is_trusted(&k));
        assert_eq!(*rx.borrow(), Some(PairOutcome::Accepted));
        assert!(s.pair_requests().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn three_wrong_codes_reject() {
        let dir = temp("req-wrong");
        let s = Security::load(&dir).unwrap();
        let k = Identity::generate().public;
        let (id, rx) = s.request_pairing(k, 123456, "wifi", "192.168.1.9").unwrap();
        assert_eq!(s.confirm_pairing(Some(id), "111111"), Err(ConfirmError::Wrong { tries_left: 2 }));
        assert_eq!(s.confirm_pairing(None, "222222"), Err(ConfirmError::Wrong { tries_left: 1 }));
        assert_eq!(s.confirm_pairing(Some(id), "333333"), Err(ConfirmError::Wrong { tries_left: 0 }));
        assert!(matches!(*rx.borrow(), Some(PairOutcome::Rejected(_))));
        // The right code is too late now.
        assert_eq!(s.confirm_pairing(Some(id), "123456"), Err(ConfirmError::NoRequest));
        assert!(!s.is_trusted(&k));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn requests_expire() {
        let dir = temp("req-expire");
        let s = Security::load(&dir).unwrap();
        let k = Identity::generate().public;
        let (id, rx) = s.request_pairing(k, 7, "usb", "USB").unwrap();
        s.pending.lock().unwrap()[0].expires = Instant::now() - Duration::from_secs(1);
        assert!(s.pair_requests().is_empty());
        assert!(matches!(*rx.borrow(), Some(PairOutcome::Rejected(_))));
        assert_eq!(s.confirm_pairing(Some(id), "000007"), Err(ConfirmError::NoRequest));
        assert!(!s.is_trusted(&k));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn requests_are_rate_limited_and_capped() {
        let dir = temp("req-rate");
        let s = Security::load(&dir).unwrap();
        let mut keep = vec![];
        for _ in 0..REQUESTS_PER_MINUTE {
            keep.push(s.request_pairing(Identity::generate().public, 1, "wifi", "10.0.0.5").unwrap());
        }
        assert!(
            s.request_pairing(Identity::generate().public, 1, "wifi", "10.0.0.5").is_err(),
            "per source"
        );
        // Other sources still may, up to the cap on waiting requests.
        keep.push(s.request_pairing(Identity::generate().public, 1, "wifi", "10.0.0.6").unwrap());
        assert_eq!(s.pair_requests().len(), MAX_PENDING);
        assert!(s.request_pairing(Identity::generate().public, 1, "usb", "USB").is_err(), "cap");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_closed_session_drops_its_request() {
        let dir = temp("req-gone");
        let s = Security::load(&dir).unwrap();
        let (_, rx) = s.request_pairing(Identity::generate().public, 1, "usb", "USB").unwrap();
        drop(rx);
        assert!(s.pair_requests().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn constant_time_compare() {
        assert!(ct_eq(b"123456", b"123456"));
        assert!(!ct_eq(b"123456", b"123457"));
        assert!(!ct_eq(b"12345", b"123456"));
    }

    #[test]
    fn pairing_code_limits_attempts() {
        let dir = std::env::temp_dir().join(format!("mira-pair-{}", std::process::id()));
        let s = Security::load(&dir).unwrap();
        assert!(s.pairing_attempt().is_none());
        let (code, _) = s.start_pairing();
        assert_eq!(code.len(), 6);
        for _ in 0..PAIR_ATTEMPTS {
            assert_eq!(s.pairing_attempt().as_deref(), Some(code.as_str()));
        }
        assert!(
            s.pairing_attempt().is_none(),
            "window closes after too many attempts"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod uncoded_tests {
    use super::*;

    #[test]
    fn devices_trusted_without_a_code_must_pair_again() {
        let dir = std::env::temp_dir().join(format!("mira-uncoded-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let k = [7u8; 32];
        std::fs::write(
            dir.join("devices.json"),
            format!(r#"[{{"key":"{}","name":"Old","added":1}},{{"key":"{}","name":"New","added":2,"via":"code"}}]"#, hex(&[1u8; 32]), hex(&k)),
        )
        .unwrap();
        let s = Security::load(&dir).unwrap();
        assert!(!s.is_trusted(&[1u8; 32]));
        assert!(s.is_trusted(&k));
        assert!(dir.join("devices.pre-1.21.json").exists());
        // Newly paired ones are marked and survive a restart.
        s.trust(&[9u8; 32], "Paired");
        assert!(Security::load(&dir).unwrap().is_trusted(&[9u8; 32]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
