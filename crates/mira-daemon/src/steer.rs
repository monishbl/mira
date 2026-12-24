//! Working with AI sessions from the phone: send the next message, stop,
//! start a task. Off until it's switched on in the panel
//! (`integrations.ai_steer`): it lets a paired phone give an AI work on
//! this PC.
//!
//! - The phone names a session or one of the panel's projects by id, never
//!   a folder, a flag or a program.
//! - A task starts in Claude Code's "manual" mode: it asks before it acts.
//! - Text is one argument after `--`, or typed as is; it never meets a
//!   shell. A leading `/` or `!` is refused: those are commands.
//! - Each request has an id and counts once.
//! - Nothing here is logged with its text.
//!
//! Claude Code (checked on 2.1.358): `claude --bg` runs a session without a
//! terminal. `claude --resume <id> --bg` continues a closed one under its
//! own id, but makes a copy of one that still runs, so a background session
//! is stopped first, and one open in a terminal gets the text typed there
//! (kitty, tmux, WezTerm) or nothing. OpenCode: Mira's plugin holds
//! `mirad agent opencode --listen` open and passes commands to OpenCode's
//! own API; `opencode run` isn't used because it refuses every permission
//! by itself.

use crate::config::SteerCfg;
use crate::hub::Hub;
use crate::termdrive::{Act, Driver, Key, Term};
use anyhow::{Context, Result, anyhow, bail};
use mira_proto::{AiProject, AiSteer, AiSteering, AiTarget};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, oneshot, watch};

const MAX_TEXT: usize = 8000;
/// A listener asks again at least this often.
pub const POLL: Duration = Duration::from_secs(25);
/// Turns shorter than this end without a notice (unless a phone gave them).
const LONG_TURN: u64 = 120;
const FINISHED_FOR: u64 = 2 * 3600;

/// A long turn (or one a phone started) that ended.
#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    pub session: String,
    pub title: String,
    pub summary: String,
    pub at: u64,
}

/// One of `claude agents --json`'s sessions.
#[derive(Clone, Debug, PartialEq, Default)]
struct Running {
    pid: Option<u32>,
    /// Short id (background sessions).
    id: String,
    background: bool,
    busy: bool,
    /// Its own screen asks something.
    waiting: bool,
    /// It has a process (a stopped background session is listed too).
    alive: bool,
}

/// An OpenCode process and the folder it has open.
type Window = (u32, String);

/// An OpenCode window's line to Mira.
struct Listener {
    seen: Instant,
    queue: VecDeque<(Value, Instant)>,
    wake: Arc<Notify>,
}

/// Claude's last session list for one config folder.
type Listed = (Instant, HashMap<String, Running>);

pub struct Steer {
    pub info: watch::Sender<AiSteering>,
    pub finished: watch::Sender<Vec<Finished>>,
    /// When each session's turn began, and whether a phone gave it.
    turns: Mutex<HashMap<String, (u64, bool)>>,
    done_ids: Mutex<VecDeque<String>>,
    lists: Mutex<HashMap<PathBuf, Listed>>,
    /// Claude sessions a phone looked at lately.
    looked: Mutex<HashMap<String, (Instant, AiTarget)>>,
    listeners: Mutex<HashMap<Window, Listener>>,
    /// OpenCode sessions: id -> (its window, folder name, working).
    oc: Mutex<HashMap<String, (Window, String, bool)>>,
    replies: Mutex<HashMap<String, oneshot::Sender<Result<String, String>>>>,
    /// Prompts a stop put back into a terminal's input line, by session.
    back: Mutex<HashMap<String, String>>,
}

impl Default for Steer {
    fn default() -> Self {
        Self {
            info: watch::Sender::new(AiSteering::default()),
            finished: watch::Sender::new(Vec::new()),
            turns: Default::default(),
            done_ids: Default::default(),
            lists: Default::default(),
            looked: Default::default(),
            listeners: Default::default(),
            oc: Default::default(),
            replies: Default::default(),
            back: Default::default(),
        }
    }
}

/// The text to pass on, or why not.
fn checked(text: &str) -> Result<String> {
    let t: String = text.trim().chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect();
    if t.is_empty() {
        bail!("Write a message first.");
    }
    if t.len() > MAX_TEXT {
        bail!("That message is too long.");
    }
    if t.starts_with(['/', '!']) {
        bail!("Messages starting with / or ! are commands. Run those on the PC.");
    }
    Ok(t)
}

/// The first line worth showing, without Markdown marks.
fn summary(text: &str) -> String {
    let line = text.lines().map(|l| l.trim().trim_start_matches(['#', '-', '*', '>', ' ']).trim()).find(|l| l.chars().any(char::is_alphanumeric)).unwrap_or_default();
    let plain = line.replace("**", "").replace('`', "");
    let mut s: String = plain.chars().take(160).collect();
    if plain.chars().count() > 160 {
        s.push('…');
    }
    s
}

// ---- Claude Code -----------------------------------------------------------

fn claude_bin() -> Option<PathBuf> {
    crate::termdrive::which("claude").or_else(|| {
        let home = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf())?;
        let exe = if cfg!(windows) { "claude.exe" } else { "claude" };
        [".local/bin", ".claude/local"].iter().map(|d| home.join(d).join(exe)).find(|p| p.is_file())
    })
}

/// Runs `claude <args>` for the profile in `config`; its output, or its
/// complaint.
async fn claude(config: &Path, cwd: Option<&Path>, args: &[&str]) -> Result<String> {
    let bin = claude_bin().context("Can't find Claude Code on this PC.")?;
    // Background sessions live on in the process group Mira belongs to:
    // under systemd they'd be killed with it on every update or restart.
    let scoped = cfg!(target_os = "linux") && args.contains(&"--bg") && std::env::var_os("INVOCATION_ID").is_some();
    let mut c = match crate::termdrive::which("systemd-run").filter(|_| scoped) {
        Some(s) => {
            let mut c = tokio::process::Command::new(s);
            c.args(["--user", "--scope", "--quiet", "--collect", "--"]).arg(&bin);
            c
        }
        None => tokio::process::Command::new(&bin),
    };
    c.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    for (k, _) in std::env::vars_os() {
        let k = k.to_string_lossy();
        if k == "CLAUDECODE" || k.starts_with("CLAUDE_CODE_") || k == "CLAUDE_CONFIG_DIR" || k == "CLAUDE_JOB_DIR" {
            c.env_remove(&*k);
        }
    }
    // The usual folder must not be named: Claude then looks for its
    // account file inside it.
    if directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()).is_none_or(|h| h.join(".claude") != config) {
        c.env("CLAUDE_CONFIG_DIR", config);
    }
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // no console window
    let out = tokio::time::timeout(Duration::from_secs(20), c.output()).await.map_err(|_| anyhow!("Claude Code didn't answer."))?.context("Can't run Claude Code.")?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        let e = String::from_utf8_lossy(&out.stderr);
        let line = e.lines().chain(text.lines()).map(str::trim).find(|l| !l.is_empty()).unwrap_or("no reason given");
        bail!("Claude Code: {}", line.chars().take(200).collect::<String>());
    }
    Ok(text)
}

fn parse_list(out: &str) -> HashMap<String, Running> {
    let v: Value = serde_json::from_str(out).unwrap_or_default();
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let pid = s["pid"].as_u64().and_then(|p| u32::try_from(p).ok());
            Some((
                s["sessionId"].as_str()?.to_string(),
                Running {
                    pid,
                    id: s["id"].as_str().unwrap_or_default().into(),
                    background: s["kind"] == "background",
                    // "waiting" too: something on its screen wants an answer.
                    busy: pid.is_some() && s["status"] != "idle",
                    waiting: s["status"] == "waiting",
                    alive: pid.is_some(),
                },
            ))
        })
        .collect()
}

/// The short id in "backgrounded · dc1686db".
fn started_id(out: &str) -> Option<&str> {
    out.split_once("backgrounded · ")?.1.split_whitespace().next()
}

/// The terminal process `pid` runs in, from its own environment.
#[cfg(target_os = "linux")]
fn term_of_pid(pid: u32) -> Option<Term> {
    let raw = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    let mut env = serde_json::Map::new();
    for kv in raw.split(|b| *b == 0) {
        if let Some((k, v)) = std::str::from_utf8(kv).ok().and_then(|s| s.split_once('='))
            && crate::termdrive::ENV_VARS.contains(&k)
        {
            env.insert(k.into(), v.into());
        }
    }
    Term::of(&crate::termdrive::detect(&Value::Object(env), crate::termdrive::which))
}

#[cfg(not(target_os = "linux"))]
fn term_of_pid(_: u32) -> Option<Term> {
    None
}

/// What stands in Claude Code's input line; None: no such line in sight (a
/// box is open, or this isn't Claude Code). The line sits between two rules.
fn typed(screen: &str) -> Option<String> {
    let lines: Vec<&str> = screen.lines().map(str::trim_end).collect();
    let rule = |l: &str| l.trim().chars().filter(|c| *c == '─').count() >= 10;
    let at = lines.iter().rposition(|l| l.trim_start().starts_with('❯'))?;
    if at == 0 || !rule(lines[at - 1]) {
        return None;
    }
    let end = at + lines[at..].iter().position(|l| rule(l))?;
    let first = lines[at].trim_start().trim_start_matches('❯');
    let all = std::iter::once(first).chain(lines[at + 1..end].iter().copied()).collect::<Vec<_>>().join(" ");
    Some(all.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Letters and digits only: terminals wrap and pad.
fn squash(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Presses Esc; the prompt Claude Code then puts back into the input line
/// (it does when nothing had come back yet).
fn interrupt(t: &dyn Driver, pause: Duration) -> Result<Option<String>> {
    let e = |e: String| anyhow!("Can't reach its terminal: {e}");
    let before = t.screen().unwrap_or_default();
    t.send(&Act::Key(Key::Escape)).map_err(e)?;
    // Something typed there already: not ours to remember.
    if typed(&before).is_none_or(|l| !l.is_empty()) {
        return Ok(None);
    }
    for _ in 0..10 {
        std::thread::sleep(pause);
        if let Some(l) = t.screen().ok().and_then(|s| typed(&s)).filter(|l| !l.is_empty()) {
            // The very prompt that was on the screen, not someone typing.
            return Ok((!squash(&l).is_empty() && squash(&before).contains(&squash(&l))).then_some(l));
        }
    }
    Ok(None)
}

/// Types `text` into the input line and sends it once the line shows it.
/// `back`: the prompt a stop put there ([`interrupt`]), which may go.
fn type_in(t: &dyn Driver, text: &str, back: Option<&str>, pause: Duration) -> Result<()> {
    let e = |e: String| anyhow!("Can't reach its terminal: {e}");
    let line_now = || typed(&t.screen().map_err(e)?).context("Its terminal shows something else right now. Look at the PC.");
    let mut before = line_now()?;
    if back.is_some_and(|b| b == before) {
        // Ctrl+U, once per line of it.
        for _ in 0..40 {
            t.send(&Act::Text("\x15".into())).map_err(e)?;
            std::thread::sleep(pause);
            before = line_now()?;
            if before.is_empty() {
                break;
            }
        }
    }
    // An empty line can show a suggestion ("Try …").
    if !before.is_empty() && !before.starts_with("Try \"") {
        bail!("Something is already typed there. Finish it on the PC first.");
    }
    // One line: a line break would send it early.
    let mut line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    // Enter would pick a file from the list an open "@…" shows.
    if line.rsplit(' ').next().is_some_and(|w| w.contains('@')) {
        line.push(' ');
    }
    t.send(&Act::Text(line.clone())).map_err(e)?;
    let want = squash(&line);
    for _ in 0..12 {
        std::thread::sleep(pause);
        if t.screen().ok().and_then(|s| typed(&s)).is_some_and(|now| squash(&now) == want) {
            t.send(&Act::Key(Key::Enter)).map_err(e)?;
            for _ in 0..12 {
                std::thread::sleep(pause);
                if t.screen().ok().and_then(|s| typed(&s)).is_none_or(|now| squash(&now) != want || want.is_empty()) {
                    return Ok(());
                }
            }
            bail!("It's typed in the terminal, but Enter didn't send it. Look at the PC.");
        }
    }
    bail!("Typed it, but the terminal didn't show it as expected, so it isn't sent. Look at the PC.")
}

impl Steer {
    fn cfg(hub: &Hub) -> SteerCfg {
        hub.config.borrow().integrations.ai_steer.clone()
    }

    async fn running(&self, config: &Path, max_age: Duration) -> Result<HashMap<String, Running>> {
        if let Some((at, l)) = self.lists.lock().unwrap().get(config)
            && at.elapsed() < max_age
        {
            return Ok(l.clone());
        }
        let l = parse_list(&claude(config, None, &["agents", "--json", "--all"]).await?);
        self.lists.lock().unwrap().insert(config.into(), (Instant::now(), l.clone()));
        Ok(l)
    }

    /// A Claude session's config folder, folder and title.
    fn claude_session(hub: &Hub, id: &str) -> Option<(PathBuf, PathBuf, String)> {
        let (profile, title) = hub.ai.overview.borrow().sessions.iter().find(|s| s.id == id).map(|s| (s.profile.clone(), s.title.clone()))?;
        let config = hub.ai.config_dirs().into_iter().find(|(p, _)| *p == profile)?.1;
        Some((config, hub.ai.cwd(id)?.into(), title))
    }

    /// Is this session's terminal one Mira can type into?
    fn terminal(r: &Running) -> Option<Term> {
        r.pid.and_then(term_of_pid)
    }

    fn describe(r: Option<&Running>) -> (bool, bool, String) {
        match r {
            // While its card is up it's answered there; this is for later.
            Some(r) if r.alive && r.background && r.waiting => (false, true, "It waits for an answer. If its question isn't here any more, stop it and write what to do.".into()),
            Some(r) if r.alive && r.background => (!r.busy, r.busy, if r.busy { "Working. Stop it, or write when it's done.".into() } else { String::new() }),
            Some(r) if r.alive => match Self::terminal(r) {
                Some(_) if r.busy => (false, true, "Working. Stop it, or write when it's done.".into()),
                Some(_) => (true, false, String::new()),
                None => (false, false, "It's open in a terminal Mira can't type into. Use it on the PC, or close it there to go on from here.".into()),
            },
            _ => (true, false, String::new()),
        }
    }

    /// A phone looks at Claude session `id`: tells phones what they can do.
    pub async fn look(&self, hub: &Hub, id: &str) {
        self.finished.send_if_modified(|l| {
            let n = l.len();
            l.retain(|f| f.session != id);
            l.len() != n
        });
        if !Self::cfg(hub).on {
            return;
        }
        let Some((config, _, title)) = Self::claude_session(hub, id) else { return };
        let (send, stop, why) = match self.running(&config, Duration::from_secs(10)).await {
            Ok(l) => Self::describe(l.get(id)),
            Err(e) => (false, false, format!("{e:#}")),
        };
        self.looked.lock().unwrap().insert(id.into(), (Instant::now(), AiTarget { id: id.into(), tool: "claude".into(), title, send, stop, why }));
        self.publish(hub);
    }

    pub fn publish(&self, hub: &Hub) {
        let cfg = Self::cfg(hub);
        let mut info = AiSteering { on: cfg.on, ..Default::default() };
        if cfg.on {
            let open: Vec<String> = self.live().into_iter().map(|(_, d)| d).collect();
            info.projects = cfg
                .projects
                .iter()
                .filter(|p| p.tool != "opencode" || open.contains(&clean_dir(&p.dir)))
                .map(|p| AiProject { id: p.id.clone(), name: p.name.clone(), tool: p.tool.clone() })
                .collect();
            {
                let mut m = self.looked.lock().unwrap();
                m.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(60));
                info.sessions = m.values().map(|(_, t)| t.clone()).collect();
            }
            let live = self.live();
            info.sessions.extend(self.oc.lock().unwrap().iter().filter(|(_, (w, ..))| live.contains(w)).map(|(id, (_, name, busy))| AiTarget {
                id: id.clone(),
                tool: "opencode".into(),
                title: name.clone(),
                send: true,
                stop: *busy,
                why: String::new(),
            }));
            info.sessions.sort_by(|a, b| a.id.cmp(&b.id));
        }
        self.info.send_if_modified(|i| {
            let new = *i != info;
            if new {
                *i = info;
            }
            new
        });
    }

    /// Does what a phone asked; what to tell it.
    pub async fn run(&self, hub: &Hub, m: AiSteer) -> Result<String> {
        let cfg = Self::cfg(hub);
        if !cfg.on {
            bail!("Working with AI from the phone is off. Switch it on in the panel under Apps & services.");
        }
        {
            let mut d = self.done_ids.lock().unwrap();
            if m.id.is_empty() || d.contains(&m.id) {
                bail!("That was already sent.");
            }
            d.push_back(m.id.clone());
            if d.len() > 200 {
                d.pop_front();
            }
        }
        let opencode = self.oc.lock().unwrap().get(&m.target).map(|s| s.0.clone());
        match m.op.as_str() {
            "send" => {
                let text = checked(&m.text)?;
                match opencode {
                    Some(w) => drop(self.ask_opencode(&w, json!({ "op": "send", "session": m.target, "text": text })).await?),
                    None => self.claude_send(hub, &m.target, &text).await?,
                };
                self.turns.lock().unwrap().insert(m.target.clone(), (crate::unix_now(), true));
                Ok("Sent".into())
            }
            "stop" => {
                match opencode {
                    Some(w) => drop(self.ask_opencode(&w, json!({ "op": "stop", "session": m.target })).await?),
                    None => self.claude_stop(hub, &m.target).await?,
                }
                Ok("Stopped".into())
            }
            "start" => {
                let text = checked(&m.text)?;
                let p = cfg.projects.iter().find(|p| p.id == m.target).context("That project isn't in the panel's list any more.")?;
                let dir = clean_dir(&p.dir);
                if !Path::new(&dir).is_dir() {
                    bail!("{} isn't there any more.", p.name);
                }
                let session = if p.tool == "opencode" {
                    let w = self.live().into_iter().find(|(_, d)| *d == dir).context("Open OpenCode in that project on the PC first.")?;
                    self.ask_opencode(&w, json!({ "op": "start", "text": text })).await?
                } else {
                    let config = self.profile(hub, &p.profile)?;
                    let out = claude(&config, Some(Path::new(&dir)), &["--bg", "--permission-mode", "manual", "--", &text]).await?;
                    let id = started_id(&out).context("Claude Code didn't say whether it started.")?.to_string();
                    let l = self.running(&config, Duration::ZERO).await.unwrap_or_default();
                    l.into_iter().find(|(_, r)| r.id == id).map(|(s, _)| s).unwrap_or(id)
                };
                self.turns.lock().unwrap().insert(session, (crate::unix_now(), true));
                Ok(format!("Started in {}", p.name))
            }
            _ => bail!("Update Mira on the PC to do that."),
        }
    }

    fn profile(&self, hub: &Hub, name: &str) -> Result<PathBuf> {
        let dirs = hub.ai.config_dirs();
        let usual = if name.is_empty() { "claude" } else { name };
        dirs.iter().find(|(p, _)| p == usual).or(dirs.first().filter(|_| name.is_empty())).map(|(_, d)| d.clone()).context("Mira doesn't know that Claude Code profile. If it's new, restart Mira on the PC.")
    }

    async fn claude_send(&self, hub: &Hub, id: &str, text: &str) -> Result<()> {
        let (config, cwd, _) = Self::claude_session(hub, id).context("That session is gone.")?;
        let list = self.running(&config, Duration::ZERO).await?;
        let r = list.get(id);
        let (can, _, why) = Self::describe(r);
        if !can {
            bail!("{why}");
        }
        self.lists.lock().unwrap().remove(&config);
        if let Some(r) = r.filter(|r| r.alive && !r.background) {
            let t = Self::terminal(r).context("Its terminal is gone.")?;
            let text = text.to_string();
            let back = self.back.lock().unwrap().remove(id);
            return tokio::task::spawn_blocking(move || type_in(&t, &text, back.as_deref(), Duration::from_millis(80))).await?;
        }
        if !cwd.is_dir() {
            bail!("Its folder isn't there any more.");
        }
        let known = r.is_some();
        if let Some(r) = r.filter(|r| r.alive) {
            claude(&config, None, &["stop", &r.id]).await?;
        }
        // One that ran in the background before keeps its own options (naming
        // any makes a copy); a terminal's session goes on in manual mode.
        let mut args = vec!["--resume", id, "--bg"];
        if !known {
            args.extend(["--permission-mode", "manual"]);
        }
        args.extend(["--", text]);
        let out = claude(&config, Some(&cwd), &args).await?;
        match started_id(&out) {
            Some(new) if id.starts_with(new) => Ok(()),
            Some(copy) => {
                let _ = claude(&config, None, &["stop", copy]).await;
                bail!("Claude Code made a copy instead of going on with this session. The copy is stopped; try again.")
            }
            None => bail!("Claude Code didn't say whether it went on."),
        }
    }

    async fn claude_stop(&self, hub: &Hub, id: &str) -> Result<()> {
        let (config, ..) = Self::claude_session(hub, id).context("That session is gone.")?;
        let list = self.running(&config, Duration::ZERO).await?;
        let r = list.get(id).filter(|r| r.alive).context("It isn't running.")?;
        self.lists.lock().unwrap().remove(&config);
        if r.background {
            return claude(&config, None, &["stop", &r.id]).await.map(|_| ());
        }
        if !r.busy {
            bail!("It isn't working right now.");
        }
        let t = Self::terminal(r).context("It's open in a terminal Mira can't type into. Stop it on the PC.")?;
        let back = tokio::task::spawn_blocking(move || interrupt(&t, Duration::from_millis(80))).await??;
        let mut m = self.back.lock().unwrap();
        match back {
            Some(b) => drop(m.insert(id.into(), b)),
            None => drop(m.remove(id)),
        }
        Ok(())
    }

    // ---- OpenCode ----------------------------------------------------------

    /// Windows whose listener is there: (process, folder).
    fn live(&self) -> Vec<Window> {
        self.listeners.lock().unwrap().iter().filter(|(_, l)| l.seen.elapsed() < POLL + Duration::from_secs(10)).map(|(w, _)| w.clone()).collect()
    }

    /// A listener's request: its next command, or `{}` after [`POLL`].
    /// `{"off": true}`: come back later.
    pub async fn listen(&self, hub: &Hub, pid: u32, dir: &str) -> Value {
        if !Self::cfg(hub).on {
            return json!({ "off": true });
        }
        let w: Window = (pid, clean_dir(dir));
        let new = !self.live().contains(&w);
        let wake = {
            let mut m = self.listeners.lock().unwrap();
            m.retain(|k, l| *k == w || l.seen.elapsed() < POLL * 4);
            let l = m.entry(w.clone()).or_insert_with(|| Listener { seen: Instant::now(), queue: VecDeque::new(), wake: Default::default() });
            l.seen = Instant::now();
            l.wake.clone()
        };
        if new {
            self.publish(hub);
        }
        // Dropped while waiting: the window closed.
        struct Gone<'a>(&'a Steer, &'a Hub, Window, bool);
        impl Drop for Gone<'_> {
            fn drop(&mut self) {
                if !self.3 {
                    self.0.listeners.lock().unwrap().remove(&self.2);
                    self.0.publish(self.1);
                }
            }
        }
        let mut open = Gone(self, hub, w.clone(), false);
        let until = tokio::time::Instant::now() + POLL;
        loop {
            let woken = wake.notified();
            let next = self.listeners.lock().unwrap().get_mut(&w).and_then(|l| {
                l.seen = Instant::now();
                l.queue.retain(|(_, at)| at.elapsed() < Duration::from_secs(5));
                l.queue.pop_front()
            });
            if let Some((cmd, _)) = next {
                open.3 = true;
                return cmd;
            }
            if tokio::time::timeout_at(until, woken).await.is_err() {
                open.3 = true;
                return json!({});
            }
        }
    }

    /// Hands `cmd` to the window's plugin; the session it was for.
    async fn ask_opencode(&self, w: &Window, mut cmd: Value) -> Result<String> {
        if !self.live().contains(w) {
            bail!("That OpenCode window is closed. Open the session on the PC again.");
        }
        let id = format!("{:016x}", rand::random::<u64>());
        cmd["id"] = json!(id);
        let (tx, rx) = oneshot::channel();
        self.replies.lock().unwrap().insert(id.clone(), tx);
        if let Some(l) = self.listeners.lock().unwrap().get_mut(w) {
            l.queue.push_back((cmd, Instant::now()));
            l.wake.notify_one();
        }
        let r = tokio::time::timeout(Duration::from_secs(10), rx).await;
        self.replies.lock().unwrap().remove(&id);
        match r {
            Ok(Ok(Ok(session))) => Ok(session),
            Ok(Ok(Err(e))) => bail!("OpenCode: {}", e.chars().take(200).collect::<String>()),
            _ => bail!("OpenCode didn't answer. Look at the PC before you send it again."),
        }
    }

    /// The plugin's own events: how a command went.
    pub fn opencode_result(&self, p: &Value) {
        let Some(tx) = p["id"].as_str().and_then(|id| self.replies.lock().unwrap().remove(id)) else { return };
        let _ = tx.send(if p["ok"] == true { Ok(p["session"].as_str().unwrap_or_default().into()) } else { Err(p["error"].as_str().unwrap_or("it refused").into()) });
    }

    /// A session's event in Claude Code's words (see [`crate::agents`]).
    /// `said`: the AI's last words, with a Stop.
    pub fn event(&self, hub: &Hub, tool: &str, v: &Value, pid: Option<u32>, said: Option<&str>) {
        let Some(id) = v["session_id"].as_str().filter(|s| !s.is_empty()) else { return };
        let what = v["hook_event_name"].as_str().unwrap_or_default();
        // A helper agent's own session: its parent's turn is what counts.
        if v["child"] == true {
            return;
        }
        let folder = crate::agents::project(v);
        if tool == "opencode" {
            let mut oc = self.oc.lock().unwrap();
            if what == "SessionEnd" {
                oc.remove(id);
            } else if let Some(pid) = pid {
                let was = oc.get(id).is_some_and(|s| s.2);
                let busy = match what {
                    "Stop" | "SessionStart" => false,
                    "UserPromptSubmit" | "PreToolUse" | "PostToolUse" | "PermissionRequest" => true,
                    _ => was,
                };
                let name = if folder.is_empty() { oc.get(id).map(|s| s.1.clone()).unwrap_or_default() } else { folder.clone() };
                oc.insert(id.into(), ((pid, clean_dir(v["cwd"].as_str().unwrap_or_default())), name, busy));
            }
            drop(oc);
            self.publish(hub);
        }
        let now = crate::unix_now();
        match what {
            "UserPromptSubmit" | "SessionEnd" => {
                self.finished.send_if_modified(|l| {
                    let n = l.len();
                    l.retain(|f| f.session != id);
                    l.len() != n
                });
                let mut t = self.turns.lock().unwrap();
                t.retain(|_, (at, _)| now.saturating_sub(*at) < 24 * 3600);
                if what == "SessionEnd" {
                    t.remove(id);
                } else {
                    // The phone's own mark was set as it sent this.
                    let ours = t.get(id).is_some_and(|(at, ours)| *ours && now.saturating_sub(*at) < 30);
                    t.insert(id.into(), (now, ours));
                }
            }
            "Stop" if v["background_tasks"].as_array().is_none_or(|a| a.is_empty()) => {
                let Some((at, ours)) = self.turns.lock().unwrap().remove(id) else { return };
                if !ours && now.saturating_sub(at) < LONG_TURN || Self::cfg(hub).quiet {
                    return;
                }
                let title = hub.ai.overview.borrow().sessions.iter().find(|s| s.id == id).map(|s| s.title.clone()).filter(|t| !t.is_empty());
                let title = title.unwrap_or(if folder.is_empty() { crate::agents::label(tool) } else { folder });
                let summary = summary(said.unwrap_or_default());
                hub.toast(if summary.is_empty() { format!("{title}: done") } else { format!("{title}: {summary}") });
                self.finished.send_modify(|l| {
                    l.retain(|f| f.session != id && now.saturating_sub(f.at) < FINISHED_FOR);
                    l.insert(0, Finished { session: id.into(), title, summary, at: now });
                    l.truncate(8);
                });
            }
            // Agents that don't say when a turn begins (and a Mira that
            // started during one).
            "PreToolUse" => {
                self.turns.lock().unwrap().entry(id.into()).or_insert((now, false));
            }
            _ => {}
        }
    }
}

fn clean_dir(d: &str) -> String {
    let d = crate::dev::admin::expand(d).to_string_lossy().into_owned();
    let t = d.trim_end_matches(['/', '\\']);
    if t.is_empty() { d } else { t.to_string() }
}

pub fn spawn(hub: Arc<Hub>) {
    tokio::spawn(async move {
        let mut cfg = hub.config.subscribe();
        loop {
            cfg.borrow_and_update();
            hub.steer.publish(&hub);
            // Windows that closed, notices that got old.
            hub.steer.finished.send_if_modified(|l| {
                let (n, now) = (l.len(), crate::unix_now());
                l.retain(|f| now.saturating_sub(f.at) < FINISHED_FOR);
                l.len() != n
            });
            let _ = tokio::time::timeout(Duration::from_secs(60), cfg.changed()).await;
        }
    });
}

/// `mirad agent opencode --listen <folder>`: prints each command as a line
/// until OpenCode (which holds our stdin) is gone.
pub fn listen_cli(admin: std::net::SocketAddr, dir: &str) {
    std::thread::spawn(|| {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        std::process::exit(0);
    });
    let body = json!({ "pid": mira_platform::focus::parent_pid(), "dir": dir }).to_string();
    loop {
        let got = crate::hook::request(admin, "POST", "/api/agent-listen", body.as_bytes(), POLL + Duration::from_secs(5));
        let v: Value = got.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(json!({ "off": true }));
        if v["op"].is_string() {
            use std::io::Write;
            let mut out = std::io::stdout().lock();
            if writeln!(out, "{v}").and_then(|()| out.flush()).is_err() {
                return;
            }
        } else if v["off"] == true {
            std::thread::sleep(Duration::from_secs(20));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_messages_pass() {
        assert_eq!(checked("  -rf is fine\nas text\u{1b}[A ").unwrap(), "-rf is fine\nas text[A");
        for bad in ["", "  \n", "/clear", " !rm -rf ~", &"x".repeat(MAX_TEXT + 1)] {
            assert!(checked(bad).is_err(), "{bad:.20}");
        }
    }

    #[test]
    fn the_summary_is_the_first_real_line() {
        assert_eq!(summary("\n---\n## **Fixed** the `login` bug\nMore"), "Fixed the login bug");
        assert_eq!(summary(&"é".repeat(300)).chars().count(), 161);
        assert_eq!(summary(""), "");
    }

    #[test]
    fn reads_claudes_own_list() {
        // As 2.1.358 printed it.
        let l = parse_list(
            r#"[{"pid":37,"id":"357062a9","cwd":"/w","kind":"background","sessionId":"357062a9-17a1","status":"waiting","state":"blocked"},
                {"id":"a777001f","cwd":"/w","kind":"background","sessionId":"a777001f-9e29","state":"stopped"},
                {"pid":9,"cwd":"/w","kind":"interactive","sessionId":"i1","status":"idle"}]"#,
        );
        assert!(l["357062a9-17a1"].busy && l["357062a9-17a1"].background);
        assert!(!l["a777001f-9e29"].alive && !l["a777001f-9e29"].busy);
        assert!(l["i1"].alive && !l["i1"].background && !l["i1"].busy);
        let d = |r: Option<&Running>| {
            let (send, stop, why) = Steer::describe(r);
            (send, stop, why.is_empty())
        };
        assert_eq!(d(l.get("357062a9-17a1")), (false, true, false));
        assert_eq!(d(l.get("a777001f-9e29")), (true, false, true));
        assert_eq!(d(None), (true, false, true));
        // Open somewhere Mira can't type: never a copy, only the reason.
        let lost = Running { pid: Some(u32::MAX), alive: true, ..Default::default() };
        assert_eq!(d(Some(&lost)), (false, false, false));
        assert_eq!(started_id("backgrounded · dc1686db\n  claude agents"), Some("dc1686db"));
        assert_eq!(started_id("[0] backgrounded · cb0832db · ok\n"), Some("cb0832db"));
        assert_eq!(started_id("nope"), None);
    }

    /// Claude Code's input line, typed into.
    struct Fake {
        line: Mutex<String>,
        box_open: bool,
        deaf: bool,
        /// Esc puts this back.
        working: &'static str,
        sent: Mutex<Vec<Act>>,
    }
    impl Driver for Fake {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn send(&self, a: &Act) -> Result<(), String> {
            self.sent.lock().unwrap().push(a.clone());
            let mut line = self.line.lock().unwrap();
            match a {
                Act::Text(t) if t == "\x15" => line.clear(),
                Act::Text(t) if !self.deaf => line.push_str(t),
                Act::Key(Key::Enter) => line.clear(),
                Act::Key(Key::Escape) => line.push_str(self.working),
                _ => {}
            }
            Ok(())
        }
        fn screen(&self) -> Result<String, String> {
            let r = "─".repeat(40);
            Ok(if self.box_open {
                format!("Do you want to proceed?\n ❯ 1. Yes\n   2. No\n{r}\n")
            } else {
                // Wrapped at 30.
                let l: Vec<char> = self.line.lock().unwrap().chars().collect();
                let rows: Vec<String> = l.chunks(30).map(|c| c.iter().collect()).collect();
                format!("❯ earlier message\n❯ slow one\n● done\n{r}\n❯ {}\n{r}\n  ? for shortcuts\n", rows.join("\n  "))
            })
        }
    }

    #[test]
    fn types_only_into_an_empty_line_and_sends_what_it_sees() {
        let fake = |line: &str, box_open, deaf| Fake { line: Mutex::new(line.into()), box_open, deaf, working: "", sent: Default::default() };
        let go = |f: &Fake, t: &str| type_in(f, t, None, Duration::from_millis(1));
        let f = fake("", false, false);
        go(&f, "please run the tests again\nand fix what fails").unwrap();
        let sent = f.sent.lock().unwrap().clone();
        assert_eq!(sent, [Act::Text("please run the tests again and fix what fails".into()), Act::Key(Key::Enter)]);
        // A draft, an open box: untouched.
        for f in [fake("half a thought", false, false), fake("", true, false)] {
            assert!(go(&f, "hello").is_err());
            assert!(f.sent.lock().unwrap().is_empty());
        }
        // Not seen on the screen: no Enter.
        let f = fake("", false, true);
        assert!(go(&f, "hello").is_err());
        assert_eq!(f.sent.lock().unwrap().len(), 1);
    }

    /// Stopped before anything came back, Claude Code puts the prompt back
    /// into the line: the next message replaces it, and only it.
    #[test]
    fn after_a_stop_the_put_back_prompt_makes_room() {
        let ms = Duration::from_millis(1);
        let fake = |working| Fake { line: Default::default(), box_open: false, deaf: false, working, sent: Default::default() };
        let f = fake("slow one");
        let back = interrupt(&f, ms).unwrap();
        assert_eq!(back.as_deref(), Some("slow one"));
        type_in(&f, "do this instead", back.as_deref(), ms).unwrap();
        assert_eq!(f.sent.lock().unwrap()[1..], [Act::Text("\x15".into()), Act::Text("do this instead".into()), Act::Key(Key::Enter)]);
        // Changed on the PC meanwhile, or typed by someone: stays.
        let f = fake("slow one");
        let back = interrupt(&f, ms).unwrap();
        f.line.lock().unwrap().push_str(" but nicer");
        assert!(type_in(&f, "x", back.as_deref(), ms).is_err());
        assert_eq!(*f.line.lock().unwrap(), "slow one but nicer");
        assert_eq!(interrupt(&fake("something new"), ms).unwrap(), None);
        // A file name at the end: the list it opens is closed first.
        let f = fake("");
        type_in(&f, "look at @src", None, ms).unwrap();
        assert_eq!(f.sent.lock().unwrap()[0], Act::Text("look at @src ".into()));
    }
}
