//! The newest files in Downloads, and the notes changed last in Obsidian's
//! vaults (or any folders you name).

use super::{feed, row, span};
use crate::hub::Hub;
use anyhow::{Context, Result, bail};
use mira_proto::{Feed, FeedItem};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const MOST: usize = 20;
/// Folders inside folders, and files looked at, for notes.
const DEEP: usize = 6;
const LOOKED_AT: usize = 20_000;

/// Opened as themselves; for anything else (programs, scripts) the folder
/// opens instead, so a tap never runs a download.
const SAFE: [&str; 40] = [
    "pdf", "txt", "md", "rtf", "csv", "doc", "docx", "odt", "xls", "xlsx", "ods", "ppt", "pptx", "odp", "epub", "png", "jpg", "jpeg", "gif", "webp", "avif", "heic", "bmp", "mp3", "flac", "ogg", "opus", "m4a", "wav", "mp4", "mkv", "webm", "mov",
    "avi", "m4v", "ics", "vcf", "zip", "7z", "rar",
];

fn ext(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// A browser is still writing it.
fn unfinished(p: &Path) -> bool {
    ["crdownload", "part", "partial", "download", "opdownload"].contains(&ext(p).as_str())
}

fn size(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1} GB", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{} MB", n >> 20),
        n => format!("{} KB", n.div_ceil(1024)),
    }
}

struct Seen {
    path: PathBuf,
    size: u64,
    at: u64,
    dir: bool,
}

fn seen(path: PathBuf) -> Option<Seen> {
    let m = std::fs::metadata(&path).ok()?;
    let at = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(Seen { path, size: m.len(), at, dir: m.is_dir() })
}

fn hidden(p: &Path) -> bool {
    p.file_name().is_none_or(|n| n.to_string_lossy().starts_with('.'))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn newest(dir: &Path) -> Vec<Seen> {
    let mut v: Vec<Seen> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| !hidden(p)).filter_map(seen).collect();
    v.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.path.cmp(&b.path)));
    v.truncate(MOST);
    v
}

fn name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn download_row(s: &Seen, now: u64) -> FeedItem {
    let ago = span(now.saturating_sub(s.at) as i64);
    if unfinished(&s.path) && now.saturating_sub(s.at) < 120 {
        return row(name(&s.path.with_extension("")), format!("downloading · {}", size(s.size)), "", "blue", None);
    }
    row(name(&s.path), if s.dir { "folder".into() } else { size(s.size) }, ago, "", Some(format!("file:{}", s.path.display())))
}

pub async fn downloads() -> Result<Feed> {
    tokio::task::spawn_blocking(|| {
        let dir = directories::UserDirs::new().map(|d| d.download_dir().map_or_else(|| d.home_dir().join("Downloads"), Path::to_path_buf));
        let dir = dir.filter(|d| d.is_dir()).context("There's no Downloads folder")?;
        let v = newest(&dir);
        Ok(feed("Recent downloads", if v.is_empty() { "Nothing in Downloads" } else { "" }, v.iter().map(|s| download_row(s, now())).collect()))
    })
    .await?
}

/// Folders that OneDrive, Google Drive, Dropbox, iCloud and Nextcloud keep
/// in step on this PC. (Their web lists of recent files are closed to apps
/// like this, or gone.)
fn synced() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"].iter().filter_map(|k| std::env::var_os(k)).map(PathBuf::from).collect();
    if let Some(d) = directories::BaseDirs::new() {
        let ours = |n: &str| ["onedrive", "google drive", "googledrive", "google-drive", "dropbox", "nextcloud"].iter().any(|k| n.to_lowercase().starts_with(k));
        let inside = |p: PathBuf, all: bool| std::fs::read_dir(p).into_iter().flatten().flatten().filter(|e| all || ours(&e.file_name().to_string_lossy())).map(|e| e.path()).collect::<Vec<_>>();
        v.extend(inside(d.home_dir().into(), false));
        v.extend(inside(d.home_dir().join("Library/CloudStorage"), true));
    }
    #[cfg(windows)]
    v.push("G:\\My Drive".into());
    v.retain(|p| p.is_dir());
    v.sort();
    v.dedup();
    v
}

/// Asked at every settings change: looks at the disk once a minute at most.
pub fn has_synced() -> bool {
    static LAST: std::sync::Mutex<Option<(std::time::Instant, bool)>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    match *last {
        Some((at, v)) if at.elapsed().as_secs() < 60 => v,
        _ => {
            let v = !synced().is_empty();
            *last = Some((std::time::Instant::now(), v));
            v
        }
    }
}

pub async fn cloud() -> Result<Feed> {
    tokio::task::spawn_blocking(|| {
        let mut left = LOOKED_AT;
        let mut v: Vec<(Seen, String)> = synced().iter().flat_map(|d| files_in(d, &mut left, |_| true).into_iter().map(|s| (s, name(d))).collect::<Vec<_>>()).collect();
        v.sort_by(|a, b| b.0.at.cmp(&a.0.at));
        v.truncate(MOST);
        let rows = v.iter().map(|(s, from)| row(name(&s.path), from, span(now().saturating_sub(s.at) as i64), "blue", Some(format!("file:{}", s.path.display()))));
        Ok(feed("Synced files", if v.is_empty() { "No files yet" } else { "" }, rows.collect()))
    })
    .await?
}

/// The vaults Obsidian knows.
fn vaults(config: &Path) -> Vec<PathBuf> {
    let places = [config.join("obsidian/obsidian.json"), config.join("../.var/app/md.obsidian.Obsidian/config/obsidian/obsidian.json")];
    let v = places.iter().filter_map(|p| std::fs::read(p).ok()).filter_map(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    v.flat_map(|j| j["vaults"].as_object().into_iter().flatten().filter_map(|(_, v)| v["path"].as_str().map(PathBuf::from)).collect::<Vec<_>>()).filter(|p| p.is_dir()).collect()
}

fn all_vaults(own: &[String]) -> Vec<PathBuf> {
    let mut v = directories::BaseDirs::new().map(|d| vaults(d.config_dir())).unwrap_or_default();
    for p in own.iter().map(PathBuf::from).filter(|p| p.is_dir()) {
        if !v.contains(&p) {
            v.push(p);
        }
    }
    v
}

pub fn has_notes(own: &[String]) -> bool {
    !all_vaults(own).is_empty()
}

fn notes_in(vault: &Path, left: &mut usize) -> Vec<Seen> {
    files_in(vault, left, |p| ext(p) == "md")
}

fn files_in(vault: &Path, left: &mut usize, wanted: impl Fn(&Path) -> bool) -> Vec<Seen> {
    let mut out = Vec::new();
    let mut todo = vec![(vault.to_path_buf(), 0)];
    while let Some((dir, depth)) = todo.pop() {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if *left == 0 {
                return out;
            }
            *left -= 1;
            let (p, Ok(t)) = (e.path(), e.file_type()) else { continue };
            if hidden(&p) {
                continue;
            }
            if t.is_dir() && depth < DEEP {
                todo.push((p, depth + 1));
            } else if t.is_file() && wanted(&p) {
                out.extend(seen(p));
            }
        }
    }
    out
}

pub async fn notes(hub: Arc<Hub>) -> Result<Feed> {
    let own = super::cfg(&hub).notes;
    tokio::task::spawn_blocking(move || {
        let vaults = all_vaults(&own);
        let mut left = LOOKED_AT;
        let mut v: Vec<(Seen, String)> = vaults.iter().flat_map(|d| notes_in(d, &mut left).into_iter().map(|s| (s, name(d))).collect::<Vec<_>>()).collect();
        v.sort_by(|a, b| b.0.at.cmp(&a.0.at));
        v.truncate(MOST);
        let rows = v.iter().map(|(s, vault)| row(name(&s.path.with_extension("")), if vaults.len() > 1 { vault.as_str() } else { "" }, span(now().saturating_sub(s.at) as i64), "purple", Some(format!("note:{}", s.path.display()))));
        Ok(feed("Notes", if v.is_empty() { "No notes yet" } else { "" }, rows.collect()))
    })
    .await?
}

/// What opens for a file: itself when that can't run anything.
fn opens(p: &Path) -> Option<PathBuf> {
    if p.is_dir() || SAFE.contains(&ext(p).as_str()) { Some(p.to_path_buf()) } else { p.parent().map(Path::to_path_buf) }
}

pub async fn tap(hub: Arc<Hub>, tap: String) -> Result<()> {
    if let Some(p) = tap.strip_prefix("note:").map(PathBuf::from) {
        if !p.exists() {
            bail!("That note isn't there any more");
        }
        let known = directories::BaseDirs::new().map(|d| vaults(d.config_dir())).unwrap_or_default().iter().any(|v| p.starts_with(v));
        if known {
            let u = reqwest::Url::parse_with_params("obsidian://open", [("path", p.to_string_lossy())])?;
            // Obsidian wants spaces as %20.
            return mira_platform::launch::launch(&u.as_str().replace('+', "%20"), &[]).context("Obsidian didn't open");
        }
        return open::that_detached(opens(&p).context("bad path")?).context("the note didn't open");
    }
    let p = PathBuf::from(tap.strip_prefix("file:").context("bad tap")?);
    let _ = hub;
    if !p.exists() {
        bail!("That file isn't there any more");
    }
    open::that_detached(opens(&p).context("bad path")?).context("the file didn't open")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_and_notes() {
        let dir = std::env::temp_dir().join(format!("mira-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let vault = dir.join("Vault");
        std::fs::create_dir_all(vault.join("sub/.obsidian")).unwrap();
        for f in ["Vault/a.md", "Vault/sub/b c.md", "Vault/sub/.obsidian/no.md", "Vault/pic.png", "x.pdf", "run.sh", "film.mkv.crdownload", ".hidden"] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        let mut left = 100;
        let mut n: Vec<String> = notes_in(&vault, &mut left).iter().map(|s| name(&s.path)).collect();
        n.sort();
        assert_eq!(n, ["a.md", "b c.md"]);
        assert_eq!(notes_in(&vault, &mut 1).len() <= 1, true);

        let v = newest(&dir);
        assert_eq!(v.len(), 4, "hidden files stay hidden");
        let part = v.iter().find(|s| unfinished(&s.path)).unwrap();
        let r = download_row(part, part.at + 5);
        assert_eq!((r.title.as_str(), r.tap), ("film.mkv", None));

        assert_eq!(opens(&dir.join("x.pdf")).unwrap(), dir.join("x.pdf"));
        assert_eq!(opens(&dir.join("run.sh")).unwrap(), dir, "programs never run from a tap");

        std::fs::create_dir_all(dir.join("obsidian")).unwrap();
        std::fs::write(dir.join("obsidian/obsidian.json"), serde_json::json!({"vaults": {"1": {"path": vault}, "2": {"path": "/gone"}}}).to_string()).unwrap();
        assert_eq!(vaults(&dir), [vault]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sizes() {
        assert_eq!([size(1), size(5 << 20), size(3 << 30)], ["1 KB", "5 MB", "3.0 GB"]);
    }
}
