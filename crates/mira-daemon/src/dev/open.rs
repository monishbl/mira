//! "Open a project": the folders inside one you choose, newest work first;
//! a tap runs your command there (an editor, a terminal, an AI agent).
//! The phone only says which of the listed folders; the command is set in
//! the admin panel and never meets a shell.

use super::servers;
use crate::hub::Hub;
use anyhow::{Result, anyhow, bail};
use mira_proto::{Feed, FeedItem};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const FEED: &str = "projects";
const MOST: usize = 40;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct OpenCfg {
    /// "~/Projects"
    pub folder: String,
    /// "code {dir}": `{dir}` is the project's folder.
    pub command: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    pub dir: PathBuf,
    pub branch: String,
    /// Seconds since 1970.
    pub worked: u64,
}

fn at(p: &Path) -> u64 {
    std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

fn branch(dir: &Path) -> String {
    let head = std::fs::read_to_string(dir.join(".git/HEAD")).unwrap_or_default();
    head.trim().strip_prefix("ref: refs/heads/").unwrap_or_default().to_string()
}

fn folders(dir: &Path) -> Vec<PathBuf> {
    let list = std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).map(|e| e.path());
    list.filter(|p| p.is_dir()).collect()
}

/// The projects in `folder`; in a folder that isn't one, those inside it
/// ("Work/shop").
pub fn list(folder: &Path) -> Vec<Found> {
    let found = |name: String, dir: PathBuf| Found { name, branch: branch(&dir), worked: at(&dir).max(at(&dir.join(".git/index"))).max(at(&dir.join(".git/HEAD"))), dir };
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut v = Vec::new();
    for d in folders(folder) {
        if servers::is_project(&d) {
            v.push(found(name(&d), d));
            continue;
        }
        for s in folders(&d).into_iter().filter(|s| servers::is_project(s)) {
            v.push(found(format!("{}/{}", name(&d), name(&s)), s));
        }
    }
    v.sort_by(|a, b| b.worked.cmp(&a.worked).then_with(|| a.name.cmp(&b.name)));
    v.truncate(MOST);
    v
}

/// The command's words ("a b" and 'a b' are one), with the folder put in.
/// Without a `{dir}` it goes at the end.
pub fn words(command: &str, dir: &str) -> Result<Vec<String>> {
    let (mut out, mut cur, mut quote, mut any) = (Vec::new(), String::new(), None, false);
    for c in command.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => (quote, any) = (Some(c), true),
            (None, c) if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            (_, c) => cur.push(c),
        }
    }
    if quote.is_some() {
        bail!("a quote in the command isn't closed");
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    if out.first().is_none_or(|p| p.is_empty() || p.contains("{dir}")) {
        bail!("the command needs a program, like: code {{dir}}");
    }
    if !out.iter().any(|w| w.contains("{dir}")) {
        out.push("{dir}".into());
    }
    Ok(out.into_iter().map(|w| w.replace("{dir}", dir)).collect())
}

/// Commands for what is installed, for the admin panel.
pub fn ideas() -> Vec<String> {
    let mut v = Vec::new();
    for (prog, args) in [("code", "{dir}"), ("cursor", "{dir}"), ("zed", "{dir}"), ("subl", "{dir}"), ("idea", "{dir}"), ("kitty", "-d {dir}"), ("ghostty", "--working-directory={dir}"), ("alacritty", "--working-directory {dir}"), ("wezterm", "start --cwd {dir}"), ("wt", "-d {dir}"), ("konsole", "--workdir {dir}"), ("gnome-terminal", "--working-directory={dir}")] {
        if mira_platform::desktop::which(prog) {
            v.push(format!("{prog} {args}"));
            if prog == "kitty" && mira_platform::desktop::which("claude") {
                v.push("kitty -d {dir} claude".into());
            }
        }
    }
    v
}

pub fn feed(list: &[Found], running: &[servers::Server], now: u64) -> Feed {
    Feed {
        title: "Projects".into(),
        status: if list.is_empty() { "no projects there".into() } else { String::new() },
        items: list
            .iter()
            .map(|p| {
                let port = running.iter().find(|s| s.dir.starts_with(&p.dir)).and_then(|s| s.ports.first());
                let parts = [(!p.branch.is_empty()).then(|| p.branch.clone()), port.map(|p| format!("running on :{p}"))];
                FeedItem {
                    title: p.name.clone(),
                    sub: parts.into_iter().flatten().collect::<Vec<_>>().join(" · "),
                    trailing: servers::ago(now.saturating_sub(p.worked)),
                    accent: if port.is_some() { "green".into() } else { String::new() },
                    tap: Some(format!("go:{}", p.name)),
                    image: None,
                }
            })
            .collect(),
    }
}

async fn tapped(hub: &Hub, tap: &str) -> Result<()> {
    let cfg = hub.config.borrow().integrations.dev.open.clone().ok_or_else(|| anyhow!("Opening projects is off (admin panel, Dev)"))?;
    let name = tap.strip_prefix("go:").ok_or_else(|| anyhow!("bad tap"))?.to_string();
    let folder = super::admin::expand(&cfg.folder);
    let p = tokio::task::spawn_blocking(move || list(&folder).into_iter().find(|p| p.name == name)).await?.ok_or_else(|| anyhow!("That project isn't there any more"))?;
    let w = words(&cfg.command, &p.dir.to_string_lossy())?;
    mira_platform::launch::launch(&w[0], &w[1..]).map_err(|e| anyhow!("Couldn't start {}: {e}", w[0]))?;
    hub.toast(format!("Opened {}", p.name));
    Ok(())
}

pub fn spawn(hub: Arc<Hub>) {
    let h = hub.clone();
    hub.on_feed_tap(
        FEED,
        Arc::new(move |tap: String| {
            let h = h.clone();
            Box::pin(async move { tapped(&h, &tap).await })
        }),
    );
    tokio::spawn(async move {
        loop {
            super::while_watched(&hub, FEED, |c| c.integrations.dev.open.is_some() && crate::hub::placed(c, FEED), || {}).await;
            let dev = hub.config.borrow().integrations.dev.clone();
            let Some(cfg) = dev.open else { continue };
            let look = move || (list(&super::admin::expand(&cfg.folder)), if dev.servers { servers::look() } else { Vec::new() });
            let (found, running) = tokio::task::spawn_blocking(look).await.unwrap_or_default();
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
            hub.set_feed(FEED, feed(&found, &running, now));
            let mut cfg_rx = hub.config.subscribe();
            let _ = tokio::time::timeout(Duration::from_secs(30), super::until_changed(&mut cfg_rx, |c| c.integrations.dev.open.clone())).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_words_not_a_shell() {
        let w = |c: &str| words(c, "/home/a/my app; rm -rf x").unwrap();
        assert_eq!(w("code {dir}"), ["code", "/home/a/my app; rm -rf x"]);
        assert_eq!(w("code"), ["code", "/home/a/my app; rm -rf x"]);
        assert_eq!(w("kitty --title 'My work' -d {dir} claude"), ["kitty", "--title", "My work", "-d", "/home/a/my app; rm -rf x", "claude"]);
        assert_eq!(w("ghostty --working-directory={dir}")[1], "--working-directory=/home/a/my app; rm -rf x");
        for bad in ["", "  ", "code 'x", "{dir}", "'' x"] {
            assert!(words(bad, "/x").is_err(), "{bad}");
        }
    }

    #[test]
    fn projects_and_groups_of_them() {
        let d = std::env::temp_dir().join(format!("mira-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for p in ["shop/.git", "Work/api/.git", "Work/empty", ".hidden/x/.git", "photos"] {
            std::fs::create_dir_all(d.join(p)).unwrap();
        }
        std::fs::write(d.join("shop/.git/HEAD"), "ref: refs/heads/feat/cart\n").unwrap();
        let l = list(&d);
        let mut names: Vec<&str> = l.iter().map(|p| p.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["Work/api", "shop"]);
        let shop = l.iter().find(|p| p.name == "shop").unwrap().clone();
        assert_eq!(shop.branch, "feat/cart");
        let s = servers::Server { procs: vec![(1, 1)], name: "shop".into(), dir: d.join("shop/web"), tool: "vite".into(), cmd: String::new(), ports: vec![5173], memory: 0, started: 0 };
        let f = feed(&[shop.clone()], &[s], shop.worked + 120);
        assert_eq!((f.items[0].sub.as_str(), f.items[0].trailing.as_str(), f.items[0].tap.as_deref()), ("feat/cart · running on :5173", "2 min", Some("go:shop")));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
