//! Sharing files and texts with paired phones, over whatever link is up
//! (the engine and protocol are `mira_xfer`; this is the PC's side).
//!
//! * Phone -> PC: saved in the Files folder (default Downloads/Mira) under a
//!   sanitized name, never overwriting (" (1)"), written to a hidden
//!   `.mira-<id>.part` (0600) and renamed only once its SHA-256 matched;
//!   then a notification (Open / Show in folder). Texts and links go to the
//!   clipboard (a setting) with a notification ("Open link"). Optional:
//!   ask before accepting (notification buttons, Admin → Files).
//! * PC -> phone: Admin → Files (upload, staged in Mira's config folder,
//!   0600, deleted when the transfer ends), the tray's "Send a file to
//!   phone…" and `mirad send`.
//!
//! Only sessions of trusted devices get an engine (see `session.rs`); a
//! revoked device's sessions are closed. Received files are never run:
//! "Open" on anything that would execute (`mira_xfer::name::risky`) shows
//! it in its folder instead.

use crate::config::{Config, FilesCfg};
use crate::security::{Security, hex, unhex};
use axum::body::Body;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use futures::StreamExt;
use mira_link::SessionHandle;
use mira_link::secure::Key;
use mira_proto::{FileMsg, ServerMsg, encode};
use mira_xfer::{Decision, Engine, Host, Offered, SessionLink, Status, Transfer};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use tokio::sync::watch;
use tracing::{info, warn};

/// Room left on the disk beyond the file itself.
const DISK_MARGIN: u64 = 64 << 20;
/// Largest file staged from the admin panel.
const MAX_UPLOAD: u64 = 64 << 30;
/// Desktop notifications and the clipboard (never from tests).
const DESKTOP: bool = !cfg!(test);

type Saver = Box<dyn Fn(FilesCfg) -> anyhow::Result<()> + Send + Sync>;
type TextHook = Box<dyn Fn(Key, &str) + Send + Sync>;

pub struct Files {
    config: watch::Receiver<Arc<Config>>,
    security: Arc<Security>,
    /// Staged uploads from the admin panel (in Mira's config folder).
    outbox: PathBuf,
    peers: Mutex<HashMap<Key, Peer>>,
    saver: OnceLock<Saver>,
    /// Told of every text from a phone (crate::continuity).
    text_hook: OnceLock<TextHook>,
    me: Weak<Files>,
}

struct Peer {
    engine: Engine,
    host: Arc<PcHost>,
    /// The session the engine talks through.
    session: Option<mira_link::SessionId>,
}

impl Files {
    pub fn new(config: watch::Receiver<Arc<Config>>, security: Arc<Security>, outbox: PathBuf) -> Arc<Self> {
        // Leftovers from a run that ended mid-transfer.
        let _ = std::fs::remove_dir_all(&outbox);
        Arc::new_cyclic(|me| Self {
            config,
            security,
            outbox,
            peers: Mutex::new(HashMap::new()),
            saver: OnceLock::new(),
            text_hook: OnceLock::new(),
            me: me.clone(),
        })
    }

    /// How settings changes are saved (the hub's config).
    pub fn set_saver(&self, f: impl Fn(FilesCfg) -> anyhow::Result<()> + Send + Sync + 'static) {
        let _ = self.saver.set(Box::new(f));
    }

    /// Who hears of texts from phones (the desktop API).
    pub fn set_text_hook(&self, f: impl Fn(Key, &str) + Send + Sync + 'static) {
        let _ = self.text_hook.set(Box::new(f));
    }

    pub fn cfg(&self) -> FilesCfg {
        self.config.borrow().files.clone()
    }

    fn max_size(&self) -> u64 {
        self.cfg().max_mb.max(1).saturating_mul(1 << 20)
    }

    /// Where files from phones go.
    pub fn folder(&self) -> PathBuf {
        match self.cfg().folder.filter(|f| !f.trim().is_empty()) {
            Some(f) => PathBuf::from(f),
            None => default_folder(),
        }
    }

    fn device_name(&self, key: &Key) -> String {
        let h = hex(key);
        self.security
            .devices()
            .into_iter()
            .find(|d| d.key == h)
            .map(|d| d.name)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "the phone".into())
    }

    /// The engine for a paired device (made on first use; it queues while
    /// the phone is away).
    fn engine(&self, key: Key) -> Engine {
        let mut peers = self.peers.lock().unwrap();
        if let Some(p) = peers.get(&key) {
            return p.engine.clone();
        }
        let name = self.device_name(&key);
        let host = Arc::new(PcHost { key, name: Mutex::new(name.clone()), files: self.me.clone(), temps: Mutex::default() });
        let engine = Engine::new(host.clone(), self.max_size(), &name);
        peers.insert(key, Peer { engine: engine.clone(), host, session: None });
        engine
    }

    /// A trusted device's session started: transfers to and from it go
    /// through it (and resume where they stopped).
    pub fn attach(&self, key: Key, session: &SessionHandle) {
        let engine = self.engine(key);
        engine.set_max_size(self.max_size());
        if let Some(p) = self.peers.lock().unwrap().get_mut(&key) {
            p.session = Some(session.id());
        }
        let wrap: fn(FileMsg) -> Vec<u8> = |m| encode(&ServerMsg::File(m));
        engine.set_link(Some(Arc::new(SessionLink { session: session.clone(), wrap })));
    }

    /// That session ended (a newer one may have taken over already).
    pub fn detach(&self, key: Key, session: mira_link::SessionId) {
        let mut peers = self.peers.lock().unwrap();
        if let Some(p) = peers.get_mut(&key)
            && p.session == Some(session)
        {
            p.session = None;
            p.engine.set_link(None);
        }
    }

    /// The phone told its name (its Hello).
    pub fn set_name(&self, key: Key, name: &str) {
        if name.is_empty() {
            return;
        }
        if let Some(p) = self.peers.lock().unwrap().get(&key) {
            *p.host.name.lock().unwrap() = name.to_string();
            p.engine.set_peer_name(name);
        }
    }

    /// A file message from a trusted device's session.
    pub fn on_phone_msg(&self, key: Key, m: FileMsg) {
        self.engine(key).peer(m);
    }

    /// Which device: a key (or 6+ characters of one) or a name; none = the
    /// connected one (the most recently seen if several).
    pub fn pick_device(&self, want: Option<&str>) -> Result<Key, String> {
        let devices = self.security.devices();
        let want = want.map(str::trim).filter(|w| !w.is_empty());
        let hits: Vec<_> = match want {
            Some(w) => devices
                .iter()
                .filter(|d| d.key == w || (w.len() >= 6 && d.key.starts_with(w)) || d.name.eq_ignore_ascii_case(w))
                .collect(),
            None => {
                let mut c: Vec<_> = devices.iter().filter(|d| self.security.is_connected(&d.key)).collect();
                c.sort_by_key(|d| std::cmp::Reverse(d.last_seen));
                c.into_iter().take(1).collect()
            }
        };
        match (hits.as_slice(), want) {
            ([d], _) => unhex(&d.key).ok_or_else(|| "bad device key".into()),
            ([], None) if devices.is_empty() => Err("No paired phone yet: pair one first (Admin → Devices)".into()),
            ([], None) => Err("No phone is connected: open Mira on the phone (or name one with --to)".into()),
            ([], Some(w)) => Err(format!("No paired device matches `{w}`")),
            (_, Some(w)) => Err(format!("Several devices match `{w}`: give more of the key")),
            (_, None) => unreachable!("one at most"),
        }
    }

    /// Queues files on this PC for a device.
    pub fn send_paths(&self, device: Option<&str>, paths: &[PathBuf]) -> Result<(Key, Vec<u64>), String> {
        let key = self.pick_device(device)?;
        let mut opened = Vec::new();
        for p in paths {
            let p = std::path::absolute(p).map_err(|e| format!("{}: {e}", p.display()))?;
            let meta = std::fs::metadata(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            if !meta.is_file() {
                return Err(format!("{}: not a file", p.display()));
            }
            let f = File::open(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
            opened.push((f, name, meta.len(), p));
        }
        let engine = self.engine(key);
        let ids = opened
            .into_iter()
            .map(|(f, name, size, p)| engine.send_file(f, &name, size, mime_of(&name), &p.display().to_string(), None))
            .collect();
        Ok((key, ids))
    }

    pub fn send_text(&self, device: Option<&str>, text: &str) -> Result<u64, String> {
        let key = self.pick_device(device)?;
        Ok(self.engine(key).send_text(text))
    }

    /// A transfer by id, and the engine it belongs to.
    fn find(&self, id: u64) -> Option<(Engine, Arc<PcHost>, Transfer)> {
        let peers = self.peers.lock().unwrap();
        peers.values().find_map(|p| {
            p.engine
                .snapshot()
                .transfers
                .into_iter()
                .find(|t| t.id == id)
                .map(|t| (p.engine.clone(), p.host.clone(), t))
        })
    }

    pub fn cancel(&self, id: u64) -> bool {
        self.find(id).map(|(e, _, _)| e.cancel(id)).is_some()
    }

    /// Accepts a file the user was asked about.
    pub fn accept(&self, id: u64) -> Result<(), String> {
        let (engine, host, t) = self.find(id).ok_or("No such transfer")?;
        if t.status != Status::Asking {
            return Err("It isn't waiting for an answer".into());
        }
        match host.prepare(id, t.size) {
            Ok((file, path)) => {
                engine.accept(id, file, &path);
                Ok(())
            }
            Err(reason) => {
                engine.decline(id, &reason);
                Err(reason)
            }
        }
    }

    pub fn decline(&self, id: u64) -> bool {
        self.find(id).map(|(e, _, _)| e.decline(id, "Declined on the PC")).is_some()
    }

    pub fn clear(&self) {
        for p in self.peers.lock().unwrap().values() {
            p.engine.clear();
        }
    }

    /// Is a file on its way, either direction?
    pub fn busy(&self) -> bool {
        use mira_xfer::Status;
        self.peers.lock().unwrap().values().any(|p| p.engine.snapshot().transfers.iter().any(|t| matches!(t.status, Status::Active | Status::Asking)))
    }

    /// For Admin → Files: every paired device with its transfers.
    pub fn list(&self) -> serde_json::Value {
        let peers = self.peers.lock().unwrap();
        let devices: Vec<_> = self
            .security
            .devices()
            .into_iter()
            .map(|d| {
                let snap = unhex(&d.key).and_then(|k| peers.get(&k)).map(|p| p.engine.snapshot()).unwrap_or_default();
                json!({
                    "key": d.key,
                    "name": d.name,
                    "connected": self.security.is_connected(&d.key),
                    "ready": snap.ready,
                    "max": snap.peer_max,
                    "transfers": snap.transfers,
                })
            })
            .collect();
        let cfg = self.cfg();
        json!({
            "folder": self.folder().display().to_string(),
            "default_folder": default_folder().display().to_string(),
            "settings": cfg,
            "devices": devices,
        })
    }

    /// Admin → Files → "Clipboard to phone", from the desktop API
    /// (`PUT /v1/settings`): saved the way the panel's switch saves it.
    pub(crate) fn set_clipboard_to_phone(&self, on: bool) -> anyhow::Result<()> {
        let mut c = self.cfg();
        c.clipboard_to_phone = on;
        self.save(c)
    }

    fn save(&self, c: FilesCfg) -> anyhow::Result<()> {
        match self.saver.get() {
            Some(s) => s(c.clone()),
            None => anyhow::bail!("settings can't be saved"),
        }?;
        for p in self.peers.lock().unwrap().values() {
            p.engine.set_max_size(c.max_mb.max(1).saturating_mul(1 << 20));
        }
        Ok(())
    }

    /// Stages an upload from the admin panel and queues it.
    async fn stage(&self, device: Option<&str>, name: &str, body: Body) -> Result<u64, String> {
        let key = self.pick_device(device)?;
        let name = mira_xfer::name::sanitize(name);
        std::fs::create_dir_all(&self.outbox).map_err(|e| e.to_string())?;
        private_dir(&self.outbox);
        let path = self.outbox.join(format!("{:016x}-{name}", rand::random::<u64>()));
        let mut f = tokio::fs::File::from_std(create_private(&path).map_err(|e| e.to_string())?);
        let mut size = 0u64;
        let mut stream = body.into_data_stream();
        let r: Result<(), String> = async {
            use tokio::io::AsyncWriteExt;
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|e| format!("upload interrupted: {e}"))?;
                size += chunk.len() as u64;
                if size > MAX_UPLOAD {
                    return Err("too big".into());
                }
                f.write_all(&chunk).await.map_err(|e| e.to_string())?;
            }
            f.flush().await.map_err(|e| e.to_string())
        }
        .await;
        drop(f);
        if let Err(e) = r {
            let _ = std::fs::remove_file(&path);
            return Err(e);
        }
        let file = File::open(&path).map_err(|e| e.to_string())?;
        let id = self.engine(key).send_file(file, &name, size, mime_of(&name), "", Some(path));
        Ok(id)
    }
}

/// `~/Downloads/Mira` (`%USERPROFILE%\Downloads\Mira`).
pub fn default_folder() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|u| u.download_dir().map(Path::to_path_buf).or_else(|| Some(u.home_dir().join("Downloads"))))
        .unwrap_or_else(|| PathBuf::from("Downloads"))
        .join("Mira")
}

/// The PC's side of one phone's engine.
struct PcHost {
    /// The device this host's engine talks to.
    key: Key,
    name: Mutex<String>,
    files: Weak<Files>,
    /// Incoming id -> its `.part` file.
    temps: Mutex<HashMap<u64, PathBuf>>,
}

impl PcHost {
    fn name(&self) -> String {
        self.name.lock().unwrap().clone()
    }

    /// A temporary file for an incoming transfer, after checking the room
    /// on the disk. Returns it and the folder (for lists).
    fn prepare(&self, id: u64, size: u64) -> Result<(File, String), String> {
        let files = self.files.upgrade().ok_or("Mira is stopping")?;
        let dir = files.folder();
        std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't make {}: {e}", dir.display()))?;
        if let Some(free) = free_space(&dir)
            && free < size.saturating_add(DISK_MARGIN)
        {
            return Err(format!("Not enough space on the PC ({} free)", mira_xfer_human(free)));
        }
        let temp = dir.join(format!(".mira-{id:x}.part"));
        let _ = std::fs::remove_file(&temp); // ours, from an earlier try
        let f = create_private(&temp).map_err(|e| format!("Couldn't save in {}: {e}", dir.display()))?;
        self.temps.lock().unwrap().insert(id, temp);
        Ok((f, dir.display().to_string()))
    }
}

impl Host for PcHost {
    fn offer(&self, o: &Offered) -> Decision {
        let Some(files) = self.files.upgrade() else {
            return Decision::Decline("Mira is stopping".into());
        };
        if files.cfg().ask {
            if !DESKTOP {
                return Decision::Ask;
            }
            let (id, from) = (o.id, self.name());
            let body = format!("{} ({})", o.name, mira_xfer_human(o.size));
            let weak = self.files.clone();
            tokio::spawn(async move {
                let title = format!("{from} wants to send a file");
                let acts = [("accept", "Accept"), ("decline", "Decline")];
                let pick = mira_platform::notify::send_with_actions(&title, &body, "document-save", &acts).await;
                let Some(files) = weak.upgrade() else { return };
                match pick.as_deref() {
                    Some("accept") => {
                        if let Err(e) = files.accept(id) {
                            warn!(%e, "accepting a file");
                        }
                    }
                    Some("decline") => {
                        files.decline(id);
                    }
                    _ => {} // still on Admin → Files
                }
            });
            return Decision::Ask;
        }
        match self.prepare(o.id, o.size) {
            Ok((file, path)) => Decision::Accept { file, path },
            Err(reason) => Decision::Decline(reason),
        }
    }

    fn received(&self, t: &Transfer) -> Result<String, String> {
        let temp = self.temps.lock().unwrap().remove(&t.id).ok_or("lost track of the file")?;
        let dir = temp.parent().map(Path::to_path_buf).unwrap_or_default();
        let path = mira_xfer::name::place(&temp, &dir, &t.name).map_err(|e| {
            let _ = std::fs::remove_file(&temp);
            format!("Couldn't save it: {e}")
        })?;
        readable(&path);
        info!(path = %path.display(), size = t.size, "file from the phone saved");
        let kind = if t.mime.starts_with("image/") {
            "Photo"
        } else if t.mime.starts_with("video/") {
            "Video"
        } else {
            "File"
        };
        let title = format!("{kind} from {}", self.name());
        let body = format!("{} ({})", t.name, mira_xfer_human(t.size));
        let risky = mira_xfer::name::risky(&t.name);
        let p = path.clone();
        DESKTOP.then(|| tokio::spawn(async move {
            let acts: &[(&str, &str)] =
                if risky { &[("default", "Show in folder"), ("show", "Show in folder")] } else { &[("default", "Open"), ("open", "Open"), ("show", "Show in folder")] };
            match mira_platform::notify::send_with_actions(&title, &body, "document-save", acts).await.as_deref() {
                Some("open") | Some("default") if !risky => open_file(&p),
                Some(_) => reveal(&p).await,
                None => {}
            }
        }));
        Ok(path.display().to_string())
    }

    fn discard(&self, t: &Transfer) {
        if let Some(p) = self.temps.lock().unwrap().remove(&t.id) {
            let _ = std::fs::remove_file(p);
        }
    }

    fn text(&self, _id: u64, text: &str) {
        let Some(files) = self.files.upgrade() else { return };
        if let Some(h) = files.text_hook.get() {
            h(self.key, text);
        }
        if !DESKTOP {
            return;
        }
        let clip = files.cfg().clipboard;
        let link = as_link(text);
        let (text, from) = (text.to_string(), self.name());
        tokio::spawn(async move {
            let copied = clip && mira_platform::desktop::copy_text(&text).await.is_ok();
            let title = format!("{} from {from}", if link.is_some() { "Link" } else { "Text" });
            let mut body: String = text.chars().take(200).collect();
            if copied {
                body.push_str("\n(copied)");
            }
            let mut acts: Vec<(&str, &str)> = Vec::new();
            if link.is_some() {
                acts.push(("open", "Open link"));
            }
            if !copied {
                acts.push(("copy", "Copy"));
            }
            match mira_platform::notify::send_with_actions(&title, &body, "edit-paste", &acts).await.as_deref() {
                Some("open") => {
                    if let Some(u) = link {
                        let _ = open::that_detached(u);
                    }
                }
                Some("copy") => {
                    let _ = mira_platform::desktop::copy_text(&text).await;
                }
                _ => {}
            }
        });
    }

    fn sent(&self, t: &Transfer, ok: bool) {
        if !ok {
            info!(name = %t.name, note = %t.note, "file to the phone not sent");
        }
    }
}

fn mira_xfer_human(n: u64) -> String {
    mira_xfer::human(n)
}

/// An http(s) link on its own (what "Open link" may open: never a local
/// file, a script or another scheme).
fn as_link(text: &str) -> Option<String> {
    let t = text.trim();
    let lower = t.to_ascii_lowercase();
    ((lower.starts_with("https://") || lower.starts_with("http://")) && !t.chars().any(char::is_whitespace) && t.len() < 4096)
        .then(|| t.to_string())
}

/// A guess from the extension (the phone files photos and videos into its
/// gallery by it).
pub fn mime_of(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "3gp" => "video/3gpp",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "txt" | "md" | "log" => "text/plain",
        "csv" => "text/csv",
        "json" => "application/json",
        "zip" => "application/zip",
        "apk" => "application/vnd.android.package-archive",
        _ => "application/octet-stream",
    }
}

/// Created new, readable by this user only (a `.part` or a staged upload).
fn create_private(p: &Path) -> std::io::Result<File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).read(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(p)
}

#[cfg_attr(not(unix), allow(unused_variables))]
fn private_dir(p: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700));
    }
}

/// A received file: rw-r--r--, never executable.
#[cfg_attr(not(unix), allow(unused_variables))]
fn readable(p: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o644));
    }
}

/// Bytes free for this user on the disk holding `dir`.
pub fn free_space(dir: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: a valid C string and a zeroed struct to fill.
        if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
            return None;
        }
        #[allow(clippy::unnecessary_cast)] // u32 on some targets
        Some(st.f_bavail as u64 * st.f_frsize as u64)
    }
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        use windows::core::HSTRING;
        let mut free = 0u64;
        // SAFETY: a valid path string and an out pointer on the stack.
        unsafe { GetDiskFreeSpaceExW(&HSTRING::from(dir.as_os_str()), Some(&mut free), None, None) }.ok()?;
        Some(free)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = dir;
        None
    }
}

/// Opens a received file with its default app (never one that would run).
pub fn open_file(p: &Path) {
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if mira_xfer::name::risky(&name) {
        return;
    }
    let _ = open::that_detached(p);
}

/// Shows a file in the file manager, selected.
pub async fn reveal(p: &Path) {
    #[cfg(target_os = "linux")]
    {
        let uri = file_uri(p);
        let shown = async {
            let conn = zbus::Connection::session().await?;
            conn.call_method(
                Some("org.freedesktop.FileManager1"),
                "/org/freedesktop/FileManager1",
                Some("org.freedesktop.FileManager1"),
                "ShowItems",
                &(vec![uri.as_str()], ""),
            )
            .await?;
            zbus::Result::Ok(())
        }
        .await;
        if shown.is_err()
            && let Some(dir) = p.parent()
        {
            let _ = open::that_detached(dir);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Windows paths can't hold quotes, so this can't break out.
        let _ = std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", p.display()))
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = tokio::process::Command::new("open").arg("-R").arg(p).status().await;
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    if let Some(dir) = p.parent() {
        let _ = open::that_detached(dir);
    }
}

/// `file:///…` with the path percent-encoded.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn file_uri(p: &Path) -> String {
    let mut s = String::from("file://");
    for b in p.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

/// `%20` etc. back to bytes (a portal's `file://` URIs).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---- picking files on the PC (tray) -----------------------------------------------

/// Lets the user pick files to send: the desktop portal, zenity or kdialog
/// on Linux, the system dialog on Windows and macOS. `None`: no way to ask
/// here (open the admin panel instead); `Some(empty)`: cancelled.
pub async fn choose_files() -> Option<Vec<PathBuf>> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(v) = portal_choose().await {
            return Some(v);
        }
        let tries: [(&str, &[&str]); 2] = [
            ("zenity", &["--file-selection", "--multiple", "--separator=\n", "--title=Send to phone"]),
            ("kdialog", &["--title", "Send to phone", "--getopenfilename", "--multiple", "--separate-output"]),
        ];
        for (prog, args) in tries {
            if let Ok(out) = tokio::process::Command::new(prog).args(args).output().await {
                return Some(lines(&out.stdout));
            }
        }
        None
    }
    #[cfg(windows)]
    {
        const PS: &str = "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; \
            $d.Multiselect = $true; $d.Title = 'Send to phone'; \
            if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { $d.FileNames -join \"`n\" }";
        let out = tokio::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", PS])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .output()
            .await
            .ok()?;
        Some(lines(&out.stdout))
    }
    #[cfg(target_os = "macos")]
    {
        const AS: &str = "set fs to choose file with prompt \"Send to phone\" with multiple selections allowed\n\
            set out to \"\"\nrepeat with f in fs\nset out to out & POSIX path of f & linefeed\nend repeat\nreturn out";
        let out = tokio::process::Command::new("osascript").args(["-e", AS]).output().await.ok()?;
        Some(lines(&out.stdout))
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    None
}

#[cfg_attr(not(any(target_os = "linux", windows, target_os = "macos")), allow(dead_code))]
fn lines(out: &[u8]) -> Vec<PathBuf> {
    String::from_utf8_lossy(out)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .collect()
}

/// xdg-desktop-portal's file chooser (works in sandboxes and on every
/// desktop with a portal backend).
#[cfg(target_os = "linux")]
async fn portal_choose() -> zbus::Result<Vec<PathBuf>> {
    use zbus::zvariant::{OwnedValue, Value};
    let conn = zbus::Connection::session().await?;
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.portal.Request")?
        .member("Response")?
        .build();
    let mut stream = zbus::MessageStream::for_match_rule(rule, &conn, Some(8)).await?;
    let token = format!("mira{}", rand::random::<u32>());
    let mut opts: HashMap<&str, Value> = HashMap::new();
    opts.insert("handle_token", Value::from(token.as_str()));
    opts.insert("multiple", Value::from(true));
    let reply = conn
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.FileChooser"),
            "OpenFile",
            &("", "Send to phone", opts),
        )
        .await?;
    let handle: zbus::zvariant::OwnedObjectPath = reply.body().deserialize()?;
    let wait = async {
        while let Some(Ok(msg)) = stream.next().await {
            if msg.header().path().map(|p| p.as_str()) != Some(handle.as_str()) {
                continue;
            }
            let (code, results): (u32, HashMap<String, OwnedValue>) = msg.body().deserialize()?;
            if code != 0 {
                return Ok(Vec::new()); // cancelled
            }
            let uris: Vec<String> = results.get("uris").and_then(|v| Vec::<String>::try_from(v.clone()).ok()).unwrap_or_default();
            return Ok(uris
                .iter()
                .filter_map(|u| u.strip_prefix("file://"))
                .map(|p| PathBuf::from(percent_decode(p)))
                .collect());
        }
        Err(zbus::Error::Failure("portal went away".into()))
    };
    tokio::time::timeout(std::time::Duration::from_secs(1800), wait)
        .await
        .map_err(|_| zbus::Error::Failure("timed out".into()))?
}

/// Tray: pick files and send them to the connected phone.
/// `files_page`: Admin → Files (a signed-in link), when no file is chosen.
pub async fn send_from_tray(files: Arc<Files>, files_page: String) {
    if let Err(e) = files.pick_device(None) {
        mira_platform::notify::send("Mira", &e).await;
        return;
    }
    let Some(paths) = choose_files().await else {
        let _ = open::that_detached(files_page);
        return;
    };
    if paths.is_empty() {
        return;
    }
    if let Err(e) = files.send_paths(None, &paths) {
        mira_platform::notify::send("Mira: not sent", &e).await;
    }
}

// ---- admin API ----------------------------------------------------------------------

type St = State<Arc<Files>>;

/// `/api/files*` (behind the admin panel's Host/Origin guard like the rest).
pub fn routes<S: Clone + Send + Sync + 'static>(files: Arc<Files>) -> Router<S> {
    Router::new()
        .route("/api/files", get(list))
        .route("/api/files/settings", put(settings))
        .route(
            "/api/files/upload",
            post(upload).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route("/api/files/send", post(send_paths))
        .route("/api/files/text", post(send_text))
        .route("/api/files/clear", post(clear))
        .route("/api/files/{id}/{action}", post(act))
        .with_state(files)
}

fn err(code: StatusCode, e: impl std::fmt::Display) -> Response {
    (code, Json(json!({ "error": e.to_string() }))).into_response()
}

async fn list(State(f): St) -> Json<serde_json::Value> {
    Json(f.list())
}

#[derive(Deserialize)]
struct SettingsBody {
    folder: Option<String>,
    ask: Option<bool>,
    clipboard: Option<bool>,
    max_mb: Option<u64>,
    clipboard_to_phone: Option<bool>,
}

async fn settings(State(f): St, Json(b): Json<SettingsBody>) -> Response {
    let mut c = f.cfg();
    if let Some(folder) = b.folder {
        let folder = folder.trim().to_string();
        if folder.is_empty() {
            c.folder = None;
        } else {
            if !Path::new(&folder).is_absolute() {
                return err(StatusCode::BAD_REQUEST, "The folder must be a full path");
            }
            c.folder = Some(folder);
        }
    }
    if let Some(a) = b.ask {
        c.ask = a;
    }
    if let Some(cl) = b.clipboard {
        c.clipboard = cl;
    }
    if let Some(m) = b.max_mb {
        c.max_mb = m.clamp(1, 1 << 20);
    }
    if let Some(on) = b.clipboard_to_phone {
        c.clipboard_to_phone = on;
    }
    match f.save(c) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
struct UploadQuery {
    name: String,
    device: Option<String>,
}

async fn upload(State(f): St, Query(q): Query<UploadQuery>, body: Body) -> Response {
    match f.stage(q.device.as_deref(), &q.name, body).await {
        Ok(id) => Json(json!({ "ok": true, "id": id })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct SendBody {
    paths: Vec<PathBuf>,
    device: Option<String>,
}

async fn send_paths(State(f): St, Json(b): Json<SendBody>) -> Response {
    if b.paths.is_empty() {
        return err(StatusCode::BAD_REQUEST, "no files");
    }
    match f.send_paths(b.device.as_deref(), &b.paths) {
        Ok((key, ids)) => Json(json!({ "ok": true, "ids": ids, "device": f.device_name(&key) })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct TextBody {
    text: String,
    device: Option<String>,
}

async fn send_text(State(f): St, Json(b): Json<TextBody>) -> Response {
    if b.text.trim().is_empty() || b.text.len() > 1 << 20 {
        return err(StatusCode::BAD_REQUEST, "empty or too long");
    }
    match f.send_text(b.device.as_deref(), &b.text) {
        Ok(id) => Json(json!({ "ok": true, "id": id })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

async fn clear(State(f): St) -> Json<serde_json::Value> {
    f.clear();
    Json(json!({ "ok": true }))
}

async fn act(State(f): St, UrlPath((id, action)): UrlPath<(u64, String)>) -> Response {
    let ok = |b: bool| {
        if b {
            Json(json!({ "ok": true })).into_response()
        } else {
            err(StatusCode::NOT_FOUND, "No such transfer")
        }
    };
    match action.as_str() {
        "cancel" => ok(f.cancel(id)),
        "decline" => ok(f.decline(id)),
        "accept" => match f.accept(id) {
            Ok(()) => ok(true),
            Err(e) => err(StatusCode::CONFLICT, e),
        },
        "open" | "reveal" => {
            // Only a file this PC received and still lists.
            let Some((_, _, t)) = f.find(id) else { return ok(false) };
            if t.outgoing || t.status != Status::Done || t.path.is_empty() {
                return err(StatusCode::CONFLICT, "Not a received file");
            }
            let p = PathBuf::from(&t.path);
            if !p.is_file() {
                return err(StatusCode::NOT_FOUND, "The file isn't there any more");
            }
            if action == "open" && !mira_xfer::name::risky(&t.name) {
                open_file(&p);
            } else {
                reveal(&p).await;
            }
            ok(true)
        }
        "folder" => {
            let dir = f.folder();
            let _ = std::fs::create_dir_all(&dir);
            let _ = open::that_detached(dir);
            ok(true)
        }
        _ => err(StatusCode::NOT_FOUND, "unknown action"),
    }
}

// ---- CLI ------------------------------------------------------------------------------

/// `mirad send <file>… [--to <device>]`: queues them on the running daemon
/// and follows them until they're done.
pub fn cli_send(admin: std::net::SocketAddr, paths: &[PathBuf], to: Option<&str>, wait: bool) -> anyhow::Result<()> {
    let paths: Vec<PathBuf> = paths.iter().map(std::path::absolute).collect::<Result<_, _>>()?;
    for p in &paths {
        if !p.is_file() {
            anyhow::bail!("{}: not a file", p.display());
        }
    }
    let body = json!({ "paths": paths, "device": to }).to_string();
    let (status, v) = crate::pairing::http(admin, "POST", "/api/files/send", Some(&body))?;
    if status != 200 {
        anyhow::bail!("{}", v["error"].as_str().unwrap_or("failed"));
    }
    let ids: Vec<u64> = v["ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64()).collect()).unwrap_or_default();
    let device = v["device"].as_str().unwrap_or("the phone").to_string();
    println!("sending {} file{} to {device}", ids.len(), if ids.len() == 1 { "" } else { "s" });
    if !wait {
        return Ok(());
    }
    let mut last: HashMap<u64, String> = HashMap::new();
    let mut ended: HashMap<u64, bool> = HashMap::new();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let (_, v) = crate::pairing::http(admin, "GET", "/api/files", None)?;
        let all: Vec<serde_json::Value> = v["devices"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|d| d["transfers"].as_array().cloned().unwrap_or_default())
            .collect();
        let mut open = 0;
        for id in &ids {
            let Some(t) = all.iter().find(|t| t["id"].as_u64() == Some(*id)) else { continue };
            let (st, name) = (t["status"].as_str().unwrap_or("?"), t["name"].as_str().unwrap_or("?"));
            let (done, size) = (t["done"].as_u64().unwrap_or(0), t["size"].as_u64().unwrap_or(0).max(1));
            let line = match st {
                "active" => format!("{name}: {}%", done * 100 / size),
                "done" => format!("{name}: sent"),
                "waiting" | "queued" | "asking" => format!("{name}: {}", t["note"].as_str().filter(|n| !n.is_empty()).unwrap_or(st)),
                _ => format!("{name}: {st} {}", t["note"].as_str().unwrap_or("")),
            };
            if matches!(st, "done" | "failed" | "cancelled") {
                ended.insert(*id, st == "done");
            } else {
                open += 1;
            }
            if last.get(id) != Some(&line) {
                println!("{line}");
                last.insert(*id, line);
            }
        }
        if open == 0 {
            break;
        }
    }
    let failed = ended.values().filter(|ok| !**ok).count();
    if failed > 0 {
        anyhow::bail!("{failed} not sent");
    }
    Ok(())
}

/// `mirad send --text "…"`.
pub fn cli_text(admin: std::net::SocketAddr, text: &str, to: Option<&str>) -> anyhow::Result<()> {
    let body = json!({ "text": text, "device": to }).to_string();
    let (status, v) = crate::pairing::http(admin, "POST", "/api/files/text", Some(&body))?;
    if status != 200 {
        anyhow::bail!("{}", v["error"].as_str().unwrap_or("failed"));
    }
    println!("sent");
    Ok(())
}

#[cfg(test)]
mod tests;
