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
//! binary in place and restarts. On Windows the asset is the Setup
//! (`windows-x86_64-setup`), run as a silent upgrade: Mira lives in Program
//! Files there, which it can't write itself. Phones are offered the new app
//! (they ask before installing) or update over USB with `adb install`.
//!
//! Without an `update_url` the manifest is the latest GitHub release's
//! ([DEFAULT_URL]); with `auto_update` on (the default) new releases are
//! installed by themselves.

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

/// Where releases come from unless Admin sets another manifest: the latest
/// GitHub release's `latest.json`.
pub const DEFAULT_URL: &str = "https://github.com/monishbl/mira/releases/latest/download/latest.json";

/// How often to look for a new release.
pub const EVERY: std::time::Duration = std::time::Duration::from_secs(3 * 3600);

/// This build's asset in a release: the Setup on Windows, the binary
/// elsewhere.
pub fn asset_key() -> String {
    if cfg!(windows) { format!("{}-setup", platform()) } else { platform() }
}

/// What [apply_self] did.
pub enum Applied {
    /// The binary was replaced: restart into it.
    Restart(PathBuf),
    /// The Setup is running; it stops this Mira and starts the new one.
    Installer,
}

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

/// Mira's release key (Ed25519): every manifest must carry a signature by
/// it in `<manifest>.sig` (hex), whatever server or file it comes from. A
/// stolen GitHub account or a swapped file can't push an update without it
/// (scripts/sign-manifest.sh; the private key never leaves the release PC).
#[cfg_attr(test, allow(dead_code))]
const UPDATE_KEY: &str = "822948cffd6c28ce7f6b03d6c0f0196bac80c9bbb638b4bc4adacf55ee7c3599";

/// Tests sign with a key of their own.
#[cfg(test)]
fn update_key() -> String {
    hex(test_key().verifying_key().as_bytes())
}
#[cfg(not(test))]
fn update_key() -> String {
    UPDATE_KEY.to_string()
}
#[cfg(test)]
fn test_key() -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[7; 32])
}

fn signed(manifest: &[u8], sig_hex: &str) -> bool {
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    let unhex = |s: &str| -> Option<Vec<u8>> {
        let s = s.trim();
        (s.len() % 2 == 0).then_some(())?;
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
    };
    let (Some(k), Some(s)) = (unhex(&update_key()), unhex(sig_hex)) else { return false };
    let (Ok(k), Ok(s)) = (<[u8; 32]>::try_from(k), <[u8; 64]>::try_from(s)) else { return false };
    VerifyingKey::from_bytes(&k).is_ok_and(|k| k.verify(manifest, &Signature::from_bytes(&s)).is_ok())
}

pub async fn check(http: &crate::net::Net, manifest_url: &str) -> Result<Manifest> {
    let bytes = fetch(http, manifest_url).await?;
    let sig = fetch(http, &format!("{manifest_url}.sig")).await.context("the release has no signature")?;
    if !signed(&bytes, &String::from_utf8_lossy(&sig)) {
        bail!("the release's signature doesn't match Mira's key: not installing it");
    }
    let mut m: Manifest = serde_json::from_slice(&bytes).context("parsing latest.json")?;
    // It names files and goes into the Setup's name: a plain version only.
    if m.version.is_empty() || m.version.len() > 32 || !m.version.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b)) {
        bail!("bad version in latest.json");
    }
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

/// SHA-256 of `b` as lowercase hex.
pub fn sha256_hex(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Installs the release: replaces the running binary with the verified
/// download, or (Windows) runs the verified Setup.
pub async fn apply_self(http: &crate::net::Net, m: &Manifest, dir: &Path) -> Result<Applied> {
    if let Some(why) = managed_elsewhere() {
        bail!(why);
    }
    let key = asset_key();
    let a = m.assets.get(&key).ok_or_else(|| anyhow!("no build for {key} in this release"))?;
    let bytes = download_verified(http, a).await?;
    if cfg!(windows) {
        return run_setup(&bytes, &m.version, dir).map(|()| Applied::Installer);
    }
    let exe = std::env::current_exe()?;
    let new = exe.with_extension("new");
    std::fs::write(&new, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
    }
    let (path, version) = (new.clone(), m.version.clone());
    if let Err(e) = tokio::task::spawn_blocking(move || starts_here(&path, &version)).await? {
        let _ = std::fs::remove_file(&new);
        skip(dir, &m.version);
        return Err(e);
    }
    // A running binary can be renamed (on Windows too), not overwritten.
    let old = exe.with_extension("old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old)?;
    if let Err(e) = std::fs::rename(&new, &exe) {
        let _ = std::fs::rename(&old, &exe); // roll back
        return Err(e.into());
    }
    let trial = Trial { version: m.version.trim_start_matches('v').to_string(), exe: exe.clone(), starts: 0 };
    let _ = std::fs::write(trial_file(dir), serde_json::to_vec(&trial)?);
    info!(version = %m.version, "updated mirad; restarting");
    Ok(Applied::Restart(exe))
}

/// Saves the Setup in Mira's folder and starts it as a silent upgrade
/// (Windows asks for admin rights once; the Setup stops this Mira and
/// starts the new one). Through PowerShell's Start-Process -Verb RunAs:
/// a plain spawn can't raise a UAC prompt.
fn run_setup(bytes: &[u8], version: &str, dir: &Path) -> Result<()> {
    let exe = dir.join(format!("Mira-Setup-{version}.exe"));
    let _ = std::fs::remove_file(&exe);
    std::fs::write(&exe, bytes)?;
    let want = sha256_hex(bytes);
    // Off the runtime: Windows' prompt holds the call until it's answered.
    std::thread::spawn(move || match run_elevated(&exe, &want, &["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"], false) {
        Ok(_) => {}
        Err(e) => tracing::warn!("Mira Setup: {e:#}"),
    });
    info!(version, "running the Mira Setup to update");
    Ok(())
}

/// Runs `exe` with admin rights (Windows asks) once it's checked: the file
/// is opened so nobody can change, replace or delete it (or rename its
/// folder) until the new process has started, and its checksum is taken
/// through that handle. Without that, another program running as this user
/// could swap the file in between and get admin rights. `wait`: until it
/// exits (its exit code); else until it started (0).
pub fn run_elevated(exe: &Path, sha256: &str, args: &[&str], wait: bool) -> Result<i32> {
    use std::io::Read;
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(1); // FILE_SHARE_READ: no writes, deletes or renames
    }
    let mut f = o.open(exe).with_context(|| format!("opening {}", exe.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        match f.read(&mut buf)? {
            0 => break,
            n => h.update(&buf[..n]),
        }
    }
    if !hex(&h.finalize()).eq_ignore_ascii_case(sha256.trim()) {
        bail!("{} changed after it was checked: not running it", exe.display());
    }
    let q = |s: &str| format!("'{}'", s.replace(['\'', '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}'], "''"));
    let list = args.iter().map(|a| q(a)).collect::<Vec<_>>().join(",");
    let list = if list.is_empty() { String::new() } else { format!(" -ArgumentList {list}") };
    let cmd = if wait {
        format!("$p = Start-Process -FilePath {}{list} -Verb RunAs -Wait -PassThru; exit $p.ExitCode", q(&exe.display().to_string()))
    } else {
        format!("Start-Process -FilePath {}{list} -Verb RunAs", q(&exe.display().to_string()))
    };
    let st = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &cmd])
        .status()
        .context("starting it")?;
    drop(f);
    match st.code() {
        Some(0) => Ok(0),
        Some(c) if wait => Ok(c),
        _ => bail!("it didn't start (the Windows prompt was declined?)"),
    }
}

/// Offers the release's phone app to connected phones (and those that
/// connect later); each phone asks its user before installing. Phones
/// already on this version ignore it.
pub async fn offer_phones(hub: &crate::hub::Hub, m: &Manifest) -> Result<()> {
    let a = m.android.as_ref().ok_or_else(|| anyhow!("this release has no Android app"))?;
    if hub.apk.borrow().as_ref().is_some_and(|x| x.sha256.eq_ignore_ascii_case(a.sha256.trim())) {
        return Ok(());
    }
    let bytes = download_verified(&hub.http, a).await?;
    hub.apk.send_replace(Some(std::sync::Arc::new(Apk {
        version: m.version.clone(),
        sha256: a.sha256.trim().to_ascii_lowercase(),
        bytes,
    })));
    info!(version = %m.version, "phone app offered to phones");
    Ok(())
}

/// Looks for a release now and every few hours. With auto-update on, a
/// newer one is installed (the PC restarts into it); once the PC is on the
/// release, its phone app is offered to the phones.
pub fn spawn_auto(hub: std::sync::Arc<crate::hub::Hub>) {
    tokio::spawn(async move {
        // Let the network come up after sign-in.
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        loop {
            let wait = match auto_once(&hub).await {
                Ok(wait) => wait,
                Err(e) => {
                    tracing::debug!("update check: {e:#}");
                    EVERY
                }
            };
            tokio::time::sleep(wait).await;
        }
    });
}

/// Returns when to look again.
async fn auto_once(hub: &std::sync::Arc<crate::hub::Hub>) -> Result<std::time::Duration> {
    if let Some(e) = hub.check_update().await {
        bail!(e);
    }
    let auto = hub.config.borrow().auto_update;
    if !auto {
        return Ok(EVERY);
    }
    let pending = hub.update.borrow().clone();
    match pending {
        Some(m) => {
            let dir = hub.config_path.parent().map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
            if managed_elsewhere().is_some() || skipped(&dir, &m.version) {
                return Ok(EVERY); // the admin panel still shows it
            }
            if let Some(why) = busy(hub).await {
                info!(version = %m.version, "update waits: {why}");
                return Ok(std::time::Duration::from_secs(5 * 60));
            }
            match apply_self(&hub.http, &m, &dir).await? {
                Applied::Restart(exe) => restart(exe),
                // Windows asks the user. Once per version: "No" means no
                // (the admin panel can still install it).
                Applied::Installer => skip(&dir, &m.version),
            }
        }
        None => {
            // Up to date: hand the phones this release's app.
            let url = hub.update_url();
            let m = check(&hub.http, &url).await?;
            if m.version.trim_start_matches('v') == VERSION && m.android.is_some() {
                offer_phones(hub, &m).await?;
            }
        }
    }
    Ok(EVERY)
}

/// Quit was asked for; `Some` = start this binary again afterwards.
static QUIT: std::sync::Mutex<Option<Option<PathBuf>>> = std::sync::Mutex::new(None);
static QUIT_ASKED: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Stops Mira the clean way (muted and lowered volumes put back, dev tasks
/// stopped), from any thread.
pub fn quit(then_start: Option<PathBuf>) {
    *QUIT.lock().unwrap() = Some(then_start);
    QUIT_ASKED.notify_one();
}

pub async fn quit_asked() {
    QUIT_ASKED.notified().await;
}

/// After the clean-up: exits if [`quit`] was called.
pub fn finish_quit() {
    match QUIT.lock().unwrap().take() {
        None => {}
        Some(None) => std::process::exit(0),
        Some(Some(exe)) => start_again(&exe),
    }
}

/// Restarts into the new binary, through the clean stop.
pub fn restart(exe: PathBuf) {
    quit(Some(exe));
}

/// Under Mira's own systemd unit (`MIRA_SUPERVISED=1`) a non-zero exit
/// makes systemd start it again; otherwise we launch the binary ourselves
/// first.
fn start_again(exe: &Path) -> ! {
    if std::env::var_os("MIRA_SUPERVISED").is_none() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let _ = std::process::Command::new(exe).args(args).spawn();
        std::process::exit(0);
    }
    std::process::exit(75);
}

// ---- a new version that doesn't work --------------------------------------------

/// A version just installed, until it has run for [`HEALTHY`].
#[derive(Deserialize, serde::Serialize)]
struct Trial {
    version: String,
    exe: PathBuf,
    starts: u32,
}

const HEALTHY: std::time::Duration = std::time::Duration::from_secs(60);
/// The start on which a version that never got healthy is given up.
/// (systemd itself gives up after 5 quick ones.)
const GIVE_UP_AT: u32 = 3;

fn trial_file(dir: &Path) -> PathBuf {
    dir.join("update-trial.json")
}

/// Versions not to install by themselves (one per line): they failed here,
/// or (Windows) the user was asked already.
fn skip_file(dir: &Path) -> PathBuf {
    dir.join("update-skip.txt")
}

fn skipped(dir: &Path, version: &str) -> bool {
    std::fs::read_to_string(skip_file(dir)).is_ok_and(|s| s.lines().any(|l| l.trim() == version))
}

fn skip(dir: &Path, version: &str) {
    if !skipped(dir, version) {
        let mut s = std::fs::read_to_string(skip_file(dir)).unwrap_or_default();
        s.push_str(version);
        s.push('\n');
        let _ = std::fs::write(skip_file(dir), s);
    }
}

#[derive(Debug, PartialEq)]
enum Start {
    Normal,
    OnTrial,
    /// Put back; start this one.
    WentBack(PathBuf),
}

fn count_start(dir: &Path, running: &str) -> Start {
    let file = trial_file(dir);
    let Some(mut t) = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Trial>(&b).ok()) else { return Start::Normal };
    if t.version != running {
        let _ = std::fs::remove_file(&file);
        return Start::Normal;
    }
    t.starts += 1;
    let old = t.exe.with_extension("old");
    if t.starts >= GIVE_UP_AT && old.exists() {
        let _ = std::fs::remove_file(&file);
        skip(dir, &t.version);
        let bad = t.exe.with_extension("failed");
        let _ = std::fs::remove_file(&bad);
        if std::fs::rename(&t.exe, &bad).is_ok() {
            if std::fs::rename(&old, &t.exe).is_ok() {
                return Start::WentBack(t.exe);
            }
            let _ = std::fs::rename(&bad, &t.exe);
        }
        return Start::Normal;
    }
    let _ = std::fs::write(&file, serde_json::to_vec(&t).unwrap_or_default());
    Start::OnTrial
}

/// Called first thing: counts the starts of a version just installed, and
/// goes back to the one before if it keeps dying.
pub fn on_start(dir: &Path) {
    match count_start(dir, VERSION) {
        Start::Normal => {}
        Start::WentBack(exe) => {
            tracing::error!("Mira {VERSION} kept stopping; going back to the version before it");
            start_again(&exe);
        }
        Start::OnTrial => {
            let file = trial_file(dir);
            tokio::spawn(async move {
                tokio::time::sleep(HEALTHY).await;
                let _ = std::fs::remove_file(file);
            });
        }
    }
}

/// Does the new binary start at all here (right CPU, libraries, glibc)?
fn starts_here(new: &Path, version: &str) -> Result<()> {
    let mut child = std::process::Command::new(new)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("the new version doesn't start on this PC")?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while child.try_wait()?.is_none() {
        if std::time::Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            bail!("the new version doesn't answer on this PC");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let out = child.wait_with_output()?;
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() || !said.split_whitespace().any(|w| w == version.trim_start_matches('v')) {
        bail!("the new version doesn't start on this PC: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// Why this copy of Mira can't replace itself, if it can't.
pub fn managed_elsewhere() -> Option<&'static str> {
    if cfg!(windows) {
        return installed_from_msi().then_some("Mira was installed from the .msi package: update it with the new .msi");
    }
    let exe = std::env::current_exe().ok()?;
    (exe.starts_with("/usr") && !exe.starts_with("/usr/local") || exe.starts_with("/nix") || exe.starts_with("/app"))
        .then_some("Mira was installed by your system's package manager: update it there")
}

#[cfg(windows)]
fn installed_from_msi() -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("reg")
        .args(["query", r"HKLM\SOFTWARE\Mira", "/v", "InstalledBy", "/reg:64"])
        .creation_flags(0x0800_0000) // no console window
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().any(|w| w == "msi"))
}
#[cfg(not(windows))]
fn installed_from_msi() -> bool {
    false
}

/// What an update would interrupt now, if anything.
async fn busy(hub: &crate::hub::Hub) -> Option<&'static str> {
    if crate::media::Live::any() {
        return Some("a phone's mic, camera or the PC's sound is in use");
    }
    if hub.files.busy() {
        return Some("a file is on its way");
    }
    if !hub.asks.list.borrow().asks.is_empty() {
        return Some("an AI question is waiting");
    }
    if crate::dev::runner().any_running() {
        return Some("a dev task is running");
    }
    if crate::meetings::current(hub).await.app.is_some() {
        return Some("a meeting is on");
    }
    None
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

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mira-upd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_version_that_keeps_dying_is_put_back() {
        let d = temp("trial");
        let exe = d.join("mirad");
        std::fs::write(&exe, "new").unwrap();
        std::fs::write(exe.with_extension("old"), "old").unwrap();
        let t = Trial { version: "9.9.9".into(), exe: exe.clone(), starts: 0 };
        std::fs::write(trial_file(&d), serde_json::to_vec(&t).unwrap()).unwrap();
        assert_eq!(count_start(&d, "9.9.9"), Start::OnTrial);
        assert_eq!(count_start(&d, "9.9.9"), Start::OnTrial);
        assert_eq!(count_start(&d, "9.9.9"), Start::WentBack(exe.clone()));
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
        assert!(skipped(&d, "9.9.9") && !skipped(&d, "9.9.8"));
        // The old version starts normally, and nothing is counted any more.
        assert_eq!(count_start(&d, "9.9.8"), Start::Normal);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn another_version_ends_the_trial() {
        let d = temp("other");
        let t = Trial { version: "2.0.0".into(), exe: d.join("mirad"), starts: 2 };
        std::fs::write(trial_file(&d), serde_json::to_vec(&t).unwrap()).unwrap();
        assert_eq!(count_start(&d, "2.0.1"), Start::Normal);
        assert!(!trial_file(&d).exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(unix)]
    #[test]
    fn a_binary_that_cannot_start_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let d = temp("starts");
        let make = |name: &str, body: &str| {
            let p = d.join(name);
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let good = make("good", "#!/bin/sh\necho mirad 3.1.0\n");
        let bad = make("bad", "#!/bin/sh\necho 'GLIBC_2.43 not found' >&2\nexit 1\n");
        assert!(starts_here(&good, "v3.1.0").is_ok());
        assert!(starts_here(&good, "3.2.0").is_err());
        assert!(starts_here(&bad, "3.1.0").unwrap_err().to_string().contains("GLIBC"));
        let _ = std::fs::remove_dir_all(d);
    }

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
    fn release_asset_and_source() {
        let k = asset_key();
        assert_eq!(k.ends_with("-setup"), cfg!(windows));
        assert!(DEFAULT_URL.starts_with("https://github.com/") && DEFAULT_URL.ends_with("/latest.json"));
        // A tagged release's assets keep their absolute links.
        assert_eq!(resolve(DEFAULT_URL, "https://x.example/a"), "https://x.example/a");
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

    /// The built-in key checks signatures made by scripts/sign-manifest.sh
    /// (openssl, hex) with the release key.
    #[test]
    fn release_key_checks_openssl_signatures() {
        use ed25519_dalek::{Signature, Verifier, VerifyingKey};
        let k: [u8; 32] = (0..32).map(|i| u8::from_str_radix(&UPDATE_KEY[i * 2..i * 2 + 2], 16).unwrap()).collect::<Vec<_>>().try_into().unwrap();
        let sig = "91738df7f81a36a87a4a828a79584c0cfda4841d96b1f1d9e88c15e9806c223d461aa1813339bcde31e6055c107903c0f0feec984121811d88b61ca368e83701";
        let s: [u8; 64] = (0..64).map(|i| u8::from_str_radix(&sig[i * 2..i * 2 + 2], 16).unwrap()).collect::<Vec<_>>().try_into().unwrap();
        assert!(VerifyingKey::from_bytes(&k).unwrap().verify(b"mira-update-key-check", &Signature::from_bytes(&s)).is_ok());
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
        std::fs::write(dir.join("latest.json"), &manifest).unwrap();
        let http = crate::net::Net::new(reqwest::Client::builder()).unwrap();
        let url = format!("file://{}", dir.join("latest.json").display());
        // Unsigned, or signed by another key: refused.
        assert!(check(&http, &url).await.is_err());
        use ed25519_dalek::Signer;
        let other = ed25519_dalek::SigningKey::from_bytes(&[8; 32]).sign(manifest.as_bytes());
        std::fs::write(dir.join("latest.json.sig"), hex(&other.to_bytes())).unwrap();
        assert!(check(&http, &url).await.is_err());
        let sig = test_key().sign(manifest.as_bytes());
        std::fs::write(dir.join("latest.json.sig"), hex(&sig.to_bytes())).unwrap();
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
