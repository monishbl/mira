//! Auto-update (G7).
//!
//! The daemon reads a release manifest (`latest.json`, from http(s) or a
//! `file://` path you host anywhere):
//!
//! ```json
//! { "version": "0.2.0", "notes": "…",
//!   "assets": { "linux-x86_64": { "url": "…/mirad", "sha256": "…" },
//!               "windows-x86_64": { "url": "…/mirad.exe", "sha256": "…" } },
//!   "android": { "url": "…/app-arm64-v8a-release.apk", "sha256": "…" } }
//! ```
//!
//! Updating downloads the asset for this OS, checks its SHA-256, swaps the
//! binary in place and restarts. Phones update over USB with `adb install`.

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tracing::info;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Asset {
    pub url: String,
    pub sha256: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub assets: std::collections::BTreeMap<String, Asset>,
    #[serde(default)]
    pub android: Option<Asset>,
}

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// This build's asset key, e.g. "linux-x86_64".
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// "0.10.2" > "0.9.9" (numeric, dot-separated; pre-release tags ignored).
pub fn newer(candidate: &str, current: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.trim_start_matches('v')
            .split(['.', '-', '+'])
            .take(3)
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    };
    parse(candidate) > parse(current)
}

async fn fetch(http: &crate::net::Net, url: &str) -> Result<Vec<u8>> {
    if url.starts_with("file://") {
        let path = file_path(url).ok_or_else(|| anyhow!("{url} isn't a file on this PC"))?;
        return std::fs::read(&path).with_context(|| format!("reading {}", path.display()));
    }
    if !(url.starts_with("https://") || plain_http_ok(url)) {
        bail!("update URLs must be https:// or file:// (http:// only on this PC)");
    }
    let r = http
        .get(url)
        .timeout(std::time::Duration::from_secs(300))
        .send()
        .await?
        .error_for_status()?;
    Ok(r.bytes().await?.to_vec())
}

/// Plain http only to this PC: the manifest carries the checksums, so
/// anyone on the path of an http download (another machine on the Wi-Fi)
/// could swap both the binary and its checksum.
fn plain_http_ok(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else { return false };
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    let host = if let Some(v6) = host.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        host.split(':').next().unwrap_or("")
    };
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// The local file a `file://` URL names. On Windows that's
/// `file:///C:/dir/latest.json` (or `file://host/share/…`, a UNC path); the
/// loose `file://C:\dir\latest.json` people paste works too.
fn file_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    if cfg!(windows) {
        if rest.as_bytes().get(1) == Some(&b':') {
            return Some(PathBuf::from(rest));
        }
        return crate::lyrics::file_of(url);
    }
    Some(PathBuf::from(rest))
}

/// Resolves `rel` against the manifest URL's directory (a Windows path in a
/// `file://` URL may use backslashes).
fn resolve(base: &str, rel: &str) -> String {
    if rel.contains("://") {
        return rel.to_string();
    }
    let start = base.find("://").map_or(0, |i| i + 3);
    let seps: &[char] = if base.starts_with("file://") { &['/', '\\'] } else { &['/'] };
    match base[start..].rfind(seps) {
        Some(i) => format!("{}/{}", &base[..start + i], rel),
        None => rel.to_string(),
    }
}

pub async fn check(http: &crate::net::Net, manifest_url: &str) -> Result<Manifest> {
    let bytes = fetch(http, manifest_url).await?;
    let mut m: Manifest = serde_json::from_slice(&bytes).context("parsing latest.json")?;
    for a in m.assets.values_mut().chain(m.android.iter_mut()) {
        a.url = resolve(manifest_url, &a.url);
    }
    Ok(m)
}

async fn download_verified(http: &crate::net::Net, a: &Asset) -> Result<Vec<u8>> {
    let bytes = fetch(http, &a.url).await?;
    let got = hex(&Sha256::digest(&bytes));
    if !got.eq_ignore_ascii_case(a.sha256.trim()) {
        bail!("checksum mismatch for {} (got {got})", a.url);
    }
    Ok(bytes)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Replaces the running binary with the verified download. Returns the
/// path of the new binary.
pub async fn apply_self(http: &crate::net::Net, m: &Manifest) -> Result<PathBuf> {
    let a = m
        .assets
        .get(&platform())
        .ok_or_else(|| anyhow!("no build for {} in this release", platform()))?;
    let bytes = download_verified(http, a).await?;
    let exe = std::env::current_exe()?;
    let new = exe.with_extension("new");
    std::fs::write(&new, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
    }
    // A running binary can be renamed (on Windows too), not overwritten.
    let old = exe.with_extension("old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old)?;
    if let Err(e) = std::fs::rename(&new, &exe) {
        let _ = std::fs::rename(&old, &exe); // roll back
        return Err(e.into());
    }
    info!(version = %m.version, "updated mirad; restarting");
    Ok(exe)
}

/// Restarts into the new binary. Under Mira's own systemd unit
/// (`MIRA_SUPERVISED=1`) a non-zero exit makes systemd start it again;
/// otherwise we launch the new binary ourselves first.
pub fn restart(exe: &Path) -> ! {
    if std::env::var_os("MIRA_SUPERVISED").is_none() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let _ = std::process::Command::new(exe).args(args).spawn();
        std::process::exit(0);
    }
    std::process::exit(75);
}

/// A phone app update, downloaded and checked, offered to the phones.
pub struct Apk {
    pub version: String,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

/// Bytes per [`mira_proto::ServerMsg::ApkChunk`].
pub const APK_CHUNK: usize = 48 * 1024; // stays under the link's 64 KiB message size

/// Gets the release APK, offers it to every connected phone (they install
/// it themselves: no USB debugging needed) and, where adb is available,
/// installs it right away too.
pub async fn update_phones(hub: &crate::hub::Hub, m: &Manifest) -> Result<Vec<String>> {
    let a = m
        .android
        .as_ref()
        .ok_or_else(|| anyhow!("this release has no Android app"))?;
    let bytes = download_verified(&hub.http, a).await?;
    // In Mira's own folder, not the shared temp dir: another user there
    // could pre-create (or swap) the file before adb installs it.
    let apk = hub.config_path.with_file_name("phone-update.apk");
    crate::config::write_private(&apk, &bytes)?;
    hub.apk.send_replace(Some(std::sync::Arc::new(Apk {
        version: m.version.clone(),
        sha256: a.sha256.to_ascii_lowercase(),
        bytes,
    })));
    let mut results = vec!["offered to connected phones (they ask before installing)".to_string()];
    if let Ok(r) = install_apk(&apk).await {
        results.extend(r);
    }
    Ok(results)
}

pub async fn install_apk(apk: &Path) -> Result<Vec<String>> {
    let out = tokio::process::Command::new("adb")
        .arg("devices")
        .output()
        .await
        .context("adb not found")?;
    let serials: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .skip(1)
        .filter_map(|l| {
            let mut c = l.split_whitespace();
            match (c.next(), c.next()) {
                (Some(s), Some("device")) => Some(s.to_string()),
                _ => None,
            }
        })
        .collect();
    if serials.is_empty() {
        bail!("no phone connected over USB");
    }
    let mut results = Vec::new();
    for s in serials {
        let o = tokio::process::Command::new("adb")
            .args(["-s", &s, "install", "-r"])
            .arg(apk)
            .output()
            .await?;
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        let res = if text.contains("Success") {
            "updated".to_string()
        } else if text.contains("INSTALL_FAILED_UPDATE_INCOMPATIBLE") {
            "different signing key: uninstall the old app first, then update".to_string()
        } else {
            text.lines().last().unwrap_or("failed").trim().to_string()
        };
        results.push(format!("{s}: {res}"));
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_only_on_this_pc() {
        assert!(plain_http_ok("http://127.0.0.1:8000/latest.json"));
        assert!(plain_http_ok("http://localhost/x"));
        assert!(plain_http_ok("http://[::1]:9/x"));
        assert!(!plain_http_ok("http://192.168.1.2/latest.json"));
        assert!(!plain_http_ok("http://127.0.0.1.evil.example/x"));
        assert!(!plain_http_ok("http://localhost@evil.example/x"));
        assert!(!plain_http_ok("https://example.com/x"));
    }

    #[test]
    fn versions() {
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("v1.0.0", "0.99.0"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0-beta", "0.1.0"));
    }

    #[test]
    fn relative_asset_urls() {
        assert_eq!(
            resolve("https://x/rel/latest.json", "mirad"),
            "https://x/rel/mirad"
        );
        assert_eq!(
            resolve("file:///srv/mira/latest.json", "mirad"),
            "file:///srv/mira/mirad"
        );
        assert_eq!(
            resolve(r"file://C:\srv\mira\latest.json", "mirad.exe"),
            r"file://C:\srv\mira/mirad.exe"
        );
        assert_eq!(
            resolve("https://x/latest.json", "https://cdn/y"),
            "https://cdn/y"
        );
    }

    #[tokio::test]
    async fn verifies_checksums_from_file_manifests() {
        let dir = std::env::temp_dir().join(format!("mira-upd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("payload"), b"hello").unwrap();
        let good = hex(&Sha256::digest(b"hello"));
        let manifest = format!(
            r#"{{"version":"9.9.9","assets":{{"{}":{{"url":"payload","sha256":"{good}"}}}},"android":{{"url":"payload","sha256":"00"}}}}"#,
            platform()
        );
        std::fs::write(dir.join("latest.json"), manifest).unwrap();
        let http = crate::net::Net::new(reqwest::Client::builder()).unwrap();
        let m = check(
            &http,
            &format!("file://{}", dir.join("latest.json").display()),
        )
        .await
        .unwrap();
        assert!(newer(&m.version, VERSION));
        // A proper Windows file URL (file:///C:/dir/latest.json) too.
        if cfg!(windows) {
            let url = format!("file:///{}", dir.join("latest.json").display()).replace('\\', "/");
            let m2 = check(&http, &url).await.unwrap();
            assert_eq!(download_verified(&http, &m2.assets[&platform()]).await.unwrap(), b"hello");
        }
        assert_eq!(
            download_verified(&http, &m.assets[&platform()])
                .await
                .unwrap(),
            b"hello"
        );
        assert!(
            download_verified(&http, m.android.as_ref().unwrap())
                .await
                .is_err(),
            "bad checksum must fail"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
