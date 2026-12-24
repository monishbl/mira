//! Typing a phone's answer into Claude Code's own question box ("both"
//! mode, 1.16).
//!
//! A PreToolUse hook can't let the terminal ask while it waits (Claude Code
//! shows its box only after the hook returns). When the session runs in a
//! terminal Mira can type into (kitty with remote control, tmux, WezTerm),
//! the hook returns at once, Claude Code shows its own box, and the card on
//! the phone mirrors it ([`mirror`]). (Elsewhere "both" goes phone first
//! and then to the same box, see [`crate::asks::decide`]; 1.15–1.16 sent it
//! to Mira's MCP form instead.) Whichever is answered first wins:
//! - the phone: its answer is typed into that box, key by key, the way the
//!   user would ([`plan`]), and PostToolUse confirms what landed;
//! - the terminal: PostToolUse carries the answers and the card folds
//!   ([`crate::asks::Asks::on_event`]); Esc there sends no event at all, so
//!   the box is watched on screen and the card folds when it's gone.
//!
//! On Windows, WezTerm works the same way (`wezterm.exe cli`). Windows
//! Terminal and conhost have no API to type into a given tab or read its
//! screen (only injecting keystrokes into whatever window is focused,
//! which is never safe here), so sessions there go phone first.
//!
//! Keys must never reach anything but that box: they only go to the window
//! or pane captured when the ask began (from Claude Code's environment,
//! which the hook inherits), and only after the screen shows the box still
//! waiting at its first question with nothing picked. Anything else, and
//! the phone is told to answer it in the terminal.
//!
//! The box's keys (Claude Code 2.1.332, learned in a sandboxed session):
//! - single choice: the option's digit picks it and moves on; the digit of
//!   "Type something." (options + 1) focuses its text field, and Enter
//!   confirms what was typed there;
//! - multi choice: digits toggle and the cursor stays on row 1; Down moves
//!   it (to the "Type something" row after the options, typing there checks
//!   it, then to "Next"/"Submit"), Enter on that last row moves on;
//! - several questions (or a multi choice) end on a review: its "1" is
//!   "Submit answers". One single-choice question has no review: its digit
//!   submits;
//! - → / ← move between question tabs; Esc declines the whole ask.

use crate::asks::{Asks, Waited};
use mira_proto::{AgentAnswer, AgentAskMore, AgentQuestion};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The environment variables that say which terminal a process runs in,
/// as `mirad hook` forwards them (it inherits Claude Code's environment).
pub const ENV_VARS: [&str; 8] = [
    "KITTY_WINDOW_ID",
    "KITTY_LISTEN_ON",
    "KITTY_PID",
    "TMUX",
    "TMUX_PANE",
    "WEZTERM_PANE",
    "WEZTERM_UNIX_SOCKET",
    // Claude Code sets it in a background session (no terminal at all).
    "CLAUDE_JOB_DIR",
];

/// Those of [`ENV_VARS`] that are set here, as a JSON object (small: the
/// hook and the status line send it with every call).
pub fn env_json() -> Value {
    let mut o = serde_json::Map::new();
    for k in ENV_VARS {
        if let Ok(v) = std::env::var(k)
            && !v.is_empty()
        {
            o.insert(k.into(), v.into());
        }
    }
    Value::Object(o)
}

/// Where keys go: one window or pane, never "the focused one".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// `kitten @ --to <to> … --match id:<window>`.
    Kitty { to: String, window: String },
    /// `tmux -S <socket> … -t <pane>`.
    Tmux { socket: String, pane: String },
    /// `wezterm cli … --pane-id <pane>`; `socket` is WEZTERM_UNIX_SOCKET.
    WezTerm { pane: String, socket: String },
}

impl Target {
    pub fn kind(&self) -> &'static str {
        match self {
            Target::Kitty { .. } => "kitty",
            Target::Tmux { .. } => "tmux",
            Target::WezTerm { .. } => "wezterm",
        }
    }
}

/// What [`detect`] found for a session's terminal.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Found {
    /// "kitty", "tmux", "wezterm", or "" (none of them).
    pub kind: &'static str,
    /// Set when Mira can type there.
    pub target: Option<Target>,
    /// The program that does it (`kitten`, `tmux`, `wezterm`).
    pub prog: Option<PathBuf>,
    /// Why not, when it can't ("kitty remote control off"…).
    pub note: String,
}

impl Found {
    /// The status line's and the admin panel's word for it: "kitty", or
    /// "phone first: kitty remote control off" (Claude Code's box after
    /// the phone's glance).
    pub fn label(&self) -> String {
        match (&self.target, self.note.as_str()) {
            (Some(t), _) => t.kind().into(),
            (None, "") => "phone first".into(),
            (None, n) => format!("phone first: {n}"),
        }
    }
}

/// The terminal `env` (see [`env_json`]) points at, with `which` finding
/// programs. tmux first: inside tmux, the outer terminal's window shows
/// whichever pane is active, which may not be Claude's. Each needs its own
/// pane or window id: without one there is no single place to type into.
pub fn detect(env: &Value, which: impl Fn(&str) -> Option<PathBuf>) -> Found {
    let get = |k: &str| env[k].as_str().unwrap_or_default().trim().to_string();
    let (tmux, pane) = (get("TMUX"), get("TMUX_PANE"));
    if !tmux.is_empty() {
        let socket = tmux.split(',').next().unwrap_or_default().to_string();
        let found = |note: &str| Found { kind: "tmux", note: note.into(), ..Default::default() };
        if pane.is_empty() || socket.is_empty() {
            return found("tmux pane unknown");
        }
        let Some(prog) = which("tmux") else { return found("tmux not found") };
        return Found { kind: "tmux", target: Some(Target::Tmux { socket, pane }), prog: Some(prog), note: String::new() };
    }
    let wez = get("WEZTERM_PANE");
    if !wez.is_empty() {
        let Some(prog) = which("wezterm") else {
            return Found { kind: "wezterm", note: "wezterm CLI not found".into(), ..Default::default() };
        };
        let target = Target::WezTerm { pane: wez, socket: get("WEZTERM_UNIX_SOCKET") };
        return Found { kind: "wezterm", target: Some(target), prog: Some(prog), note: String::new() };
    }
    let window = get("KITTY_WINDOW_ID");
    if !window.is_empty() {
        let found = |note: &str| Found { kind: "kitty", note: note.into(), ..Default::default() };
        let to = get("KITTY_LISTEN_ON");
        // kitty sets KITTY_LISTEN_ON only with `listen_on` (and remote
        // control allowed) in kitty.conf: see [`kitty_enable`].
        if to.is_empty() {
            return found("kitty remote control off");
        }
        // `kitten` is kitty's fast client; `kitty @` does the same, slower.
        let Some(prog) = which("kitten").or_else(|| which("kitty")) else { return found("kitten not found") };
        return Found { kind: "kitty", target: Some(Target::Kitty { to, window }), prog: Some(prog), note: String::new() };
    }
    Found::default()
}

/// A program on PATH (what a shell would run).
pub fn which(prog: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    // Windows: `wezterm` is `wezterm.exe` on disk.
    let names: Vec<String> = if cfg!(windows) && Path::new(prog).extension().is_none() {
        vec![format!("{prog}.exe"), prog.to_string()]
    } else {
        vec![prog.to_string()]
    };
    std::env::split_paths(&path).flat_map(|d| names.iter().map(move |n| d.join(n))).find(|p| is_exe(p))
}

fn is_exe(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

// ------------------------------------------------------------------ keys

/// A key the box reacts to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// 1–9.
    Digit(u8),
    Down,
    Right,
    Enter,
    Escape,
}

/// One thing to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Key(Key),
    /// Typed as is (never as a paste: the box takes typed text only).
    Text(String),
}

/// A command line for the terminal's CLI: `args` after the program, extra
/// `env`, and `stdin` to feed it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Cmd {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub stdin: Option<String>,
}

fn strs(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// How `target`'s CLI sends `act`.
pub fn send_cmd(target: &Target, act: &Act) -> Cmd {
    match target {
        Target::Tmux { socket, pane } => {
            let mut args = strs(&["-S", socket, "send-keys", "-t", pane]);
            match act {
                // -l: literally these characters, never a key name ("Enter"
                // typed as a word stays a word).
                Act::Text(t) => args.extend(strs(&["-l", "--", t])),
                Act::Key(Key::Digit(d)) => args.extend(strs(&["-l", "--", &d.to_string()])),
                Act::Key(k) => args.push(
                    match k {
                        Key::Down => "Down",
                        Key::Right => "Right",
                        Key::Enter => "Enter",
                        _ => "Escape",
                    }
                    .into(),
                ),
            }
            Cmd { args, ..Default::default() }
        }
        Target::Kitty { to, window } => {
            let m = format!("id:{window}");
            match act {
                // --stdin: sent as is; the text argument would have its
                // backslash escapes interpreted.
                Act::Text(t) => Cmd { args: strs(&["@", "--to", to, "send-text", "--match", &m, "--stdin"]), env: vec![], stdin: Some(t.clone()) },
                // send-key: kitty encodes it for the keyboard mode the
                // program asked for (Claude Code may use kitty's protocol).
                Act::Key(k) => {
                    let name = match k {
                        Key::Digit(d) => d.to_string(),
                        Key::Down => "down".into(),
                        Key::Right => "right".into(),
                        Key::Enter => "enter".into(),
                        Key::Escape => "escape".into(),
                    };
                    Cmd { args: strs(&["@", "--to", to, "send-key", "--match", &m, &name]), ..Default::default() }
                }
            }
        }
        Target::WezTerm { pane, socket } => {
            // --no-paste: as if typed (a paste could be taken as one block).
            let bytes = match act {
                Act::Text(t) => t.clone(),
                Act::Key(Key::Digit(d)) => d.to_string(),
                Act::Key(Key::Down) => "\x1b[B".into(),
                Act::Key(Key::Right) => "\x1b[C".into(),
                Act::Key(Key::Enter) => "\r".into(),
                Act::Key(Key::Escape) => "\x1b".into(),
            };
            Cmd { args: strs(&["cli", "send-text", "--pane-id", pane, "--no-paste", "--", &bytes]), env: wez_env(socket), stdin: None }
        }
    }
}

fn wez_env(socket: &str) -> Vec<(String, String)> {
    if socket.is_empty() { vec![] } else { vec![("WEZTERM_UNIX_SOCKET".into(), socket.into())] }
}

/// How `target`'s CLI reads what its window shows.
pub fn read_cmd(target: &Target) -> Cmd {
    match target {
        // -J: wrapped lines joined, so long questions read as one.
        Target::Tmux { socket, pane } => Cmd { args: strs(&["-S", socket, "capture-pane", "-p", "-J", "-t", pane]), ..Default::default() },
        Target::Kitty { to, window } => {
            Cmd { args: strs(&["@", "--to", to, "get-text", "--match", &format!("id:{window}")]), ..Default::default() }
        }
        Target::WezTerm { pane, socket } => Cmd { args: strs(&["cli", "get-text", "--pane-id", pane]), env: wez_env(socket), stdin: None },
    }
}

// ------------------------------------------------------------------ plans

/// What the screen must show before a stage's keys go out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect {
    /// The box at question `i` (0-based).
    Question(usize),
    /// The review ("Submit answers").
    Review,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage {
    pub expect: Expect,
    pub acts: Vec<Act>,
}

/// The options of `q` that `answer` picked, and the rest as typed text.
/// The phone sends a single choice as its label or the typed words, a
/// multi choice as labels then typed words, joined by ", ".
pub fn split_answer(q: &AgentQuestion, answer: &str) -> (Vec<usize>, String) {
    let answer = answer.trim();
    let index = |s: &str| q.options.iter().position(|o| o.label.trim() == s.trim());
    if !q.multi {
        return match index(answer) {
            Some(j) => (vec![j], String::new()),
            None => (vec![], answer.to_string()),
        };
    }
    let parts: Vec<&str> = answer.split(", ").collect();
    let (mut picked, mut rest) = (Vec::new(), Vec::new());
    let mut i = 0;
    while i < parts.len() {
        // The longest run of parts that is a label (labels may hold ", ").
        let hit = (i + 1..=parts.len()).rev().find_map(|j| index(&parts[i..j].join(", ")).map(|k| (j, k)));
        match hit {
            Some((j, k)) => {
                if !picked.contains(&k) {
                    picked.push(k);
                }
                i = j;
            }
            None => {
                rest.push(parts[i]);
                i += 1;
            }
        }
    }
    (picked, rest.join(", "))
}

/// Typed text stays on one line: Enter would confirm it early, and other
/// control characters would be keys.
fn one_line(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The keys that give `answers` (question → answer, as the phone sends
/// them) to the box asking `qs`, one stage per question and the review.
/// None when they can't be typed (too many options for a digit).
pub fn plan(qs: &[AgentQuestion], answers: &[(String, String)]) -> Option<Vec<Stage>> {
    if qs.is_empty() {
        return None;
    }
    let mut stages = Vec::new();
    for (i, q) in qs.iter().enumerate() {
        let m = q.options.len();
        // "Type something" is digit m + 1.
        if m + 1 > 9 {
            return None;
        }
        let digit = |j: usize| Act::Key(Key::Digit(j as u8 + 1));
        let mut acts = Vec::new();
        match answers.iter().find(|(t, a)| *t == q.question && !a.trim().is_empty()) {
            // Not answered on the phone: on to the next tab, unanswered.
            None => acts.push(Act::Key(Key::Right)),
            Some((_, a)) => {
                let (picked, text) = split_answer(q, a);
                let text = one_line(&text);
                if !q.multi {
                    match picked.first() {
                        Some(&j) => acts.push(digit(j)),
                        None => acts.extend([digit(m), Act::Text(text), Act::Key(Key::Enter)]),
                    }
                } else {
                    acts.extend(picked.iter().map(|&j| digit(j)));
                    // The cursor is on row 1: down to "Type something", or
                    // past it to Next / Submit.
                    if text.is_empty() {
                        acts.extend((0..=m).map(|_| Act::Key(Key::Down)));
                    } else {
                        acts.extend((0..m).map(|_| Act::Key(Key::Down)));
                        acts.extend([Act::Text(text), Act::Key(Key::Down)]);
                    }
                    acts.push(Act::Key(Key::Enter));
                }
            }
        }
        stages.push(Stage { expect: Expect::Question(i), acts });
    }
    if !(qs.len() == 1 && !qs[0].multi) {
        stages.push(Stage { expect: Expect::Review, acts: vec![Act::Key(Key::Digit(1))] });
    }
    Some(stages)
}

// ---------------------------------------------------------------- screens

/// All whitespace gone: the box wraps long lines wherever the width says.
fn squash(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// The box as the screen shows it: its tab line (or lone chip) and what
/// follows it, from the last such line up.
struct BoxView<'a> {
    chips: &'a str,
    /// The heading under the tabs: the current question, or "Review your
    /// answers", squashed.
    heading: String,
    rest: Vec<&'a str>,
}

fn is_chips(l: &str) -> bool {
    let t = l.trim();
    (t.starts_with('←') && t.ends_with('→')) || ((t.starts_with('☐') || t.starts_with('☒')) && !t.contains('?'))
}

fn view(screen: &str) -> Option<BoxView<'_>> {
    let lines: Vec<&str> = screen.lines().collect();
    let at = lines.iter().rposition(|l| is_chips(l))?;
    let after = &lines[at + 1..];
    let start = after.iter().position(|l| !l.trim().is_empty())?;
    let end = after[start..].iter().position(|l| l.trim().is_empty()).map_or(after.len(), |e| start + e);
    let heading = squash(&after[start..end].join(" "));
    // The box ends with its key hint; nothing typed may follow it there.
    if !after.iter().any(|l| l.contains("Esc to cancel")) && !after.iter().any(|l| l.contains("Submit answers")) {
        return None;
    }
    Some(BoxView { chips: lines[at], heading, rest: after[end..].to_vec() })
}

/// The screen shows the box at `expect`.
pub fn shows(screen: &str, qs: &[AgentQuestion], expect: Expect) -> bool {
    let Some(v) = view(screen) else { return false };
    match expect {
        Expect::Question(i) => qs.get(i).is_some_and(|q| !q.question.trim().is_empty() && v.heading == squash(&q.question)),
        Expect::Review => v.heading == "Reviewyouranswers" && v.rest.iter().any(|l| l.contains("Submit answers")),
    }
}

/// The box is up, waiting at the first question with nothing picked (no
/// ☒ tab, the cursor on row 1): the state [`plan`]'s keys start from.
pub fn untouched(screen: &str, qs: &[AgentQuestion]) -> bool {
    let Some(v) = view(screen) else { return false };
    shows(screen, qs, Expect::Question(0))
        && !v.chips.contains('☒')
        && qs.iter().filter(|q| !q.header.trim().is_empty()).all(|q| squash(v.chips).contains(&format!("☐{}", squash(&q.header))))
        && v.rest.iter().any(|l| l.trim_start().starts_with("❯ 1."))
}

/// The box asking `qs` is on screen (at any question or the review).
pub fn box_visible(screen: &str, qs: &[AgentQuestion]) -> bool {
    shows(screen, qs, Expect::Review) || (0..qs.len()).any(|i| shows(screen, qs, Expect::Question(i)))
}

/// What landed (PostToolUse's `tool_input.answers`) is what the phone sent:
/// the same options per question, in any order.
pub fn same_answers(answers: &[(String, String)], landed: &Value) -> bool {
    let set = |s: &str| {
        let mut v: Vec<String> = s.split(", ").map(|p| one_line(p).to_lowercase()).filter(|p| !p.is_empty()).collect();
        v.sort();
        v
    };
    answers.iter().all(|(q, a)| landed[q].as_str().is_some_and(|l| set(l) == set(a)))
}

// ----------------------------------------------------------------- driver

/// A terminal Mira types into (a fake in tests).
pub trait Driver: Send + Sync + 'static {
    fn name(&self) -> &'static str;
    fn send(&self, act: &Act) -> Result<(), String>;
    fn screen(&self) -> Result<String, String>;
}

/// The real one: the terminal's own CLI.
pub struct Term {
    pub target: Target,
    pub prog: PathBuf,
}

impl Term {
    pub fn of(found: &Found) -> Option<Term> {
        Some(Term { target: found.target.clone()?, prog: found.prog.clone()? })
    }
}

/// How long one CLI call may take (kitten and tmux answer in milliseconds).
const CMD_WAIT: Duration = Duration::from_secs(3);

impl Driver for Term {
    fn name(&self) -> &'static str {
        self.target.kind()
    }
    fn send(&self, act: &Act) -> Result<(), String> {
        run(&self.prog, &send_cmd(&self.target, act)).map(|_| ())
    }
    fn screen(&self) -> Result<String, String> {
        run(&self.prog, &read_cmd(&self.target))
    }
}

/// Runs `cmd` (no shell), returns its stdout; an error on a failure exit
/// or after [`CMD_WAIT`].
fn run(prog: &Path, cmd: &Cmd) -> Result<String, String> {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    let mut c = Command::new(prog);
    c.args(&cmd.args).stdin(if cmd.stdin.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in &cmd.env {
        c.env(k, v);
    }
    let mut child = c.spawn().map_err(|e| format!("{}: {e}", prog.display()))?;
    if let (Some(text), Some(mut i)) = (&cmd.stdin, child.stdin.take()) {
        let _ = i.write_all(text.as_bytes());
    }
    let mut out = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = out.as_mut() {
            let _ = o.read_to_string(&mut s);
        }
        s
    });
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() < CMD_WAIT => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{} timed out", prog.display()));
            }
        }
    };
    let text = reader.join().unwrap_or_default();
    if status.success() {
        Ok(text)
    } else {
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            let _ = e.read_to_string(&mut err);
        }
        Err(format!("{} failed: {}", prog.display(), err.trim()))
    }
}

// ----------------------------------------------------------------- mirror

/// The flow's timing (shorter in tests).
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// Between two keys: the box handles each before the next.
    pub key: Duration,
    /// How long a stage may take to show up after the last one's keys.
    pub expect: Duration,
    /// How often the screen is read while waiting for something.
    pub poll: Duration,
    /// How long PostToolUse may take after the last key.
    pub confirm: Duration,
    /// How often the box is checked for still being there (Esc).
    pub watch: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Pace {
            key: Duration::from_millis(90),
            expect: Duration::from_millis(2500),
            poll: Duration::from_millis(100),
            confirm: Duration::from_secs(8),
            watch: Duration::from_millis(1500),
        }
    }
}

async fn screen_of(drv: &Arc<dyn Driver>) -> Result<String, String> {
    let d = drv.clone();
    tokio::task::spawn_blocking(move || d.screen()).await.map_err(|e| e.to_string())?
}

async fn send_one(drv: &Arc<dyn Driver>, act: &Act) -> Result<(), String> {
    let (d, a) = (drv.clone(), act.clone());
    tokio::task::spawn_blocking(move || d.send(&a)).await.map_err(|e| e.to_string())?
}

/// Why typing didn't happen (or didn't finish).
#[derive(Debug, PartialEq, Eq)]
pub enum NotTyped {
    /// Nothing was sent: the box wasn't (provably) waiting.
    Before(String),
    /// Some keys went out, then the box didn't follow.
    Midway(String),
    /// All sent, but PostToolUse didn't confirm (or showed other answers).
    Unconfirmed(String),
}

/// Types `answers` into the box asking `qs` (AskUserQuestion call
/// `tool_use_id`), checking the screen before every stage.
pub async fn type_answers(
    asks: &Asks,
    drv: &Arc<dyn Driver>,
    tool_use_id: &str,
    qs: &[AgentQuestion],
    answers: &[(String, String)],
    pace: Pace,
) -> Result<(), NotTyped> {
    let stages = plan(qs, answers).ok_or_else(|| NotTyped::Before("an answer the box can't take".into()))?;
    if asks.tool_done(tool_use_id).is_some() {
        return Err(NotTyped::Before("answered in the terminal already".into()));
    }
    let s = screen_of(drv).await.map_err(|e| NotTyped::Before(format!("can't read the terminal: {e}")))?;
    if !untouched(&s, qs) {
        return Err(NotTyped::Before("the box isn't waiting at its first question".into()));
    }
    for (k, st) in stages.iter().enumerate() {
        if k > 0 {
            let until = tokio::time::Instant::now() + pace.expect;
            loop {
                if screen_of(drv).await.is_ok_and(|s| shows(&s, qs, st.expect)) {
                    break;
                }
                if tokio::time::Instant::now() >= until {
                    return Err(NotTyped::Midway(format!("the box didn't move on to {:?}", st.expect)));
                }
                tokio::time::sleep(pace.poll).await;
            }
        }
        // The terminal may have answered meanwhile: then stop at once.
        if asks.tool_done(tool_use_id).is_some() {
            return Err(if k == 0 { NotTyped::Before("answered in the terminal".into()) } else { NotTyped::Midway("answered in the terminal".into()) });
        }
        for a in &st.acts {
            send_one(drv, a).await.map_err(|e| if k == 0 { NotTyped::Before(e.clone()) } else { NotTyped::Midway(e) })?;
            tokio::time::sleep(pace.key).await;
        }
    }
    match asks.wait_tool_done(tool_use_id, pace.confirm).await {
        Some(input) if same_answers(answers, &input["answers"]) => Ok(()),
        Some(input) => Err(NotTyped::Unconfirmed(format!("other answers landed: {}", input["answers"]))),
        None => Err(NotTyped::Unconfirmed("no PostToolUse".into())),
    }
}

/// Waits until the box asking `qs` has gone from the screen after being
/// seen there: two misses in a row, so a redraw in between doesn't count.
/// True: the screen still reads (Esc, or answered); false: it stopped
/// reading (the window or pane closed). Never returns if the box was never
/// seen: then only events end the card.
async fn box_gone(drv: &Arc<dyn Driver>, qs: &[AgentQuestion], pace: Pace) -> bool {
    let (mut seen, mut misses, mut fails) = (false, 0, 0);
    loop {
        tokio::time::sleep(pace.watch).await;
        match screen_of(drv).await {
            Ok(s) if box_visible(&s, qs) => (seen, misses, fails) = (true, 0, 0),
            Ok(_) if seen => {
                (misses, fails) = (misses + 1, 0);
                if misses >= 2 {
                    return true;
                }
            }
            // A few in a row: one may be a slow CLI call.
            Err(_) if seen => {
                fails += 1;
                if fails >= 3 {
                    return false;
                }
            }
            _ => {}
        }
    }
}

/// The card of a "both" question whose box shows in a terminal Mira can
/// type into: up on the phone until it's answered somewhere (no glance),
/// the phone's answer typed into the box. `tool_use_id`: the call's id,
/// which PostToolUse carries.
#[allow(clippy::too_many_arguments)]
pub async fn mirror(
    asks: Arc<Asks>,
    ask: AgentAskMore,
    input: Value,
    pid: Option<u32>,
    tool_use_id: String,
    drv: Arc<dyn Driver>,
    profile: String,
    pace: Pace,
) {
    let qs = ask.ask.questions.clone();
    let (ticket, rx) = asks.open_mirror(ask.clone(), input, pid, &tool_use_id, drv.name());
    let got = tokio::select! {
        w = asks.wait_on(&ticket, rx) => w,
        reads = box_gone(&drv, &qs, pace) => {
            // Gone without PostToolUse: Esc (or "Chat about this"), or the
            // window closed with it.
            if asks.tool_done(&tool_use_id).is_none() {
                if reads { asks.settle(&ticket.id, "terminal", "Declined") } else { asks.settle(&ticket.id, "gone", "") };
            }
            Waited::Gone
        }
    };
    match got {
        Waited::Answer(AgentAnswer::Answers(a)) => match type_answers(&asks, &drv, &tool_use_id, &qs, &a, pace).await {
            Ok(()) => asks.notice(&ask, &profile, "Sent to the terminal"),
            Err(NotTyped::Unconfirmed(why)) => {
                tracing::warn!(%why, "phone answer typed, not confirmed");
                asks.notice(&ask, &profile, "Sent to the terminal: check it there");
            }
            Err(NotTyped::Before(why) | NotTyped::Midway(why)) => {
                tracing::info!(%why, "phone answer not typed into the terminal");
                // Other phones: back in the terminal, nothing decided here.
                asks.set_end(&ticket.id, "handoff", "");
                asks.notice(&ask, &profile, "Answer it in the terminal");
            }
        },
        // Skipped on the phone: the box's own "skip" is Esc (Claude hears
        // that the user declined). Only into a box still waiting as asked.
        Waited::Answer(AgentAnswer::Deny | AgentAnswer::DenyWith(_)) => {
            let ok = asks.tool_done(&tool_use_id).is_none() && screen_of(&drv).await.is_ok_and(|s| box_visible(&s, &qs));
            if ok && send_one(&drv, &Act::Key(Key::Escape)).await.is_ok() {
                asks.notice(&ask, &profile, "Declined in the terminal");
            } else {
                asks.set_end(&ticket.id, "handoff", "");
                asks.notice(&ask, &profile, "Answer it in the terminal");
            }
        }
        // Open on PC, the cap, the session moving on: the box stays.
        _ => {}
    }
    drop(ticket);
}

// ------------------------------------------------------------------ kitty

/// kitty.conf: $KITTY_CONFIG_DIRECTORY, else $XDG_CONFIG_HOME/kitty, else
/// ~/.config/kitty (kitty's own order, minus the system-wide one).
pub fn kitty_conf() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("KITTY_CONFIG_DIRECTORY").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d).join("kitty.conf"));
    }
    if let Some(d) = std::env::var_os("XDG_CONFIG_HOME").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d).join("kitty/kitty.conf"));
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/kitty/kitty.conf"))
}

/// `allow_remote_control` and `listen_on` as kitty.conf sets them (the
/// last line wins, as in kitty; `include`d files aren't followed).
pub fn kitty_settings(conf: &str) -> (Option<String>, Option<String>) {
    let (mut allow, mut listen) = (None, None);
    for l in conf.lines() {
        let l = l.trim();
        if l.starts_with('#') {
            continue;
        }
        let (k, v) = l.split_once(char::is_whitespace).map_or((l, ""), |(k, v)| (k, v.trim()));
        match k {
            "allow_remote_control" => allow = Some(v.to_string()),
            "listen_on" => listen = Some(v.to_string()),
            _ => {}
        }
    }
    (allow, listen)
}

/// Remote control on in a way Mira can use (`password` needs one, which
/// Mira doesn't send).
pub fn kitty_allows(v: &str) -> bool {
    matches!(v.trim().to_ascii_lowercase().as_str(), "yes" | "y" | "true" | "socket-only" | "socket")
}

/// The socket each kitty process listens on: `{kitty_pid}` is filled in by
/// kitty, so every instance has its own (and windows learn it from
/// KITTY_LISTEN_ON). Abstract on Linux: no file left behind.
pub fn kitty_listen() -> &'static str {
    if cfg!(target_os = "linux") { "unix:@mira-kitty-{kitty_pid}" } else { "unix:/tmp/mira-kitty-{kitty_pid}" }
}

/// kitty.conf with the lines remote control needs appended where missing,
/// and those lines. An explicit `allow_remote_control no` (or `password`)
/// is the user's choice: an error, nothing changed.
pub fn kitty_enable(conf: &str) -> Result<(String, Vec<String>), String> {
    let (allow, listen) = kitty_settings(conf);
    if let Some(a) = &allow
        && !kitty_allows(a)
    {
        return Err(format!("kitty.conf has \"allow_remote_control {a}\": Mira leaves that to you (it needs socket-only or yes)"));
    }
    let mut add = Vec::new();
    if allow.is_none() {
        add.push("allow_remote_control socket-only".to_string());
    }
    if listen.as_deref().is_none_or(|l| l.trim().is_empty() || l.trim() == "none") {
        add.push(format!("listen_on {}", kitty_listen()));
    }
    if add.is_empty() {
        return Ok((conf.to_string(), add));
    }
    let mut out = conf.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("\n# Added by Mira: lets it type phone answers into Claude Code's question box\n# (only into the window that asked, over this socket).\n");
    for l in &add {
        out.push_str(l);
        out.push('\n');
    }
    Ok((out, add))
}

/// Applies [`kitty_enable`] to `path`, backing it up first
/// (kitty.conf.mira-backup). Returns the lines added.
pub fn kitty_enable_at(path: &Path) -> Result<Vec<String>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let (out, added) = kitty_enable(&text)?;
    if added.is_empty() {
        return Ok(added);
    }
    if path.exists() {
        let backup = path.with_file_name("kitty.conf.mira-backup");
        std::fs::copy(path, &backup).map_err(|e| format!("{}: {e}", backup.display()))?;
    } else if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    std::fs::write(path, out).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(added)
}

/// For the admin panel: each terminal type and whether Mira can drive it.
pub fn kinds() -> Value {
    let conf = kitty_conf();
    let text = conf.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let (allow, listen) = kitty_settings(&text);
    let kitty_found = which("kitten").or_else(|| which("kitty")).is_some();
    let rc = allow.as_deref().is_some_and(kitty_allows);
    let listens = listen.as_deref().is_some_and(|l| !l.trim().is_empty() && l.trim() != "none");
    let kitty_note = match (kitty_found, rc, listens) {
        (false, _, _) => "kitty not found".to_string(),
        (true, true, true) => "remote control on in kitty.conf (windows opened before that need reopening)".into(),
        (true, false, _) if allow.is_some() => format!("remote control set to \"{}\" in kitty.conf", allow.clone().unwrap_or_default()),
        _ => "remote control off: \"Enable kitty remote control\" turns it on".into(),
    };
    let tmux = which("tmux").is_some();
    let wez = which("wezterm").is_some();
    json!([
        { "kind": "kitty", "found": kitty_found, "ready": kitty_found && rc && listens, "can_enable": kitty_found && !(rc && listens) && allow.as_deref().is_none_or(kitty_allows),
          "config": conf.map(|p| p.display().to_string()), "note": kitty_note },
        { "kind": "tmux", "found": tmux, "ready": tmux, "note": if tmux { "types into the pane that asked" } else { "tmux not found" } },
        { "kind": "wezterm", "found": wez, "ready": wez, "note": if wez { "types into the pane that asked" } else { "wezterm not found" } },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use mira_proto::AgentOption;
    use std::sync::Mutex;

    fn q(text: &str, header: &str, multi: bool, opts: &[&str]) -> AgentQuestion {
        AgentQuestion {
            question: text.into(),
            header: header.into(),
            multi,
            options: opts.iter().map(|l| AgentOption { label: l.to_string(), description: format!("{l} it is") }).collect(),
        }
    }

    fn three() -> Vec<AgentQuestion> {
        vec![
            q("Which color do you like?", "Color", false, &["Red", "Green", "Blue"]),
            q("Which fruits do you eat?", "Fruits", true, &["Apple", "Banana", "Cherry"]),
            q("What pet do you want?", "Pet", false, &["Cat", "Dog"]),
        ]
    }

    fn pairs(p: &[(&str, &str)]) -> Vec<(String, String)> {
        p.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn finds_the_terminal() {
        let have = |p: &str| Some(PathBuf::from(format!("/usr/bin/{p}")));
        let none = |_: &str| None;
        let f = detect(&json!({ "TMUX": "/tmp/tmux-1000/default,123,0", "TMUX_PANE": "%3", "KITTY_WINDOW_ID": "1" }), have);
        assert_eq!(f.target, Some(Target::Tmux { socket: "/tmp/tmux-1000/default".into(), pane: "%3".into() }), "tmux wins over the outer kitty");
        assert_eq!((f.label(), f.prog), ("tmux".into(), Some(PathBuf::from("/usr/bin/tmux"))));
        // tmux without tmux, or without a pane: not the outer kitty either.
        let f = detect(&json!({ "TMUX": "/tmp/t,1,0", "TMUX_PANE": "%1", "KITTY_WINDOW_ID": "1", "KITTY_LISTEN_ON": "unix:@k" }), none);
        assert_eq!((f.kind, f.target.clone(), f.label()), ("tmux", None, "phone first: tmux not found".into()));
        assert_eq!(detect(&json!({ "TMUX": "/tmp/t,1,0" }), have).note, "tmux pane unknown");
        let f = detect(&json!({ "KITTY_WINDOW_ID": "7", "KITTY_LISTEN_ON": "unix:@mira-kitty-42" }), have);
        assert_eq!(f.target, Some(Target::Kitty { to: "unix:@mira-kitty-42".into(), window: "7".into() }));
        assert_eq!(f.prog, Some(PathBuf::from("/usr/bin/kitten")));
        let f = detect(&json!({ "KITTY_WINDOW_ID": "7" }), have);
        assert_eq!((f.target.clone(), f.label()), (None, "phone first: kitty remote control off".into()));
        let f = detect(&json!({ "WEZTERM_PANE": "4", "WEZTERM_UNIX_SOCKET": "/run/w" }), have);
        assert_eq!(f.target, Some(Target::WezTerm { pane: "4".into(), socket: "/run/w".into() }));
        let f = detect(&json!({}), have);
        assert_eq!((f.kind, f.label()), ("", "phone first".into()));
    }

    #[test]
    fn keys_per_terminal() {
        let tmux = Target::Tmux { socket: "/tmp/s".into(), pane: "%3".into() };
        let a = |t: &Target, act: Act| send_cmd(t, &act).args;
        assert_eq!(a(&tmux, Act::Key(Key::Digit(2))), ["-S", "/tmp/s", "send-keys", "-t", "%3", "-l", "--", "2"]);
        assert_eq!(a(&tmux, Act::Key(Key::Down)), ["-S", "/tmp/s", "send-keys", "-t", "%3", "Down"]);
        assert_eq!(a(&tmux, Act::Key(Key::Enter)).last().unwrap(), "Enter");
        assert_eq!(a(&tmux, Act::Key(Key::Escape)).last().unwrap(), "Escape");
        assert_eq!(a(&tmux, Act::Key(Key::Right)).last().unwrap(), "Right");
        // Text is literal: a word like "Enter" or a leading dash stays text.
        assert_eq!(a(&tmux, Act::Text("-Enter".into())), ["-S", "/tmp/s", "send-keys", "-t", "%3", "-l", "--", "-Enter"]);
        assert_eq!(read_cmd(&tmux).args, ["-S", "/tmp/s", "capture-pane", "-p", "-J", "-t", "%3"]);

        let kitty = Target::Kitty { to: "unix:@k".into(), window: "7".into() };
        assert_eq!(a(&kitty, Act::Key(Key::Digit(3))), ["@", "--to", "unix:@k", "send-key", "--match", "id:7", "3"]);
        assert_eq!(a(&kitty, Act::Key(Key::Down)).last().unwrap(), "down");
        assert_eq!(a(&kitty, Act::Key(Key::Escape)).last().unwrap(), "escape");
        let t = send_cmd(&kitty, &Act::Text("C:\\temp \\x1b".into()));
        assert_eq!(t.args, ["@", "--to", "unix:@k", "send-text", "--match", "id:7", "--stdin"]);
        assert_eq!(t.stdin.as_deref(), Some("C:\\temp \\x1b"), "on stdin, so no escapes are interpreted");
        assert_eq!(read_cmd(&kitty).args, ["@", "--to", "unix:@k", "get-text", "--match", "id:7"]);

        let wez = Target::WezTerm { pane: "4".into(), socket: "/run/w".into() };
        let c = send_cmd(&wez, &Act::Key(Key::Down));
        assert_eq!(c.args, ["cli", "send-text", "--pane-id", "4", "--no-paste", "--", "\x1b[B"]);
        assert_eq!(c.env, [("WEZTERM_UNIX_SOCKET".to_string(), "/run/w".to_string())]);
        assert_eq!(a(&wez, Act::Key(Key::Enter)).last().unwrap(), "\r");
        assert_eq!(a(&wez, Act::Key(Key::Escape)).last().unwrap(), "\x1b");
        assert_eq!(a(&wez, Act::Text("hi".into())).last().unwrap(), "hi");
        assert_eq!(read_cmd(&wez).args, ["cli", "get-text", "--pane-id", "4"]);
        assert!(read_cmd(&Target::WezTerm { pane: "4".into(), socket: String::new() }).env.is_empty());
    }

    #[test]
    fn answers_become_picks_and_text() {
        let qs = three();
        assert_eq!(split_answer(&qs[0], "Green"), (vec![1], String::new()));
        assert_eq!(split_answer(&qs[0], "Purple, really"), (vec![], "Purple, really".into()));
        assert_eq!(split_answer(&qs[1], "Apple, Cherry"), (vec![0, 2], String::new()));
        assert_eq!(split_answer(&qs[1], "Cherry, Kiwi, Lime"), (vec![2], "Kiwi, Lime".into()));
        // A label with a comma in it is still one pick.
        let odd = q("Which?", "W", true, &["Salt, pepper", "Oil"]);
        assert_eq!(split_answer(&odd, "Salt, pepper, Oil"), (vec![0, 1], String::new()));
    }

    #[test]
    fn the_learned_key_sequence() {
        use Act::{Key as K, Text};
        let qs = three();
        let p = plan(&qs, &pairs(&[("Which color do you like?", "Green"), ("Which fruits do you eat?", "Apple, Cherry"), ("What pet do you want?", "A parrot")])).unwrap();
        assert_eq!(p[0], Stage { expect: Expect::Question(0), acts: vec![K(Key::Digit(2))] });
        assert_eq!(
            p[1].acts,
            [K(Key::Digit(1)), K(Key::Digit(3)), K(Key::Down), K(Key::Down), K(Key::Down), K(Key::Down), K(Key::Enter)],
            "toggles, then down past Type something to Next"
        );
        assert_eq!(p[2].acts, [K(Key::Digit(3)), Text("A parrot".into()), K(Key::Enter)], "Type something is options + 1");
        assert_eq!(p[3], Stage { expect: Expect::Review, acts: vec![K(Key::Digit(1))] });
        // Multi with typed words: down to the text row, type, down to Next.
        let p = plan(&qs, &pairs(&[("Which fruits do you eat?", "Banana, Kiwi\nnow")])).unwrap();
        assert_eq!(p[0].acts, [K(Key::Right)], "unanswered: on to the next tab");
        assert_eq!(p[1].acts, [K(Key::Digit(2)), K(Key::Down), K(Key::Down), K(Key::Down), Text("Kiwi now".into()), K(Key::Down), K(Key::Enter)]);
        // One single-choice question: its digit submits, no review.
        let one = [q("Which size?", "Size", false, &["Small", "Large"])];
        assert_eq!(plan(&one, &pairs(&[("Which size?", "Large")])).unwrap(), [Stage { expect: Expect::Question(0), acts: vec![K(Key::Digit(2))] }]);
        // One multi-choice question has a review.
        let one = [q("Which snacks?", "Snacks", true, &["Chips", "Nuts"])];
        assert_eq!(plan(&one, &pairs(&[("Which snacks?", "Nuts")])).unwrap().last().unwrap().expect, Expect::Review);
        let many = [q("Too many?", "N", false, &["1", "2", "3", "4", "5", "6", "7", "8", "9"])];
        assert_eq!(plan(&many, &pairs(&[("Too many?", "1")])), None, "no digit for Type something");
    }

    /// Claude Code's box as the terminal draws it (from the sandbox
    /// captures, trimmed).
    const BOX: &str = "\
❯ Ask me: Which fruits do you eat? and What pet do you want?
────────────────────────────────────────
←  ☐ Color  ☐ Fruits  ☐ Pet  ✔ Submit  →

Which color do you like?

❯ 1. Red
     Warm, bold red
  2. Green
     Cool, natural green
  3. Blue
     Calm, classic blue
  4. Type something.
────────────────────────────────────────
  5. Chat about this

Enter to select · Tab/Arrow keys to navigate · Esc to cancel
";

    #[test]
    fn the_screen_says_whether_it_waits() {
        let qs = three();
        assert!(untouched(BOX, &qs));
        assert!(shows(BOX, &qs, Expect::Question(0)));
        assert!(!shows(BOX, &qs, Expect::Question(1)), "the prompt line mentioning it doesn't count");
        assert!(box_visible(BOX, &qs));
        // Something picked already, or the cursor moved: not untouched.
        assert!(!untouched(&BOX.replace("☐ Color", "☒ Color"), &qs));
        assert!(!untouched(&BOX.replace("❯ 1. Red", "  1. Red").replace("  2. Green", "❯ 2. Green"), &qs));
        // Another ask's box, or no box (answered: the transcript line).
        let other = vec![q("Which tea?", "Tea", false, &["Green"])];
        assert!(!untouched(BOX, &other) && !box_visible(BOX, &other));
        let after = "● Answered Claude's questions:\n  ⎿  · Which color do you like? → Green\n──\n❯ \n──\n  ⏵⏵ auto mode on";
        assert!(!box_visible(after, &qs) && !untouched(after, &qs));
        // Wrapped differently in a narrow window: still the same question.
        let narrow = BOX.replace("Which color do you like?", "Which color do\nyou like?");
        assert!(untouched(&narrow, &qs));
        let review = "←  ☒ Color  ☒ Fruits  ☒ Pet  ✔ Submit  →\n\nReview your answers\n\n ● Which color do you like?\n   → Green\n\n❯ 1. Submit answers\n  2. Cancel\n";
        assert!(shows(review, &qs, Expect::Review) && box_visible(review, &qs) && !untouched(review, &qs));
        // A lone question's chip.
        let one = vec![q("Which size?", "Size", false, &["Small", "Large"])];
        let single = " ☐ Size\n\nWhich size?\n\n❯ 1. Small\n  2. Large\n  3. Type something.\n\nEnter to select · ↑/↓ to navigate · Esc to cancel\n";
        assert!(untouched(single, &one));
    }

    #[test]
    fn landed_answers_compare_as_sets() {
        let sent = pairs(&[("Which fruits do you eat?", "Apple, Cherry"), ("What pet do you want?", "A parrot")]);
        assert!(same_answers(&sent, &json!({ "Which fruits do you eat?": "Cherry, Apple", "What pet do you want?": "A parrot" })));
        assert!(!same_answers(&sent, &json!({ "Which fruits do you eat?": "Cherry", "What pet do you want?": "A parrot" })));
        assert!(!same_answers(&sent, &json!({})));
    }

    #[test]
    fn kitty_conf_gets_what_is_missing() {
        let (out, added) = kitty_enable("font_size 12\n").unwrap();
        assert_eq!(added, ["allow_remote_control socket-only".to_string(), format!("listen_on {}", kitty_listen())]);
        assert!(out.starts_with("font_size 12\n\n# Added by Mira"));
        assert_eq!(kitty_settings(&out), (Some("socket-only".into()), Some(kitty_listen().into())));
        // Done already: nothing again.
        assert_eq!(kitty_enable(&out).unwrap(), (out.clone(), vec![]));
        // Only the missing line; a commented one doesn't count.
        let (_, added) = kitty_enable("allow_remote_control yes\n# listen_on unix:/tmp/x\n").unwrap();
        assert_eq!(added, [format!("listen_on {}", kitty_listen())]);
        let (_, added) = kitty_enable("listen_on unix:/tmp/k\n").unwrap();
        assert_eq!(added, ["allow_remote_control socket-only"]);
        // The user's explicit "no" stays.
        assert!(kitty_enable("allow_remote_control no\n").is_err());
        assert!(kitty_enable("allow_remote_control password\n").is_err());
        let dir = std::env::temp_dir().join(format!("mira-kitty-{}", std::process::id()));
        let path = dir.join("kitty.conf");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "font_size 12").unwrap();
        assert_eq!(kitty_enable_at(&path).unwrap().len(), 2);
        assert_eq!(std::fs::read_to_string(dir.join("kitty.conf.mira-backup")).unwrap(), "font_size 12", "backed up first");
        assert!(kitty_enable_at(&path).unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // ----------------------------------------------- the box, simulated

    /// Claude Code's question box as learned (see the module docs): keys
    /// in, screen out, and what it submits.
    struct Sim {
        qs: Vec<AgentQuestion>,
        tab: usize,
        cursor: usize,
        typing: bool,
        picks: Vec<Vec<usize>>,
        text: Vec<String>,
        done: Option<Value>,
        declined: bool,
    }

    impl Sim {
        fn new(qs: Vec<AgentQuestion>) -> Self {
            let n = qs.len();
            Sim { qs, tab: 0, cursor: 0, typing: false, picks: vec![vec![]; n], text: vec![String::new(); n], done: None, declined: false }
        }
        fn review(&self) -> bool {
            !(self.qs.len() == 1 && !self.qs[0].multi)
        }
        fn next(&mut self) {
            self.tab += 1;
            (self.cursor, self.typing) = (0, false);
            if self.tab >= self.qs.len() && !self.review() {
                self.submit();
            }
        }
        fn submit(&mut self) {
            let mut a = serde_json::Map::new();
            for (i, q) in self.qs.iter().enumerate() {
                let mut parts: Vec<String> = self.picks[i].iter().map(|&j| q.options[j].label.clone()).collect();
                if !self.text[i].is_empty() {
                    parts.push(self.text[i].clone());
                }
                if !parts.is_empty() {
                    a.insert(q.question.clone(), parts.join(", ").into());
                }
            }
            self.done = Some(Value::Object(a));
        }
        fn key(&mut self, k: &Act) {
            if self.done.is_some() || self.declined {
                return;
            }
            let n = self.qs.len();
            if self.tab >= n {
                if *k == Act::Key(Key::Digit(1)) {
                    self.submit();
                }
                return;
            }
            let m = self.qs[self.tab].options.len();
            let multi = self.qs[self.tab].multi;
            match k {
                Act::Key(Key::Escape) => self.declined = true,
                Act::Text(t) if self.typing || (multi && self.cursor == m) => {
                    self.text[self.tab].push_str(t);
                }
                Act::Text(_) => {}
                Act::Key(Key::Digit(d)) if self.typing => self.text[self.tab].push_str(&d.to_string()),
                Act::Key(Key::Digit(d)) => {
                    let j = *d as usize - 1;
                    if !multi && j < m {
                        self.picks[self.tab] = vec![j];
                        self.next();
                    } else if !multi && j == m {
                        (self.cursor, self.typing) = (m, true);
                    } else if multi && j < m {
                        let p = &mut self.picks[self.tab];
                        if let Some(at) = p.iter().position(|x| *x == j) {
                            p.remove(at);
                        } else {
                            p.push(j);
                        }
                    }
                }
                Act::Key(Key::Down) => self.cursor = (self.cursor + 1).min(if multi { m + 1 } else { m }),
                Act::Key(Key::Right) => self.next(),
                // Confirms typed words (single), or Next / Submit (multi).
                Act::Key(Key::Enter) if (!multi && self.typing) || (multi && self.cursor == m + 1) => self.next(),
                Act::Key(Key::Enter) => {}
            }
        }
        fn render(&self) -> String {
            if self.done.is_some() || self.declined {
                return "● Answered\n❯ \n".into();
            }
            let n = self.qs.len();
            let chip = |i: usize| format!("{} {}", if self.picks[i].is_empty() && self.text[i].is_empty() { '☐' } else { '☒' }, self.qs[i].header);
            let mut s = String::from("❯ the prompt\n──\n");
            s += &if self.review() { format!("←  {}  ✔ Submit  →\n\n", (0..n).map(chip).collect::<Vec<_>>().join("  ")) } else { format!(" {}\n\n", chip(0)) };
            if self.tab >= n {
                return s + "Review your answers\n\n❯ 1. Submit answers\n  2. Cancel\n";
            }
            let q = &self.qs[self.tab];
            s += &format!("{}\n\n", q.question);
            for (j, o) in q.options.iter().enumerate() {
                let mark = if j == self.cursor { '❯' } else { ' ' };
                s += &format!("{mark} {}. {}\n", j + 1, o.label);
            }
            s += &format!("  {}. Type something.\n\nEnter to select · Tab/Arrow keys to navigate · Esc to cancel\n", q.options.len() + 1);
            s
        }
    }

    /// The fake terminal: a simulated box, and when it submits, Claude
    /// Code's PostToolUse reaching the daemon.
    struct Fake {
        sim: Mutex<Sim>,
        asks: Arc<Asks>,
        sent: Mutex<Vec<Act>>,
        readable: bool,
        closed: std::sync::atomic::AtomicBool,
    }

    impl Driver for Fake {
        fn name(&self) -> &'static str {
            "tmux"
        }
        fn send(&self, act: &Act) -> Result<(), String> {
            self.sent.lock().unwrap().push(act.clone());
            let mut s = self.sim.lock().unwrap();
            let was = s.done.is_some();
            s.key(act);
            if !was && let Some(a) = s.done.clone() {
                self.asks.on_event(&json!({ "session_id": "s1", "hook_event_name": "PostToolUse", "tool_name": "AskUserQuestion",
                    "tool_use_id": "toolu_1", "tool_input": { "questions": [], "answers": a } }));
            }
            Ok(())
        }
        fn screen(&self) -> Result<String, String> {
            if !self.readable || self.closed.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("no".into());
            }
            Ok(self.sim.lock().unwrap().render())
        }
    }

    fn quick() -> Pace {
        Pace { key: Duration::ZERO, expect: Duration::from_millis(300), poll: Duration::from_millis(5), confirm: Duration::from_millis(300), watch: Duration::from_millis(20) }
    }

    fn hook_input(qs: &[AgentQuestion]) -> Value {
        json!({ "session_id": "s1", "cwd": "/p", "hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion", "tool_use_id": "toolu_1",
            "tool_input": { "questions": qs.iter().map(|q| json!({ "question": q.question, "header": q.header, "multiSelect": q.multi,
                "options": q.options.iter().map(|o| json!({ "label": o.label, "description": o.description })).collect::<Vec<_>>() })).collect::<Vec<_>>() } })
    }

    struct Run {
        asks: Arc<Asks>,
        fake: Arc<Fake>,
        task: tokio::task::JoinHandle<()>,
        _phone: crate::asks::PhoneLink,
    }

    fn start(qs: Vec<AgentQuestion>, readable: bool) -> Run {
        let asks = Arc::new(Asks::default());
        let phone = crate::asks::PhoneLink::new(asks.clone());
        let fake = Arc::new(Fake { sim: Mutex::new(Sim::new(qs.clone())), asks: asks.clone(), sent: Mutex::new(vec![]), readable, closed: Default::default() });
        let v = hook_input(&qs);
        let ask = crate::asks::ask_of(&v, 1).unwrap();
        let drv: Arc<dyn Driver> = fake.clone();
        let task = tokio::spawn(mirror(asks.clone(), ask, v["tool_input"].clone(), None, "toolu_1".into(), drv, "sol".into(), quick()));
        Run { asks, fake, task, _phone: phone }
    }

    async fn card(asks: &Asks) -> String {
        for _ in 0..200 {
            if let Some(a) = asks.list.borrow().asks.first() {
                return a.ask.id.clone();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no card");
    }

    fn notices(asks: &Asks) -> Vec<String> {
        asks.list.borrow().notices.iter().map(|n| n.text.clone()).collect()
    }

    fn ended(asks: &Asks) -> Vec<(String, String)> {
        asks.list.borrow().ended.iter().map(|e| (e.how.clone(), e.result.clone())).collect()
    }

    /// The phone answers first: its answers are typed into the box, which
    /// submits exactly them; the phone hears "Sent to the terminal".
    #[tokio::test]
    async fn the_phone_answer_is_typed_into_the_box() {
        let r = start(three(), true);
        let id = card(&r.asks).await;
        // Mirror mode: no glance, the status line names the terminal.
        assert!(matches!(r.asks.live("s1", ""), Some(crate::asks::Live::Waiting { both: true, armed: true, ref drive, .. }) if drive == "tmux"));
        let a = pairs(&[("Which color do you like?", "Blue"), ("Which fruits do you eat?", "Banana, Kiwi"), ("What pet do you want?", "A parrot")]);
        assert!(r.asks.answer(&id, AgentAnswer::Answers(a)));
        r.task.await.unwrap();
        let landed = r.fake.sim.lock().unwrap().done.clone().unwrap();
        assert_eq!(landed, json!({ "Which color do you like?": "Blue", "Which fruits do you eat?": "Banana, Kiwi", "What pet do you want?": "A parrot" }));
        assert_eq!(notices(&r.asks), ["Sent to the terminal"]);
        assert!(r.asks.list.borrow().asks.is_empty());
        assert_eq!(ended(&r.asks), [("answered".to_string(), "Answered".to_string())]);
    }

    /// The terminal answers first: PostToolUse folds the card ("Answered
    /// in the terminal"), and nothing is typed.
    #[tokio::test]
    async fn the_terminal_answer_folds_the_card() {
        let r = start(three(), true);
        card(&r.asks).await;
        r.asks.on_event(&json!({ "session_id": "s1", "hook_event_name": "PostToolUse", "tool_name": "AskUserQuestion", "tool_use_id": "toolu_1",
            "tool_input": { "questions": [], "answers": { "Which color do you like?": "Red" } } }));
        r.task.await.unwrap();
        assert_eq!(ended(&r.asks), [("terminal".to_string(), "Answered".to_string())]);
        assert!(r.fake.sent.lock().unwrap().is_empty());
    }

    /// Esc in the terminal (no event at all): the box leaves the screen and
    /// the card folds as declined.
    #[tokio::test]
    async fn esc_in_the_terminal_folds_the_card() {
        let r = start(three(), true);
        card(&r.asks).await;
        tokio::time::sleep(Duration::from_millis(60)).await; // seen on screen
        r.fake.sim.lock().unwrap().declined = true;
        tokio::time::timeout(Duration::from_secs(2), r.task).await.unwrap().unwrap();
        assert_eq!(ended(&r.asks), [("terminal".to_string(), "Declined".to_string())]);
    }

    /// The window closes with the box (the screen stops reading): the card
    /// goes too, rather than waiting out its cap.
    #[tokio::test]
    async fn a_closed_window_ends_the_card() {
        let r = start(three(), true);
        card(&r.asks).await;
        tokio::time::sleep(Duration::from_millis(60)).await;
        // The screen stops reading, as for a closed pane.
        r.fake.closed.store(true, std::sync::atomic::Ordering::SeqCst);
        tokio::time::timeout(Duration::from_secs(2), r.task).await.unwrap().unwrap();
        assert_eq!(ended(&r.asks), [("gone".to_string(), String::new())]);
    }

    /// The safety checks: no keys unless the screen shows the box waiting
    /// untouched; the phone hears "Answer it in the terminal".
    #[tokio::test]
    async fn no_keys_unless_the_box_waits() {
        // The user picked something in the terminal already.
        let r = start(three(), true);
        let id = card(&r.asks).await;
        r.fake.sim.lock().unwrap().key(&Act::Key(Key::Digit(1)));
        r.asks.answer(&id, AgentAnswer::Answers(pairs(&[("Which color do you like?", "Blue")])));
        r.task.await.unwrap();
        assert!(r.fake.sent.lock().unwrap().is_empty(), "not a key");
        assert_eq!(notices(&r.asks), ["Answer it in the terminal"]);
        assert_eq!(ended(&r.asks), [("handoff".to_string(), String::new())]);
        // The screen can't be read.
        let r = start(three(), false);
        let id = card(&r.asks).await;
        r.asks.answer(&id, AgentAnswer::Answers(pairs(&[("Which color do you like?", "Blue")])));
        r.task.await.unwrap();
        assert!(r.fake.sent.lock().unwrap().is_empty());
        assert_eq!(notices(&r.asks), ["Answer it in the terminal"]);
        // Answered in the terminal (PostToolUse seen) just as the phone
        // answered: nothing typed.
        let r = start(three(), true);
        let id = card(&r.asks).await;
        r.asks.note_tool_done(&json!({ "tool_use_id": "toolu_1", "tool_input": { "answers": {} } }));
        r.asks.answer(&id, AgentAnswer::Answers(pairs(&[("Which color do you like?", "Blue")])));
        r.task.await.unwrap();
        assert!(r.fake.sent.lock().unwrap().is_empty());
    }

    /// Skip on the phone: Esc into the box (Claude hears it was declined).
    #[tokio::test]
    async fn a_skip_on_the_phone_is_esc() {
        let r = start(three(), true);
        let id = card(&r.asks).await;
        r.asks.answer(&id, AgentAnswer::Deny);
        r.task.await.unwrap();
        assert_eq!(*r.fake.sent.lock().unwrap(), [Act::Key(Key::Escape)]);
        assert!(r.fake.sim.lock().unwrap().declined);
    }

    /// Every learned case through the simulated box: what lands is what
    /// the phone sent.
    #[tokio::test]
    async fn every_kind_of_answer_lands() {
        type Case = (Vec<AgentQuestion>, Vec<(String, String)>);
        let cases: Vec<Case> = vec![
            (vec![q("Which size?", "Size", false, &["Small", "Large"])], pairs(&[("Which size?", "Large")])),
            (vec![q("Which size?", "Size", false, &["Small", "Large"])], pairs(&[("Which size?", "Medium 2")])),
            (vec![q("Which snacks?", "Snacks", true, &["Chips", "Nuts"])], pairs(&[("Which snacks?", "Chips, Nuts")])),
            (vec![q("Which snacks?", "Snacks", true, &["Chips", "Nuts"]), q("Which size?", "Size", false, &["S", "L"])], pairs(&[("Which snacks?", "Olives"), ("Which size?", "L")])),
        ];
        for (qs, a) in cases {
            let r = start(qs, true);
            let id = card(&r.asks).await;
            r.asks.answer(&id, AgentAnswer::Answers(a.clone()));
            r.task.await.unwrap();
            let landed = r.fake.sim.lock().unwrap().done.clone().unwrap();
            assert!(same_answers(&a, &landed), "{a:?} → {landed}");
            assert_eq!(notices(&r.asks), ["Sent to the terminal"]);
        }
    }
}
