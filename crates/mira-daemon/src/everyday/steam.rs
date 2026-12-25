//! Steam: the installed games, last played first, and what's downloading,
//! from Steam's own files. A tap starts the game through Steam.

use super::{feed, row, span};
use crate::hub::Hub;
use anyhow::{Context, Result, bail};
use mira_proto::Feed;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, PartialEq, Clone)]
struct Game {
    id: u32,
    name: String,
    played: i64,
    /// Downloading or updating: how much is there, in percent.
    getting: Option<u8>,
}

/// `"key"  "value"` lines of Valve's text format; keys at any depth.
fn values<'a>(text: &'a str, key: &'a str) -> impl Iterator<Item = String> + 'a {
    text.lines().filter_map(move |l| {
        let mut q = l.trim().strip_prefix('"')?.splitn(2, '"');
        if !q.next()?.eq_ignore_ascii_case(key) {
            return None;
        }
        let v = q.next()?.trim().strip_prefix('"')?.strip_suffix('"')?;
        Some(v.replace("\\\\", "\\").replace("\\\"", "\""))
    })
}

fn game(manifest: &str) -> Option<Game> {
    let first = |k: &str| values(manifest, k).next();
    let num = |k: &str| first(k).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    let (id, name) = (first("appid")?.parse().ok()?, first("name")?);
    // Runtimes Steam installs by itself.
    if ["Proton", "Steam Linux Runtime", "Steamworks Common", "SteamVR"].iter().any(|p| name.starts_with(p)) {
        return None;
    }
    let (all, got) = (num("BytesToDownload"), num("BytesDownloaded"));
    let getting = (num("StateFlags") != 4 && all > 0 && got < all).then(|| (got * 100 / all) as u8);
    Some(Game { id, name, played: num("LastPlayed"), getting })
}

fn roots() -> Vec<PathBuf> {
    let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf()).unwrap_or_default();
    let mut v: Vec<PathBuf> = if cfg!(windows) {
        let mut v: Vec<PathBuf> = ["ProgramFiles(x86)", "ProgramFiles"].iter().filter_map(std::env::var_os).map(|p| PathBuf::from(p).join("Steam")).collect();
        v.extend(["C:\\Steam", "D:\\Steam", "D:\\Program Files (x86)\\Steam"].map(PathBuf::from));
        v
    } else if cfg!(target_os = "macos") {
        vec![home.join("Library/Application Support/Steam")]
    } else {
        [".local/share/Steam", ".steam/steam", ".var/app/com.valvesoftware.Steam/.local/share/Steam", "snap/steam/common/.local/share/Steam"].map(|p| home.join(p)).into()
    };
    v.retain(|p| p.join("steamapps").is_dir());
    v
}

/// Is Steam on this PC? (Offered on the phone only then.)
pub fn here() -> bool {
    !roots().is_empty()
}

/// Every library folder, each once (they link to each other).
fn libraries(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    for r in roots {
        let list = std::fs::read_to_string(r.join("steamapps/libraryfolders.vdf")).unwrap_or_default();
        for p in std::iter::once(r.clone()).chain(values(&list, "path").map(PathBuf::from)) {
            let p = p.join("steamapps");
            let p = p.canonicalize().unwrap_or(p);
            if p.is_dir() && !v.contains(&p) {
                v.push(p);
            }
        }
    }
    v
}

fn installed(libs: &[PathBuf]) -> Vec<Game> {
    let manifests = |d: &PathBuf| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p: &PathBuf| is_manifest(p)).collect::<Vec<_>>();
    let mut v: Vec<Game> = libs.iter().flat_map(manifests).filter_map(|p| game(&std::fs::read_to_string(p).ok()?)).collect();
    v.sort_by(|a, b| (b.getting.is_some(), b.played, &a.name).cmp(&(a.getting.is_some(), a.played, &b.name)));
    v
}

fn is_manifest(p: &Path) -> bool {
    p.extension().is_some_and(|e| e == "acf") && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("appmanifest_"))
}

fn games_feed(games: &[Game], now: i64) -> Feed {
    let rows = games.iter().take(40).map(|g| match g.getting {
        Some(p) => row(&g.name, "Downloading", format!("{p} %"), "blue", None),
        None => {
            let sub = if g.played > 0 { format!("Played {} ago", span(now - g.played)).replace("now ago", "just now") } else { "Not played yet".into() };
            row(&g.name, sub, "", "", Some(format!("steam:{}", g.id)))
        }
    });
    feed("Steam", if games.is_empty() { "No games here".into() } else { format!("{}", games.len()) }, rows.collect())
}

pub async fn games() -> Result<Feed> {
    tokio::task::spawn_blocking(|| {
        let r = roots();
        if r.is_empty() {
            return Ok(feed("Steam", "Steam isn't on this PC", vec![]));
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        Ok(games_feed(&installed(&libraries(&r)), now))
    })
    .await?
}

pub async fn tap(hub: Arc<Hub>, tap: String) -> Result<()> {
    let Some(id) = tap.strip_prefix("steam:").and_then(|i| i.parse::<u32>().ok()) else { bail!("bad tap") };
    hub.toast("Starting the game…");
    mira_platform::launch::launch(&format!("steam://rungameid/{id}"), &[]).context("Steam didn't start")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acf(id: u32, name: &str, more: &str) -> String {
        format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n\t\"name\"\t\t\"{name}\"\n{more}\n}}\n")
    }

    #[test]
    fn games_from_steams_files() {
        let dir = std::env::temp_dir().join(format!("mira-steam-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (a, b) = (dir.join("Steam/steamapps"), dir.join("Disk 2/steamapps"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let path = |p: &str| dir.join(p).display().to_string().replace('\\', "\\\\");
        std::fs::write(a.join("libraryfolders.vdf"), format!("\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}", path("Steam"), path("Disk 2"))).unwrap();
        std::fs::write(a.join("appmanifest_10.acf"), acf(10, "Old Game", "\t\"StateFlags\"\t\t\"4\"\n\t\"LastPlayed\"\t\t\"1000\"")).unwrap();
        std::fs::write(a.join("appmanifest_20.acf"), acf(20, "Proton 9.0", "")).unwrap();
        std::fs::write(b.join("appmanifest_30.acf"), acf(30, "New Game", "\t\"StateFlags\"\t\t\"4\"\n\t\"LastPlayed\"\t\t\"9000\"")).unwrap();
        std::fs::write(b.join("appmanifest_40.acf"), acf(40, "Coming", "\t\"StateFlags\"\t\t\"1026\"\n\t\"BytesToDownload\"\t\t\"200\"\n\t\"BytesDownloaded\"\t\t\"50\"")).unwrap();
        let g = installed(&libraries(&[dir.join("Steam")]));
        assert_eq!(g.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Coming", "New Game", "Old Game"]);
        let f = games_feed(&g, 9300);
        assert_eq!((f.items[0].trailing.as_str(), f.items[0].tap.is_none()), ("25 %", true));
        assert_eq!((f.items[1].sub.as_str(), f.items[1].tap.as_deref()), ("Played 5 min ago", Some("steam:30")));
        let _ = std::fs::remove_dir_all(dir);
    }
}
