//! Dev tasks: scripts found in project folders (package.json scripts,
//! Cargo, Makefile targets, justfile recipes), run under mirad.
//!
//! Each run gets its own process group, so stopping a task stops the dev
//! server it started too (npm -> node -> …). Groups are killed when mirad
//! exits (SIGINT/SIGTERM); under the systemd user unit the cgroup is
//! cleaned up as well.

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::sync::watch;
use tracing::{info, warn};

/// Lines kept per task.
pub const LOG_LINES: usize = 200;
const LINE_MAX: usize = 400;

/// A project folder from the admin panel.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Project {
    pub path: String,
    /// Short name used in task ids and labels (folder name by default).
    #[serde(default)]
    pub name: String,
    /// Ids of the tasks shown on the phones.
    #[serde(default)]
    pub tasks: Vec<String>,
}

/// A task found in a project.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct TaskDef {
    /// `<project>/<subdir/><runner>:<name>`, e.g. `mira/admin/pnpm:build`.
    pub id: String,
    /// Shown on the phone: `build`, `admin: build`.
    pub label: String,
    pub runner: String,
    pub dir: String,
    /// Shell command (`sh -c`).
    pub cmd: String,
}

/// Folders not worth looking into for tasks.
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "build",
    "dist",
    "vendor",
    "out",
    "coverage",
    "android",
    "ios",
];

/// Every task in a project: its folder and the folders right below it.
pub fn detect(p: &Project) -> Vec<TaskDef> {
    let root = PathBuf::from(&p.path);
    let mut dirs = vec![(root.clone(), String::new())];
    if let Ok(rd) = std::fs::read_dir(&root) {
        let mut subs: Vec<_> = rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                (!n.starts_with('.') && !SKIP_DIRS.contains(&n.as_str())).then_some((e.path(), n))
            })
            .collect();
        subs.sort();
        dirs.extend(subs.into_iter().map(|(p, n)| (p, format!("{n}/"))));
    }
    let mut out = Vec::new();
    for (dir, rel) in dirs {
        for (runner, name, cmd) in tasks_in(&dir, &root) {
            let label = if rel.is_empty() {
                name.clone()
            } else {
                format!("{}: {name}", rel.trim_end_matches('/'))
            };
            out.push(TaskDef {
                id: format!("{}/{rel}{runner}:{name}", p.name),
                label,
                runner,
                dir: dir.display().to_string(),
                cmd,
            });
        }
    }
    out
}

/// (runner, name, command) for one folder.
fn tasks_in(dir: &Path, root: &Path) -> Vec<(String, String, String)> {
    let mut v = Vec::new();
    if let Ok(text) = std::fs::read_to_string(dir.join("package.json"))
        && let Ok(j) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(scripts) = j["scripts"].as_object()
    {
        let pm = package_manager(dir, root);
        for name in scripts.keys().take(40) {
            v.push((
                pm.into(),
                name.clone(),
                format!("{pm} run {}", shell_quote(name)),
            ));
        }
    }
    if let Ok(text) = std::fs::read_to_string(dir.join("Cargo.toml")) {
        let pkg = text.contains("[package]");
        if pkg || text.contains("[workspace]") {
            let mut names = vec!["build", "build --release", "test", "check", "clippy"];
            if pkg {
                names.insert(0, "run");
            }
            for n in names {
                v.push(("cargo".into(), n.into(), format!("cargo {n}")));
            }
        }
    }
    for f in ["Makefile", "makefile", "GNUmakefile"] {
        if let Ok(text) = std::fs::read_to_string(dir.join(f)) {
            for t in make_targets(&text) {
                v.push((
                    "make".into(),
                    t.clone(),
                    format!("make {}", shell_quote(&t)),
                ));
            }
            break;
        }
    }
    for f in ["justfile", "Justfile", ".justfile"] {
        if let Ok(text) = std::fs::read_to_string(dir.join(f)) {
            for r in just_recipes(&text) {
                v.push((
                    "just".into(),
                    r.clone(),
                    format!("just {}", shell_quote(&r)),
                ));
            }
            break;
        }
    }
    if let Ok(text) = std::fs::read_to_string(dir.join(".vscode/tasks.json")) {
        v.extend(vscode_tasks(&text, &dir.display().to_string()).into_iter().map(|(name, cmd)| ("vscode".into(), name, cmd)));
    }
    v
}

/// JSON as editors write it: with comments and a comma after the last item.
fn plain_json(text: &str) -> String {
    let (mut out, mut it, mut quoted) = (String::with_capacity(text.len()), text.chars().peekable(), false);
    while let Some(c) = it.next() {
        match c {
            '\\' if quoted => {
                out.push(c);
                out.extend(it.next());
            }
            '"' => {
                quoted = !quoted;
                out.push(c);
            }
            '/' if !quoted && it.peek() == Some(&'/') => {
                while it.next_if(|c| *c != '\n').is_some() {}
            }
            '/' if !quoted && it.peek() == Some(&'*') => {
                it.next();
                let mut last = ' ';
                for c in it.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            ']' | '}' if !quoted => {
                let end = out.trim_end().len();
                if out[..end].ends_with(',') {
                    out.truncate(end - 1);
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// The tasks of `.vscode/tasks.json` that stand on their own: (label,
/// command). Ones that need the editor (`${file}`, an extension's own
/// type) are left out.
pub fn vscode_tasks(text: &str, dir: &str) -> Vec<(String, String)> {
    let v: serde_json::Value = serde_json::from_str(&plain_json(text)).unwrap_or_default();
    let word = |v: &serde_json::Value| v.as_str().or(v["value"].as_str()).map(|w| w.replace("${workspaceFolder}", dir).replace("${workspaceRoot}", dir));
    let one = |t: &serde_json::Value| {
        let kind = t["type"].as_str().unwrap_or("process");
        if !["shell", "process"].contains(&kind) || t["options"]["cwd"].is_string() {
            return None;
        }
        let mut cmd = word(&t["command"])?;
        if kind == "process" {
            cmd = shell_quote(&cmd);
        }
        for a in t["args"].as_array().into_iter().flatten() {
            cmd = format!("{cmd} {}", shell_quote(&word(a)?));
        }
        let label = t["label"].as_str().or(t["taskName"].as_str())?;
        (!cmd.contains("${") && label.len() <= 80).then(|| (label.to_string(), cmd))
    };
    v["tasks"].as_array().into_iter().flatten().filter_map(one).take(40).collect()
}

fn package_manager(dir: &Path, root: &Path) -> &'static str {
    for d in [dir, root] {
        if d.join("pnpm-lock.yaml").exists() {
            return "pnpm";
        }
        if d.join("yarn.lock").exists() {
            return "yarn";
        }
        if d.join("bun.lockb").exists() || d.join("bun.lock").exists() {
            return "bun";
        }
    }
    "npm"
}

fn shell_quote(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_.:/@+=".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

fn plain_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))
        && !s.starts_with(['.', '-'])
}

/// Explicit targets of a Makefile (no patterns, variables or special targets).
pub fn make_targets(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        if line.starts_with(['\t', ' ', '#']) || line.is_empty() {
            continue;
        }
        let Some(colon) = line.find(':') else {
            continue;
        };
        let (head, rest) = line.split_at(colon);
        // `x := y`, `x ::= y` are assignments; `a=b:c` too.
        if rest.starts_with(":=") || rest.starts_with("::=") || head.contains('=') {
            continue;
        }
        for t in head.split_whitespace() {
            if plain_name(t) && !out.iter().any(|o| o == t) {
                out.push(t.to_string());
            }
        }
        if out.len() >= 40 {
            break;
        }
    }
    out
}

/// Public recipes of a justfile.
pub fn just_recipes(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        if line.starts_with([' ', '\t', '#', '[']) || line.trim().is_empty() {
            continue;
        }
        let first = line.split_whitespace().next().unwrap_or("");
        if ["set", "alias", "import", "mod", "export"].contains(&first) {
            continue;
        }
        let Some(colon) = line.find(':') else {
            continue;
        };
        if line[colon..].starts_with(":=") {
            continue;
        }
        let head = line[..colon].trim_start_matches('@');
        let name = head.split_whitespace().next().unwrap_or("");
        if name.starts_with('_') || !plain_name(name) || name.contains(['.', '/']) {
            continue;
        }
        if !out.iter().any(|o| o == name) {
            out.push(name.to_string());
        }
    }
    out
}

// ---- running -------------------------------------------------------------------

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RunState {
    Idle,
    Running,
    Done,
    Failed,
    Stopped,
}

impl RunState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }
}

#[derive(Default)]
struct Run {
    state: Option<RunState>,
    pgid: Option<i32>,
    exit: Option<i32>,
    stopping: bool,
    started: u64,
    log: VecDeque<String>,
}

/// Snapshot of one task's run.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Status {
    pub state: RunState,
    pub exit: Option<i32>,
    pub started: u64,
    pub last_line: String,
}

/// Running and finished tasks (by id). Bumps `changed` on any state change
/// or new output.
pub struct Runner {
    runs: Mutex<HashMap<String, Run>>,
    pub changed: watch::Sender<u64>,
    /// (id, label, state) on every state change, for rules.
    pub transitions: tokio::sync::broadcast::Sender<(String, String, RunState)>,
}

impl Default for Runner {
    fn default() -> Self {
        Self {
            runs: Mutex::default(),
            changed: watch::Sender::new(0),
            transitions: tokio::sync::broadcast::channel(32).0,
        }
    }
}

impl Runner {
    fn bump(&self) {
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
    }

    pub fn status(&self, id: &str) -> Status {
        let runs = self.runs.lock().unwrap();
        match runs.get(id) {
            Some(r) => Status {
                state: r.state.unwrap_or(RunState::Idle),
                exit: r.exit,
                started: r.started,
                last_line: r
                    .log
                    .iter()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .cloned()
                    .unwrap_or_default(),
            },
            None => Status {
                state: RunState::Idle,
                exit: None,
                started: 0,
                last_line: String::new(),
            },
        }
    }

    pub fn running(&self, id: &str) -> bool {
        self.runs
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|r| r.state == Some(RunState::Running))
    }

    pub fn any_running(&self) -> bool {
        self.runs.lock().unwrap().values().any(|r| r.state == Some(RunState::Running))
    }

    pub fn log(&self, id: &str) -> Vec<String> {
        self.runs
            .lock()
            .unwrap()
            .get(id)
            .map(|r| r.log.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn push(&self, id: &str, line: String) {
        let mut runs = self.runs.lock().unwrap();
        if let Some(r) = runs.get_mut(id) {
            r.log.push_back(line);
            while r.log.len() > LOG_LINES {
                r.log.pop_front();
            }
        }
        drop(runs);
        self.bump();
    }

    fn set_state(&self, def: &TaskDef, state: RunState) {
        let _ = self
            .transitions
            .send((def.id.clone(), def.label.clone(), state));
        self.bump();
    }

    /// Starts a task (no-op if it's already running).
    pub fn start(&'static self, def: &TaskDef) -> Result<()> {
        if self.running(&def.id) {
            return Ok(());
        }
        if !Path::new(&def.dir).is_dir() {
            bail!("{} doesn't exist any more", def.dir);
        }
        // Windows: cmd.exe (npm, cargo, make… are .cmd/.exe there); stop
        // is `taskkill /T` on the tree.
        #[cfg(windows)]
        let mut cmd = {
            let mut c = tokio::process::Command::new("cmd");
            c.arg("/d").arg("/s").arg("/c").raw_arg(format!("\"{}\"", def.cmd));
            c
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = tokio::process::Command::new("sh");
            c.arg("-c").arg(&def.cmd);
            c
        };
        cmd.current_dir(&def.dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .env("NO_COLOR", "1")
            .env("FORCE_COLOR", "0")
            .env("CARGO_TERM_COLOR", "never");
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd
            .spawn()
            .map_err(|e| anyhow!("can't start `{}`: {e}", def.cmd))?;
        let pid = child.id().map(|p| p as i32);
        info!(task = %def.id, pid, "task started");
        {
            let mut runs = self.runs.lock().unwrap();
            let r = runs.entry(def.id.clone()).or_default();
            r.state = Some(RunState::Running);
            r.pgid = pid;
            r.exit = None;
            r.stopping = false;
            r.started = crate::unix_now();
            r.log.clear();
            r.log.push_back(format!("$ {}  ({})", def.cmd, def.dir));
        }
        self.set_state(def, RunState::Running);
        let out = child.stdout.take();
        let err = child.stderr.take();
        let id = def.id.clone();
        let def = def.clone();
        tokio::spawn(async move {
            let a = out.map(|o| tokio::spawn(pump(self, id.clone(), o)));
            let b = err.map(|e| tokio::spawn(pump(self, id.clone(), e)));
            let status = child.wait().await;
            // Output still in flight lands before the exit line.
            for h in [a, b].into_iter().flatten() {
                let _ = tokio::time::timeout(Duration::from_millis(500), h).await;
            }
            let code = status.ok().and_then(|s| s.code());
            let state = {
                let mut runs = self.runs.lock().unwrap();
                let r = runs.entry(id.clone()).or_default();
                let state = if r.stopping {
                    RunState::Stopped
                } else if code == Some(0) {
                    RunState::Done
                } else {
                    RunState::Failed
                };
                r.state = Some(state);
                r.exit = code;
                r.pgid = None;
                r.log.push_back(match (state, code) {
                    (RunState::Stopped, _) => "[stopped]".to_string(),
                    (_, Some(c)) => format!("[exited with code {c}]"),
                    (_, None) => "[killed by a signal]".to_string(),
                });
                while r.log.len() > LOG_LINES {
                    r.log.pop_front();
                }
                state
            };
            info!(task = %id, ?code, state = state.name(), "task ended");
            self.set_state(&def, state);
        });
        Ok(())
    }

    /// Stops a task's whole process group (TERM, then KILL after 5 s).
    pub fn stop(&'static self, id: &str) -> Result<()> {
        let pgid = {
            let mut runs = self.runs.lock().unwrap();
            let Some(r) = runs
                .get_mut(id)
                .filter(|r| r.state == Some(RunState::Running))
            else {
                return Ok(());
            };
            r.stopping = true;
            r.pgid
        };
        let Some(pgid) = pgid else { return Ok(()) };
        signal_group(pgid, false);
        let id = id.to_string();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let still = self.runs.lock().unwrap().get(&id).and_then(|r| r.pgid) == Some(pgid);
            if still {
                warn!(task = %id, "task ignored SIGTERM; killing it");
                signal_group(pgid, true);
            }
        });
        Ok(())
    }

    /// Kills every running task's process group (mirad is exiting).
    pub fn kill_all(&self) {
        let groups: Vec<i32> = self
            .runs
            .lock()
            .unwrap()
            .values()
            .filter_map(|r| r.pgid)
            .collect();
        for g in &groups {
            signal_group(*g, false);
        }
        if !groups.is_empty() {
            std::thread::sleep(Duration::from_millis(800));
            for g in groups {
                signal_group(g, true);
            }
        }
    }
}

#[cfg(unix)]
fn signal_group(pgid: i32, kill: bool) {
    if pgid <= 1 {
        return;
    }
    let sig = if kill { libc::SIGKILL } else { libc::SIGTERM };
    // SAFETY: plain syscall; a negative pid addresses the process group.
    unsafe {
        libc::kill(-pgid, sig);
    }
}

#[cfg(not(unix))]
fn signal_group(pid: i32, _kill: bool) {
    let _ = std::process::Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .status();
}

async fn pump(runner: &'static Runner, id: String, r: impl AsyncRead + Unpin) {
    let mut lines = BufReader::new(r).split(b'\n');
    while let Ok(Some(raw)) = lines.next_segment().await {
        runner.push(&id, clean_line(&raw));
    }
}

/// Printable text of one output line: no ANSI escapes, only what a
/// terminal would show after carriage returns, capped in length.
pub fn clean_line(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    let s = s.trim_end_matches(['\r', '\n']);
    let s = s.rsplit('\r').next().unwrap_or("");
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    // CSI: parameters until a final byte in @..~
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    // OSC: until BEL or ESC \
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {
                    chars.next();
                }
            }
        } else if c == '\t' {
            out.push_str("    ");
        } else if !c.is_control() {
            out.push(c);
        }
    }
    if out.chars().count() > LINE_MAX {
        out = out.chars().take(LINE_MAX).collect::<String>() + "…";
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_of_vscode() {
        let text = r#"{ // mine
          "version": "2.0.0", /* two */
          "tasks": [
            {"label": "Build", "type": "shell", "command": "make", "args": ["all", {"value": "a b", "quoting": "escape"}], },
            {"label": "Serve", "type": "process", "command": "${workspaceFolder}/run.sh", "x": "http://a//b, ]"},
            {"label": "This file", "type": "shell", "command": "cc ${file}"},
            {"label": "npm", "type": "npm", "script": "x"},
          ]}"#;
        assert_eq!(vscode_tasks(text, "/p"), [("Build".into(), "make all 'a b'".into()), ("Serve".into(), "/p/run.sh".into())]);
        assert_eq!(vscode_tasks(text, "/my p")[1].1, "'/my p/run.sh'");
        assert!(vscode_tasks("nonsense", "/p").is_empty());
    }

    #[test]
    fn parses_makefile_and_justfile() {
        let mk = "CC := gcc\n.PHONY: all test\nall: build\n\techo hi\nbuild test: dep\n%.o: %.c\nx=y: z\ninstall:\n";
        assert_eq!(make_targets(mk), ["all", "build", "test", "install"]);
        let j = "set shell := [\"bash\"]\nalias b := build\n# comment\ndefault:\n  just --list\nbuild target='x': lint\n    cargo build\n_hidden:\n@serve port=\"8080\":\n[private]\nsecret:\nversion := \"1\"\n";
        assert_eq!(just_recipes(j), ["default", "build", "serve", "secret"]);
    }

    #[test]
    fn cleans_terminal_output() {
        assert_eq!(clean_line(b"\x1b[32mok\x1b[0m done\r\n"), "ok done");
        assert_eq!(clean_line(b"10%\r50%\r100%"), "100%");
        assert_eq!(clean_line(b"\x1b]0;title\x07hi\tthere"), "hi    there");
        assert_eq!(clean_line(&[0xff, b'a']), "\u{fffd}a");
    }

    #[test]
    fn detects_tasks() {
        let dir = std::env::temp_dir().join(format!("mira-tasks-{}", std::process::id()));
        let web = dir.join("web");
        std::fs::create_dir_all(&web).unwrap();
        std::fs::create_dir_all(dir.join("node_modules/x")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname='x'\n").unwrap();
        std::fs::write(dir.join("justfile"), "dev:\n  echo\n").unwrap();
        std::fs::write(
            web.join("package.json"),
            r#"{"scripts":{"dev":"vite","build":"vite build"}}"#,
        )
        .unwrap();
        std::fs::write(web.join("pnpm-lock.yaml"), "").unwrap();
        std::fs::write(
            dir.join("node_modules/x/package.json"),
            r#"{"scripts":{"no":"x"}}"#,
        )
        .unwrap();
        let p = Project {
            path: dir.display().to_string(),
            name: "proj".into(),
            tasks: vec![],
        };
        let t = detect(&p);
        let ids: Vec<_> = t.iter().map(|t| t.id.as_str()).collect();
        assert!(ids.contains(&"proj/cargo:run"));
        assert!(ids.contains(&"proj/just:dev"));
        assert!(ids.contains(&"proj/web/pnpm:dev"));
        assert!(
            !ids.iter()
                .any(|i| i.contains("node_modules") || i.ends_with(":no"))
        );
        let dev = t.iter().find(|t| t.id == "proj/web/pnpm:dev").unwrap();
        assert_eq!(dev.cmd, "pnpm run dev");
        assert_eq!(dev.label, "web: dev");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn runs_and_stops_a_process_group() {
        let runner: &'static Runner = Box::leak(Box::default());
        let dir = std::env::temp_dir().display().to_string();
        let def = |id: &str, cmd: &str| TaskDef {
            id: id.into(),
            label: id.into(),
            runner: "sh".into(),
            dir: dir.clone(),
            cmd: cmd.into(),
        };
        let mut tr = runner.transitions.subscribe();
        // A finished task keeps its output and exit code.
        runner
            .start(&def("ok", "echo one; printf 'two\\n' >&2; exit 3"))
            .unwrap();
        loop {
            let (_, _, s) = tr.recv().await.unwrap();
            if s != RunState::Running {
                assert_eq!(s, RunState::Failed);
                break;
            }
        }
        let log = runner.log("ok");
        assert!(
            log.contains(&"one".to_string()) && log.contains(&"two".to_string()),
            "{log:?}"
        );
        assert_eq!(runner.status("ok").exit, Some(3));
        // A long-running one (with a grandchild) stops as a group.
        let pidfile = std::env::temp_dir().join(format!("mira-task-{}.pid", std::process::id()));
        let cmd = format!("sleep 60 & echo $! > {}; wait", pidfile.display());
        runner.start(&def("server", &cmd)).unwrap();
        assert!(runner.running("server"));
        let mut grandchild = 0;
        for _ in 0..50 {
            if let Some(p) = std::fs::read_to_string(&pidfile)
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
            {
                grandchild = p;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(grandchild > 0);
        runner.stop("server").unwrap();
        loop {
            let (id, _, s) = tr.recv().await.unwrap();
            if id == "server" && s != RunState::Running {
                assert_eq!(s, RunState::Stopped);
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        // SAFETY: probing with signal 0.
        let alive = unsafe { libc::kill(grandchild, 0) } == 0;
        assert!(!alive, "the dev server's child survived stop");
        let _ = std::fs::remove_file(pidfile);
    }
}
