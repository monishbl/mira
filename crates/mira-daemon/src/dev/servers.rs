//! Dev servers that run on this PC, whoever started them: a program of
//! this user that listens on a port from inside a project folder (Vite,
//! Next, uvicorn, `cargo run`…). A phone can stop one: it and what it
//! started, never the shell, editor or AI agent it was started from.

use crate::hub::Hub;
use anyhow::{Result, bail};
use mira_platform::procs::{self, Proc};
use mira_proto::{Feed, FeedItem};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const FEED: &str = "dev:servers";
const EVERY: Duration = Duration::from_secs(4);

#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    /// (pid, started) of the topmost process that belongs to it, first,
    /// then everything under it.
    pub procs: Vec<(u32, u64)>,
    /// "shop" or "shop/web".
    pub name: String,
    pub dir: PathBuf,
    /// "vite", "next", "python"…
    pub tool: String,
    pub cmd: String,
    /// The one to open first.
    pub ports: Vec<u16>,
    pub memory: u64,
    pub started: u64,
}

impl Server {
    pub fn target(&self) -> String {
        let (p, s) = self.procs[0];
        format!("server:{p}.{s}")
    }

    pub fn about(&self) -> Vec<String> {
        let mut v: Vec<String> = self.ports.iter().map(|p| format!("http://localhost:{p}")).collect();
        v.push(format!("Folder   {}", self.dir.display()));
        v.push(format!("Command  {}", self.cmd));
        v.push(format!("Memory   {} MB{}", self.memory >> 20, if self.procs.len() > 1 { format!(", {} processes", self.procs.len()) } else { String::new() }));
        v.push(String::new());
        v.push("Mira didn't start this one, so it has no log here.".into());
        v
    }
}

/// Files that make a folder a project.
const MARKS: &[&str] = &[".git", "package.json", "Cargo.toml", "pyproject.toml", "requirements.txt", "manage.py", "go.mod", "deno.json", "composer.json", "Gemfile", "pom.xml", "build.gradle", "pubspec.yaml", "mix.exs", "Makefile", "justfile"];

/// The outermost project folder around `dir`, below the home folder.
/// (Hidden folders hold programs' own things, not projects.)
pub fn project_of(dir: &Path, home: &Path) -> Option<PathBuf> {
    let rest = dir.strip_prefix(home).ok()?;
    let mut at = home.to_path_buf();
    let mut found = None;
    for part in rest.components() {
        let part = part.as_os_str();
        if part.to_string_lossy().starts_with('.') {
            return None;
        }
        at.push(part);
        if found.is_none() && is_project(&at) {
            found = Some(at.clone());
        }
    }
    found
}

pub fn is_project(dir: &Path) -> bool {
    MARKS.iter().any(|m| dir.join(m).exists())
}

/// Programs that run other people's code.
const RUNTIMES: &[&str] = &["node", "bun", "deno", "workerd", "python", "uvicorn", "gunicorn", "ruby", "puma", "php", "java", "dotnet", "hugo", "jekyll", "air", "beam.smp", "esbuild", "caddy", "dart", "trunk"];

/// AI agents and editors run on those too; they aren't servers.
const NOT: &[&str] = &["claude", "codex", "opencode", "gemini", "copilot", "aider", "mcp", "language-server", "languageserver", "tsserver", "vscode", ".cursor", "jetbrains"];

fn agentish(p: &Proc) -> bool {
    NOT.iter().any(|n| p.name.to_lowercase().contains(n) || p.cmd.iter().take(3).any(|a| a.to_lowercase().contains(n)))
}

fn runtime(p: &Proc) -> bool {
    let n = p.name.to_lowercase();
    RUNTIMES.iter().any(|r| n == *r || n.strip_prefix(r).is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.')))
}

/// Starts servers and waits for them ("pnpm dev" is node with pnpm's file).
const RUNNERS: &[&str] = &["npm", "pnpm", "yarn", "npx", "bunx", "turbo", "nx", "concurrently", "nodemon", "cargo", "cargo-watch", "watchexec", "make", "just", "uv", "poetry", "pipenv", "foreman", "overmind", "flask", "rails", "manage.py", "vite", "next", "nuxt", "wrangler", "astro", "webpack", "tsx"];

fn base(arg: &str) -> &str {
    let b = arg.rsplit(['/', '\\']).next().unwrap_or(arg);
    let b = [".js", ".cjs", ".mjs", ".exe", ".cmd"].iter().find_map(|e| b.strip_suffix(e)).unwrap_or(b);
    // ("pnpm-native": what newer pnpm versions run as)
    b.strip_suffix("-cli").or_else(|| b.strip_suffix("-native")).unwrap_or(b)
}

fn runner(p: &Proc) -> bool {
    // ("…/node_modules/wrangler/wrangler-dist/cli.js" is wrangler)
    let package = |a: &str| a.rsplit_once("/node_modules/").and_then(|(_, r)| r.split('/').next()).is_some_and(|n| RUNNERS.contains(&n));
    p.cmd.iter().take(4).any(|a| RUNNERS.contains(&base(a)) || package(a))
}

/// `sh -c "vite"`: what npm scripts run in. Never an open terminal's shell.
fn script_shell(p: &Proc) -> bool {
    ["sh", "bash", "dash", "zsh", "cmd"].contains(&p.name.as_str()) && p.cmd.get(1).is_some_and(|a| a == "-c" || a.eq_ignore_ascii_case("/c") || a == "/d")
}

const TOOLS: &[&str] = &["vite", "next", "nuxt", "astro", "remix", "wrangler", "webpack", "parcel", "storybook", "expo", "gatsby", "svelte-kit", "uvicorn", "gunicorn", "flask", "manage.py", "rails", "hugo", "jekyll", "nodemon", "artisan"];

fn tool(list: &[&Proc]) -> String {
    let found = list.iter().flat_map(|p| p.cmd.iter().take(6)).map(|a| base(a)).find(|a| TOOLS.contains(a));
    match found {
        Some("manage.py") => "django".into(),
        Some("artisan") => "laravel".into(),
        Some(t) => t.into(),
        None => list.first().map(|p| p.name.clone()).unwrap_or_default(),
    }
}

/// The port to show: one named in a command line, else the lowest that
/// isn't one the system handed out.
fn order(ports: &mut Vec<u16>, list: &[&Proc]) {
    ports.sort_unstable();
    ports.dedup();
    let named = |p: u16| {
        let s = p.to_string();
        list.iter().flat_map(|q| &q.cmd).any(|a| a.split(|c: char| !c.is_ascii_digit()).any(|d| d == s))
    };
    ports.sort_by_key(|p| (!named(*p), *p >= 32768, *p));
}

/// `me`: mirad itself, never listed.
pub fn detect(all: &HashMap<u32, Proc>, listening: &[(u32, u16)], home: &Path, me: u32) -> Vec<Server> {
    let mut kids: HashMap<u32, Vec<u32>> = HashMap::new();
    for p in all.values() {
        if let Some(q) = p.parent {
            kids.entry(q).or_default().push(p.pid);
        }
    }
    let mut out: BTreeMap<u32, Server> = BTreeMap::new();
    for (pid, _) in listening {
        let Some(p) = all.get(pid).filter(|p| p.pid != me && !agentish(p)) else { continue };
        let Some(root) = p.cwd.as_deref().and_then(|c| project_of(c, home)) else { continue };
        // Its own build ("target/debug/api") or a runtime with its code.
        if !runtime(p) && !p.exe.as_ref().is_some_and(|e| e.starts_with(&root)) {
            continue;
        }
        // Up to what started it: runners, and the `sh -c` between them.
        let (mut top, mut at) = (p, p);
        let mut seen = HashSet::from([p.pid]);
        while let Some(q) = at.parent.and_then(|q| all.get(&q)) {
            let inside = q.cwd.as_deref().is_some_and(|c| c.starts_with(&root));
            if q.pid == me || agentish(q) || !inside || !seen.insert(q.pid) {
                break;
            }
            if runner(q) && !script_shell(q) {
                top = q;
            } else if !script_shell(q) {
                break;
            }
            at = q;
        }
        if out.contains_key(&top.pid) {
            continue;
        }
        let (mut list, mut i) = (vec![top], 0);
        while i < list.len() {
            for k in kids.get(&list[i].pid).into_iter().flatten().filter_map(|k| all.get(k)) {
                if !list.iter().any(|l| l.pid == k.pid) {
                    list.push(k);
                }
            }
            i += 1;
        }
        let mut ports: Vec<u16> = listening.iter().filter(|(p, _)| list.iter().any(|l| l.pid == *p)).map(|(_, p)| *p).collect();
        order(&mut ports, &list);
        let dir = p.cwd.clone().unwrap_or_default();
        let name = |d: &Path| d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        out.insert(
            top.pid,
            Server {
                procs: list.iter().map(|p| (p.pid, p.started)).collect(),
                name: if dir == root { name(&root) } else { format!("{}/{}", name(&root), name(&dir)) },
                tool: tool(&list),
                cmd: top.cmd.join(" ").chars().take(300).collect(),
                dir,
                ports,
                memory: list.iter().map(|p| p.memory).sum(),
                started: top.started,
            },
        );
    }
    // A server's own helpers aren't servers beside it.
    let under: HashSet<(u32, u64)> = out.values().flat_map(|s| &s.procs[1..]).copied().collect();
    let mut v: Vec<Server> = out.into_values().filter(|s| !under.contains(&s.procs[0])).collect();
    v.sort_by(|a, b| b.started.cmp(&a.started).then_with(|| a.name.cmp(&b.name)));
    v
}

pub fn ago(secs: u64) -> String {
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min", secs / 60),
        3600..86400 => format!("{} h", secs / 3600),
        _ => format!("{} d", secs / 86400),
    }
}

pub fn feed(list: &[Server], now: u64) -> Feed {
    Feed {
        title: "Dev servers".into(),
        status: if list.is_empty() { "none running".into() } else { format!("{} running", list.len()) },
        items: list
            .iter()
            .map(|s| FeedItem {
                title: s.name.clone(),
                sub: format!("{} · {} MB · {}", s.tool, s.memory >> 20, ago(now.saturating_sub(s.started))),
                trailing: s.ports.first().map(|p| format!(":{p}")).unwrap_or_default(),
                accent: "green".into(),
                tap: Some(format!("toggle:{}", s.target())),
                image: None,
            })
            .collect(),
    }
}

static NOW: Mutex<Vec<Server>> = Mutex::new(Vec::new());

pub fn find(target: &str) -> Option<Server> {
    NOW.lock().unwrap().iter().find(|s| s.target() == target).cloned()
}

pub fn look() -> Vec<Server> {
    let Some(home) = super::home() else { return Vec::new() };
    let ports = procs::listening();
    let list = if ports.is_empty() { Vec::new() } else { detect(&procs::all(), &ports, &home, std::process::id()) };
    *NOW.lock().unwrap() = list.clone();
    list
}

/// It and everything under it: asked first, made to after four seconds.
pub async fn stop(s: &Server) -> Result<()> {
    let procs = s.procs.clone();
    let there = tokio::task::spawn_blocking(move || {
        let there = procs::end(&procs, false);
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(200));
            let all = procs::all();
            if !procs.iter().any(|(p, st)| all.get(p).is_some_and(|q| q.started == *st)) {
                return there;
            }
        }
        procs::end(&procs, true);
        there
    })
    .await?;
    if there == 0 {
        bail!("{} has stopped already", s.name);
    }
    Ok(())
}

pub fn spawn(hub: Arc<Hub>) {
    tokio::spawn(async move {
        loop {
            let wanted = |c: &crate::config::Config| c.integrations.dev.servers && crate::hub::placed(c, FEED);
            super::while_watched(&hub, FEED, wanted, || NOW.lock().unwrap().clear()).await;
            let list = tokio::task::spawn_blocking(look).await.unwrap_or_default();
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
            hub.set_feed(FEED, feed(&list, now));
            tokio::time::sleep(EVERY).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Home(PathBuf);
    impl Home {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("mira-servers-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            for p in ["shop/web", "shop/.cache/x", "notes", ".tool/app"] {
                std::fs::create_dir_all(d.join(p)).unwrap();
            }
            std::fs::write(d.join("shop/package.json"), "{}").unwrap();
            std::fs::write(d.join("shop/web/package.json"), "{}").unwrap();
            std::fs::write(d.join(".tool/app/package.json"), "{}").unwrap();
            Self(d)
        }
    }
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn proc(h: &Home, pid: u32, parent: u32, name: &str, cmd: &[&str], cwd: &str) -> (u32, Proc) {
        let p = Proc { pid, parent: Some(parent), started: 1000 + pid as u64, name: name.into(), exe: Some(format!("/usr/bin/{name}").into()), cmd: cmd.iter().map(|s| s.to_string()).collect(), cwd: Some(h.0.join(cwd)), memory: 10 << 20 };
        (pid, p)
    }

    #[test]
    fn finds_the_whole_server_and_nothing_above_it() {
        let h = Home::new("tree");
        let all = HashMap::from([
            proc(&h, 10, 1, "zsh", &["-zsh"], "shop"),
            // An AI agent on node started it.
            proc(&h, 20, 10, "node", &["node", "/usr/bin/claude"], "shop"),
            proc(&h, 25, 20, "bash", &["bash", "-c", "pnpm dev"], "shop"),
            proc(&h, 30, 25, "node", &["node", "/usr/bin/pnpm", "dev"], "shop"),
            proc(&h, 34, 30, "pnpm-native", &["/home/a/.cache/pnpm/12/pnpm-native", "dev"], "shop"),
            proc(&h, 31, 34, "sh", &["sh", "-c", "vite --port 5173"], "shop/web"),
            proc(&h, 32, 31, "node", &["node", "/x/node_modules/.bin/vite", "--port", "5173"], "shop/web"),
            proc(&h, 33, 32, "esbuild", &["esbuild", "--service"], "shop/web"),
        ]);
        let l = detect(&all, &[(32, 24678), (32, 5173), (33, 40001), (20, 9000)], &h.0, 1);
        assert_eq!(l.len(), 1, "{l:?}");
        assert_eq!(l[0].procs.iter().map(|p| p.0).collect::<Vec<_>>(), [30, 34, 31, 32, 33], "not the agent, its shell or the terminal");
        assert_eq!((l[0].name.as_str(), l[0].tool.as_str(), l[0].ports[0], l[0].target().as_str()), ("shop/web", "vite", 5173, "server:30.1030"));
        let f = feed(&l, 1030 + 7200);
        assert_eq!((f.items[0].sub.as_str(), f.items[0].trailing.as_str()), ("vite · 50 MB · 2 h", ":5173"));
    }

    #[test]
    fn a_servers_helpers_are_part_of_it() {
        let h = Home::new("helpers");
        let all = HashMap::from([
            proc(&h, 10, 1, "node", &["node", "/x/shop/node_modules/.bin/wrangler", "dev"], "shop"),
            proc(&h, 11, 10, "node", &["node", "--no-warnings", "/x/shop/node_modules/wrangler/wrangler-dist/cli.js", "dev"], "shop"),
            proc(&h, 12, 11, "workerd", &["workerd", "serve"], "shop"),
            proc(&h, 20, 1, "node", &["node", "server.js"], "shop"),
            proc(&h, 21, 20, "python3", &["python3", "worker.py"], "shop"),
        ]);
        let l = detect(&all, &[(12, 8787), (20, 3000), (21, 3001)], &h.0, 1);
        let mut v: Vec<_> = l.iter().map(|s| (s.procs.len(), s.tool.as_str(), s.ports.clone())).collect();
        v.sort();
        assert_eq!(v, [(2, "node", vec![3000, 3001]), (3, "wrangler", vec![8787])]);
    }

    #[test]
    fn only_servers_of_projects() {
        let h = Home::new("only");
        let mut own = proc(&h, 5, 1, "api", &["target/debug/api"], "shop");
        own.1.exe = Some(h.0.join("shop/target/debug/api"));
        let all = HashMap::from([
            own,
            proc(&h, 6, 1, "node", &["node", "app.js"], "notes"),
            proc(&h, 7, 1, "node", &["node", "app.js"], ".tool/app"),
            proc(&h, 8, 1, "spotify", &["spotify"], "shop"),
            proc(&h, 9, 1, "node", &["node", "server.js"], "."),
            proc(&h, 11, 1, "python3.13", &["python3", "-m", "http.server"], "shop"),
            proc(&h, 12, 1, "node", &["node", "some-mcp-server.js"], "shop"),
        ]);
        let l = detect(&all, &[(5, 80), (6, 81), (7, 82), (8, 83), (9, 84), (11, 8000), (12, 86)], &h.0, 1);
        let mut pids: Vec<u32> = l.iter().map(|s| s.procs[0].0).collect();
        pids.sort();
        assert_eq!(pids, [5, 11]);
        assert!(detect(&all, &[(5, 80)], &h.0, 5).is_empty(), "never mirad itself");
    }

    /// Prints what is found on this PC; stops nothing.
    #[test]
    #[ignore = "looks at this PC"]
    fn on_this_pc() {
        for s in look() {
            println!("{} · {} · {:?} · {} processes · {}", s.name, s.tool, s.ports, s.procs.len(), s.cmd);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stops_a_real_one() {
        let mut c = std::process::Command::new("sh").args(["-c", "sleep 60 & wait"]).spawn().unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let all = procs::all();
        let mut procs = vec![(c.id(), all[&c.id()].started)];
        procs.extend(all.values().filter(|p| p.parent == Some(c.id())).map(|p| (p.pid, p.started)));
        assert_eq!(procs.len(), 2);
        let s = Server { procs: procs.clone(), name: "x".into(), dir: "/".into(), tool: String::new(), cmd: String::new(), ports: vec![], memory: 0, started: 0 };
        let reap = std::thread::spawn(move || c.wait());
        stop(&s).await.unwrap();
        reap.join().unwrap().unwrap();
        let all = procs::all();
        assert!(!procs.iter().any(|(p, st)| all.get(p).is_some_and(|q| q.started == *st)));
        assert!(stop(&s).await.is_err(), "gone");
    }
}
