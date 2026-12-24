//! Who may use the admin API on 127.0.0.1:7700.
//!
//! Loopback alone isn't enough: every program and every other user account
//! on the PC can reach it. So the daemon keeps a random token in
//! `admin.token` next to the config (readable by this user only: 0600 on
//! Unix, %APPDATA%'s owner-only ACL on Windows) and every API call must
//! carry it:
//!
//! * Mira's own tools (`mirad hook`, `statusline`, `mcp`, `pair`, `send`,
//!   `sound`…) read the file and send `Authorization: Bearer <token>`.
//! * The panel in a browser: the tray / `mirad admin` open
//!   `/login?c=<code>`, which sets an HttpOnly, SameSite=Strict cookie. The
//!   code works once, for two minutes: other users of the PC can see a
//!   program's arguments (so the link), and browsers keep a history.
//!
//! And the other way round: while mirad isn't running another program could
//! listen on the port and answer Mira's tools (e.g. allow any command Claude
//! Code asks about). So tools send a random `X-Mira-Nonce` and trust an
//! answer only with `X-Mira-Proof: HMAC-SHA256(token, nonce)`.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const COOKIE: &str = "mira_admin";
pub const NONCE: &str = "x-mira-nonce";
pub const PROOF: &str = "x-mira-proof";

/// The token file next to `config` (the daemon's) or the default config.
pub fn path_for(config: &Path) -> PathBuf {
    config.with_file_name("admin.token")
}

/// Daemon: the token, created on first start.
pub fn ensure(config: &Path) -> std::io::Result<String> {
    let p = path_for(config);
    if let Ok(t) = std::fs::read_to_string(&p) {
        let t = t.trim();
        if t.len() >= 32 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(t.to_string());
        }
    }
    let bytes: [u8; 32] = rand::random();
    let t = hex(&bytes);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    crate::config::write_private(&p, t.as_bytes())?;
    Ok(t)
}

/// Tests: the token Mira's tools use.
#[cfg(test)]
pub const TEST_TOKEN: &str = "test-token";

/// Tools: the running daemon's token (None: not set up yet / not readable).
#[cfg(test)]
pub fn read() -> Option<String> {
    Some(TEST_TOKEN.into())
}

/// Tools: the running daemon's token (None: not set up yet / not readable).
#[cfg(not(test))]
pub fn read() -> Option<String> {
    let p = std::env::var_os("MIRA_TOKEN_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| path_for(&crate::config::Config::path()));
    let t = std::fs::read_to_string(p).ok()?;
    let t = t.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Sign-in codes given out and not used yet.
static CODES: std::sync::Mutex<Vec<(String, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());
const CODE_LIFE: std::time::Duration = std::time::Duration::from_secs(120);

/// A new sign-in code for the panel.
pub fn login_code() -> String {
    let c = hex(&rand::random::<[u8; 16]>());
    let mut all = CODES.lock().unwrap();
    all.retain(|(_, at)| at.elapsed() < CODE_LIFE);
    // The tray menu may make some that are never opened.
    if all.len() >= 32 {
        all.remove(0);
    }
    all.push((c.clone(), std::time::Instant::now()));
    c
}

/// Takes a sign-in code: true once per code.
pub fn use_code(c: &str) -> bool {
    let mut all = CODES.lock().unwrap();
    let hit = all.iter().position(|(k, at)| at.elapsed() < CODE_LIFE && same(k, c));
    hit.map(|i| all.remove(i)).is_some()
}

/// Equal without leaking where they differ.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// What the daemon answers to `nonce`.
pub fn proof(token: &str, nonce: &str) -> String {
    hex(&hmac(token.as_bytes(), nonce.as_bytes()))
}

/// Tools: a fresh nonce for a request.
pub fn nonce() -> String {
    let b: [u8; 16] = rand::random();
    hex(&b)
}

/// Tools: the request headers (token + nonce), CRLF-terminated lines.
pub fn headers(token: &str, nonce: &str) -> String {
    format!("Authorization: Bearer {token}\r\nX-Mira-Nonce: {nonce}\r\n")
}

/// Tools: does this raw response head carry the right proof?
pub fn proven(head: &str, token: &str, nonce: &str) -> bool {
    let want = proof(token, nonce);
    head.split("\r\n").any(|l| {
        l.split_once(':')
            .is_some_and(|(k, v)| k.trim().eq_ignore_ascii_case(PROOF) && same(v.trim(), &want))
    })
}

fn hmac(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let pad = |b: u8| k.map(|x| x ^ b);
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(msg).finalize();
    Sha256::new().chain_update(pad(0x5c)).chain_update(inner).finalize().into()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 4231 test case 2.
    #[test]
    fn hmac_sha256_matches_the_rfc() {
        assert_eq!(
            hex(&hmac(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn proof_checks() {
        let (t, n) = ("ab".repeat(32), nonce());
        let head = format!("HTTP/1.1 200 OK\r\nX-Mira-Proof: {}\r\n", proof(&t, &n));
        assert!(proven(&head, &t, &n));
        assert!(!proven(&head, &t, &nonce()));
        assert!(!proven("HTTP/1.1 200 OK\r\n", &t, &n));
    }

    #[test]
    fn token_is_created_once_and_private() {
        let d = std::env::temp_dir().join(format!("mira-auth-{}", std::process::id()));
        let cfg = d.join("config.json");
        let a = ensure(&cfg).unwrap();
        assert_eq!(a, ensure(&cfg).unwrap());
        assert_eq!(a.len(), 64);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path_for(&cfg)).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "only the owner may read it");
        }
        let _ = std::fs::remove_dir_all(d);
    }
}
