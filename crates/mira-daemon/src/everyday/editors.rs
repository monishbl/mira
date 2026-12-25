//! Projects last opened in VS Code and the editors built on it (Cursor,
//! Windsurf, VSCodium), from the note each keeps per folder. A tap opens
//! the folder in that editor.

use super::{feed, row, span};
use crate::hub::Hub;
use anyhow::{Context, Result, bail};
use mira_proto::Feed;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// (settings folder, name, its command, its link scheme)
const EDITORS: [(&str, &str, &str); 5] =
    [("Code", "VS Code", "vscode"), ("Cursor", "Cursor", "cursor"), ("Windsurf", "Windsurf", "windsurf"), ("VSCodium", "VSCodium", "vscodium"), ("Code - Insiders", "VS Code Insiders", "vscode-insiders")];

#[derive(Debug, PartialEq, Clone)]
struct Project {
    dir: PathBuf,
    editor: usize,
    /// Seconds since 1970.
    used: u64,
}

/// `file:///home/a/My%20app` → its path; other machines' folders → None.
fn path_of(url: &str) -> Option<PathBuf> {
    reqwest::Url::parse(url).ok().filter(|u| u.scheme() == "file")?.to_file_path().ok()
}

fn opened(config: &Path) -> Vec<Project> {
    let mut v: Vec<Project> = Vec::new();
    for (editor, (folder, ..)) in EDITORS.iter().enumerate() {
        for d in std::fs::read_dir(config.join(folder).join("User/workspaceStorage")).into_iter().flatten().flatten() {
            let Some(j) = std::fs::read(d.path().join("workspace.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) else { continue };
            let Some(dir) = j["folder"].as_str().or(j["workspace"].as_str()).and_then(path_of).filter(|p| p.exists()) else { continue };
            // Its database is written while the project is open.
            let at = |p: PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            let used = at(d.path().join("state.vscdb")).max(at(d.path()));
            match v.iter_mut().find(|p| p.dir == dir && p.editor == editor) {
                Some(p) => p.used = p.used.max(used),
                None => v.push(Project { dir, editor, used }),
            }
        }
    }
    v.sort_by(|a, b| b.used.cmp(&a.used).then_with(|| a.dir.cmp(&b.dir)));
    v.truncate(20);
    v
}

/// The branch a folder is on ("" when it has none).
fn branch(dir: &Path) -> String {
    let head = std::fs::read_to_string(dir.join(".git/HEAD")).unwrap_or_default();
    head.trim().strip_prefix("ref: refs/heads/").unwrap_or_default().to_string()
}

fn projects_feed(list: &[Project], now: u64) -> Feed {
    let several = list.iter().any(|p| p.editor != list[0].editor);
    let rows = list.iter().map(|p| {
        let name = p.dir.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let sub: Vec<String> = [several.then(|| EDITORS[p.editor].1.to_string()), Some(branch(&p.dir)).filter(|b| !b.is_empty())].into_iter().flatten().collect();
        row(name, sub.join(" · "), span(now.saturating_sub(p.used) as i64), "blue", Some(format!("{}:{}", p.editor, p.dir.display())))
    });
    feed("Projects", if list.is_empty() { "No editor projects yet" } else { "" }, rows.collect())
}

/// The file open in this project, from the editor's window title
/// ("● main.rs - mira - Visual Studio Code").
fn open_file(title: &str, project: &str) -> Option<String> {
    let parts: Vec<&str> = title.split(['—', '–']).flat_map(|p| p.split(" - ")).map(str::trim).collect();
    let at = parts.iter().position(|p| *p == project || p.strip_prefix(project).is_some_and(|r| r.starts_with(" [") || r.starts_with(" (")))?;
    (at > 0).then(|| parts[0].trim_start_matches(['●', ' ']).to_string()).filter(|f| !f.is_empty())
}

pub async fn recent(hub: Arc<Hub>) -> Result<Feed> {
    let title = hub.focus.borrow().as_ref().filter(|f| ["code", "cursor", "windsurf", "codium"].iter().any(|e| f.app.contains(e))).map(|f| f.title.clone());
    let mut f = projects().await?;
    if let Some(t) = title {
        for i in &mut f.items {
            if let Some(file) = open_file(&t, &i.title) {
                i.sub = [i.sub.as_str(), file.as_str()].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ");
                i.accent = "green".into();
            }
        }
    }
    Ok(f)
}

async fn projects() -> Result<Feed> {
    tokio::task::spawn_blocking(|| {
        let dir = directories::BaseDirs::new().context("no home folder")?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        Ok(projects_feed(&opened(dir.config_dir()), now))
    })
    .await?
}

/// `vscode://file/home/a/My%20app`: works without the editor's command
/// being on the PATH.
fn link(editor: usize, dir: &Path) -> Result<String> {
    let u = reqwest::Url::from_file_path(dir).ok().context("bad folder")?;
    // A trailing slash says it's a folder.
    let end = if dir.is_dir() { "/" } else { "" };
    Ok(format!("{}://file{}{end}", EDITORS[editor].2, u.path().trim_end_matches('/')))
}

pub async fn tap(_: Arc<Hub>, tap: String) -> Result<()> {
    let Some((e, dir)) = tap.split_once(':').and_then(|(e, d)| Some((e.parse::<usize>().ok()?, PathBuf::from(d)))).filter(|(e, _)| *e < EDITORS.len()) else { bail!("bad tap") };
    if !dir.exists() {
        bail!("That folder isn't there any more");
    }
    mira_platform::launch::launch(&link(e, &dir)?, &[]).with_context(|| format!("{} didn't open", EDITORS[e].1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_open_file() {
        assert_eq!(open_file("● main.rs - mira - Visual Studio Code", "mira").as_deref(), Some("main.rs"));
        assert_eq!(open_file("a-b.md — site — Cursor", "site").as_deref(), Some("a-b.md"));
        assert_eq!(open_file("mira - Visual Studio Code", "mira"), None);
        assert_eq!(open_file("main.rs - other - Visual Studio Code", "mira"), None);
    }

    #[test]
    fn projects_from_the_editors_notes() {
        let dir = std::env::temp_dir().join(format!("mira-editors-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = dir.join("My app");
        std::fs::create_dir_all(app.join(".git")).unwrap();
        std::fs::write(app.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let note = |editor: &str, id: &str, text: String| {
            let d = dir.join(editor).join("User/workspaceStorage").join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("workspace.json"), text).unwrap();
        };
        let url = reqwest::Url::from_file_path(&app).unwrap();
        note("Code", "a", format!("{{\"folder\":\"{url}\"}}"));
        note("Code", "b", "{\"folder\":\"vscode-remote://ssh-remote%2Bbox/srv\"}".into());
        note("Code", "c", "{\"folder\":\"file:///gone/away\"}".into());
        note("Cursor", "d", format!("{{\"folder\":\"{url}\"}}"));
        let v = opened(&dir);
        assert_eq!(v.len(), 2, "{v:?}");
        let f = projects_feed(&v, v[0].used);
        assert_eq!(f.items[0].title, "My app");
        assert!(f.items.iter().any(|i| i.sub == "Cursor · main"));
        let l = link(0, &app).unwrap();
        assert!(l.starts_with("vscode://file/") && l.ends_with("/My%20app/"), "{l}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
