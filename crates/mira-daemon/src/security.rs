//! Device trust (M6): the PC's identity key, paired devices, pairing codes.
//!
//! * USB (loopback) sessions may register their key: plugging in already
//!   required authorising the PC on the phone (adb).
//! * Wi-Fi/remote paths must authenticate with a trusted key (Noise IK), or
//!   pair with a one-time code shown in the admin panel (Noise XXpsk3).

use anyhow::{Context, Result};
use mira_link::SessionHandle;
use mira_link::secure::{Identity, Key};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tracing::info;

const PAIR_TTL: Duration = Duration::from_secs(120);
const PAIR_ATTEMPTS: u32 = 5;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Device {
    /// Public key, hex.
    pub key: String,
    pub name: String,
    pub added: u64,
    #[serde(default)]
    pub last_seen: u64,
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

pub struct Security {
    pub identity: Identity,
    dir: PathBuf,
    devices: Mutex<Vec<Device>>,
    pairing: Mutex<Option<Pairing>>,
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
        let devices = std::fs::read_to_string(dir.join("devices.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Ok(Self {
            identity,
            dir: dir.to_path_buf(),
            devices: Mutex::new(devices),
            pairing: Mutex::new(None),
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

    pub fn is_connected(&self, key: &str) -> bool {
        unhex(key).is_some_and(|k| {
            self.sessions
                .lock()
                .unwrap()
                .get(&k)
                .is_some_and(|v| v.iter().any(|s| !s.is_closed()))
        })
    }

    // ---- pairing codes ------------------------------------------------------------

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
