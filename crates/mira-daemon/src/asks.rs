//! AI agents asking the user something (Stage A): a permission prompt, a
//! multiple-choice question or plan approval, answered on the phone.
//!
//! Claude Code runs `mirad hook` for its PermissionRequest hook and for
//! PreToolUse on AskUserQuestion / ExitPlanMode. That command forwards the
//! request to `/api/claude-ask` (loopback only), which shows it on every
//! phone and waits for one of them to answer. With no phone, no answer in
//! time, or "Open on PC", it replies `{}` and Claude Code asks in the
//! terminal as usual: nothing is ever allowed without the user saying so.
//!
//! Claude Code runs these hooks *before* it shows its own dialog (the
//! permission prompt as much as the question or plan), so while one waits
//! the terminal only says "Answering on your phone" and can't be answered.
//! Every step therefore gets its own [`STEP`] (two minutes): a permission
//! prompt or a plan once, a question ask once per question and once more
//! for its review, each from when it comes up on the phone (see
//! [`Asks::progress`]). When a question's time runs out, what was answered
//! is kept and the terminal asks only the rest ([`timeout_reply`]).

use mira_proto::{AgentAnswer, AgentAsk, AgentAskMore, AgentEnd, AgentOption, AgentQuestion, AgentScope, AgentStep};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, oneshot, watch};

/// How long each step waits on the phone (a permission prompt, a plan, one
/// question, the review) before the terminal gets it back.
pub const STEP: Duration = Duration::from_secs(120);
/// The longest an ask waits in all, however often the user moves between
/// questions: four questions and the review are 5 × [`STEP`], cut to stay
/// under [`HOOK_TIMEOUT`] (the hook client waits a little longer, and we
/// must answer before Claude Code gives up on the hook).
pub const WAIT: Duration = Duration::from_secs(585);
/// The decide hooks' own timeout in Claude Code's settings (seconds): the
/// worst case above plus a margin, at Claude Code's own default cap.
pub const HOOK_TIMEOUT: u64 = 600;
/// Shown by Claude Code while the decide hook runs (its spinner text), so
/// the blocked terminal says where the question went.
pub const HOOK_STATUS: &str = "📱 Answering on your phone (Mira) — or wait, the terminal asks after 2 min";
/// How long an ended ask's reason stays in the list (a phone that was
/// showing it says what happened).
const ENDED_FOR: u64 = 15;
/// How long the terminal's status line says how the phone answered.
const ANSWERED_FOR: Duration = Duration::from_secs(10);

struct Pending {
    ask: AgentAskMore,
    input: Value,
    pid: Option<u32>,
    tx: Option<oneshot::Sender<AgentAnswer>>,
    /// Questions only: where the user is on the phone.
    step: Option<AgentStep>,
    /// When the current step runs out; `moved` wakes the waiter when a new
    /// step moves it.
    started: tokio::time::Instant,
    deadline: tokio::time::Instant,
    moved: Arc<Notify>,
    /// Why it stops waiting, once known (else the agent went away).
    end: Option<(&'static str, String)>,
}

/// What phones show: the waiting asks, oldest first, how recent ones
/// ended, and how far the question asks got.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Queue {
    pub asks: Vec<AgentAskMore>,
    pub ended: Vec<AgentEnd>,
    pub steps: Vec<AgentStep>,
    /// The Claude Code profile of each waiting ask's session ("default",
    /// "sol"…), sent as [`mira_proto::ServerMsg::AgentProfiles`]: with
    /// several profiles in use, the card must say which one asks.
    pub profiles: BTreeMap<String, String>,
}

/// How [`Asks::wait`] ended.
#[derive(Debug, PartialEq)]
pub enum Waited {
    Answer(AgentAnswer),
    /// The step's time ran out, with the answers given until then (per
    /// question text, in question order).
    Timeout(Vec<(String, String)>),
    /// Cleared (the terminal answered, the session moved on).
    Gone,
}

/// One session's ask as the terminal's status line shows it.
#[derive(Debug, Clone, PartialEq)]
pub enum Live {
    /// Boxed: an ask is much bigger than the answered text.
    Waiting { ask: Box<AgentAskMore>, step: Option<AgentStep>, left: u64 },
    /// A phone answered a moment ago ("Allowed", "Music: Spotify"…).
    Answered(String),
}

pub struct Asks {
    pending: Mutex<HashMap<String, Pending>>,
    ended: Mutex<VecDeque<AgentEnd>>,
    /// Sessions whose plan was approved with "auto-accept edits" (see
    /// [`plan_accept_reply`]), and when.
    plan_accept: Mutex<HashMap<String, Instant>>,
    /// How each session's last ask was answered on a phone, and when (for
    /// the status line).
    answered: Mutex<HashMap<String, (String, Instant)>>,
    /// Each phone session holds a receiver.
    pub list: watch::Sender<Queue>,
    next: AtomicU64,
    /// [`STEP`] and [`WAIT`]; shorter in tests.
    step_for: Duration,
    wait_for: Duration,
    /// Phones whose link is up right now. A phone's session outlives its
    /// paths for a while (waiting for it to come back), and a phone in that
    /// state can't answer: it must not hold the terminal up.
    live: AtomicUsize,
    /// Wakes waiting asks when the last phone's link goes down.
    no_phone: Notify,
    /// Session id → profile, from the hook payload's `transcript_path`.
    profiles: Mutex<HashMap<String, String>>,
}

/// A phone session's share of [`Asks::has_phone`]: counts while its link
/// is up, and stops counting when dropped (the session ended).
pub struct PhoneLink {
    asks: Arc<Asks>,
    up: bool,
}

impl PhoneLink {
    pub fn new(asks: Arc<Asks>) -> Self {
        asks.live.fetch_add(1, Ordering::SeqCst);
        Self { asks, up: true }
    }

    /// The session's active path changed: `up` = it has one.
    pub fn set(&mut self, up: bool) {
        if up == self.up {
            return;
        }
        self.up = up;
        if up {
            self.asks.live.fetch_add(1, Ordering::SeqCst);
        } else {
            self.asks.went_down();
        }
    }
}

impl Drop for PhoneLink {
    fn drop(&mut self) {
        self.set(false);
    }
}

/// Removes its ask when dropped: answered, timed out, or the hook went
/// away (Claude Code cancelled it because the terminal got the answer).
pub struct Ticket<'a> {
    asks: &'a Asks,
    pub id: String,
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        self.asks.remove(|id, _| id == self.id, None);
    }
}

impl Default for Asks {
    fn default() -> Self {
        Self::with_times(STEP, WAIT)
    }
}

/// What the phone shows for an answer it (or another phone) gave.
fn result_of(a: &AgentAnswer) -> (&'static str, &'static str) {
    match a {
        AgentAnswer::Allow => ("answered", "Allowed"),
        AgentAnswer::AlwaysAllow | AgentAnswer::AlwaysAllowAt(_) => ("answered", "Always allowed"),
        AgentAnswer::Deny | AgentAnswer::DenyWith(_) => ("answered", "Denied"),
        AgentAnswer::Answers(_) => ("answered", "Answered"),
        AgentAnswer::Approve | AgentAnswer::ApproveAcceptEdits => ("answered", "Approved"),
        AgentAnswer::KeepPlanning | AgentAnswer::KeepPlanningWith(_) => ("answered", "Kept planning"),
        AgentAnswer::OpenOnPc => ("handoff", ""),
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// When a step that starts `now` runs out: [`STEP`] later, but never past
/// the ask's whole [`WAIT`] (moving back and forth can't outlast the hook).
fn step_deadline(
    started: tokio::time::Instant,
    now: tokio::time::Instant,
    step: Duration,
    max: Duration,
) -> tokio::time::Instant {
    (now + step).min(started + max)
}

/// "Header: answer" for each answer (the header, else the question).
fn answer_parts(questions: &[AgentQuestion], answers: &[(String, String)]) -> Vec<String> {
    answers
        .iter()
        .map(|(q, a)| {
            let h = questions
                .iter()
                .find(|x| x.question == *q)
                .map(|x| x.header.as_str())
                .filter(|h| !h.is_empty())
                .unwrap_or(q.as_str());
            format!("{}: {}", short(h, 24), short(a, 32))
        })
        .collect()
}

impl Asks {
    pub fn with_times(step: Duration, wait: Duration) -> Self {
        Self {
            pending: Mutex::new(HashMap::new()),
            ended: Mutex::new(VecDeque::new()),
            plan_accept: Mutex::new(HashMap::new()),
            answered: Mutex::new(HashMap::new()),
            list: watch::Sender::new(Queue::default()),
            next: AtomicU64::new(1),
            step_for: step,
            wait_for: wait,
            live: AtomicUsize::new(0),
            no_phone: Notify::new(),
            profiles: Mutex::new(HashMap::new()),
        }
    }

    /// Any phone connected to answer? Only phones whose link is up count
    /// (see [`PhoneLink`]). The one check for "no phone: the terminal asks
    /// at once": the hook and the status line both use it.
    pub fn has_phone(&self) -> bool {
        self.live.load(Ordering::SeqCst) > 0
    }

    fn went_down(&self) {
        if self.live.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.no_phone.notify_waiters();
        }
    }

    /// Remembers which Claude Code profile `session` runs in, from the hook
    /// payload (see [`profile_of`]).
    pub fn note_profile(&self, v: &Value) {
        let (Some(session), Some(path)) = (v["session_id"].as_str(), v["transcript_path"].as_str()) else {
            return;
        };
        let p = profile_of(path);
        if p.is_empty() {
            return;
        }
        let mut m = self.profiles.lock().unwrap();
        // Bounded: sessions come and go over days.
        if m.len() > 256 && !m.contains_key(session) {
            m.clear();
        }
        m.insert(session.to_string(), p);
    }

    pub fn open(
        &self,
        mut ask: AgentAskMore,
        input: Value,
        pid: Option<u32>,
    ) -> (Ticket<'_>, oneshot::Receiver<AgentAnswer>) {
        let id = format!("a{}", self.next.fetch_add(1, Ordering::Relaxed));
        ask.ask.id = id.clone();
        let now = tokio::time::Instant::now();
        let deadline = step_deadline(now, now, self.step_for, self.wait_for);
        // Phones count down from this (until - since).
        ask.ask.until = ask.ask.since + self.step_for.as_secs();
        let step = (ask.ask.kind == "question").then(|| AgentStep {
            id: id.clone(),
            since: ask.ask.since,
            until: ask.ask.until,
            ..Default::default()
        });
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(
            id.clone(),
            Pending {
                ask,
                input,
                pid,
                tx: Some(tx),
                step,
                started: now,
                deadline,
                moved: Arc::new(Notify::new()),
                end: None,
            },
        );
        self.publish();
        (Ticket { asks: self, id }, rx)
    }

    /// Shows `ask` and waits for a phone's answer until the current step
    /// runs out (each step restarts the clock, see [`Asks::progress`]).
    pub async fn wait(&self, ask: AgentAskMore, input: Value, pid: Option<u32>) -> Waited {
        let (ticket, mut rx) = self.open(ask, input, pid);
        loop {
            // Registered before the check, so a link going down in between
            // still wakes this.
            let mut gone = std::pin::pin!(self.no_phone.notified());
            gone.as_mut().enable();
            if !self.has_phone() {
                return self.time_out(&ticket.id);
            }
            let Some((deadline, moved)) = self
                .pending
                .lock()
                .unwrap()
                .get(&ticket.id)
                .map(|p| (p.deadline, p.moved.clone()))
            else {
                return Waited::Gone;
            };
            tokio::select! {
                r = &mut rx => return r.map_or(Waited::Gone, Waited::Answer),
                () = tokio::time::sleep_until(deadline) => {
                    // Moved on just now: wait for the new step.
                    let later = self.pending.lock().unwrap().get(&ticket.id).map(|p| p.deadline > tokio::time::Instant::now());
                    match later {
                        None => return Waited::Gone,
                        Some(true) => continue,
                        Some(false) => return self.time_out(&ticket.id),
                    }
                }
                () = moved.notified() => {}
                // The last phone went away: the terminal asks now (what was
                // answered so far is kept, as on a timeout).
                () = &mut gone => {}
            }
        }
    }

    /// Ask `id` stops waiting without an answer (its step ran out, or no
    /// phone is left): keeps the answers given so far for the hook's reply.
    fn time_out(&self, id: &str) -> Waited {
        let mut m = self.pending.lock().unwrap();
        let Some(p) = m.get_mut(id) else { return Waited::Gone };
        p.tx = None; // a late answer finds it closed
        let answers = p.step.as_ref().map(|s| s.answers.clone()).unwrap_or_default();
        let n = p.ask.ask.questions.len();
        let result = match answers.len() {
            0 => String::new(),
            k if k == n => "Answered".to_string(),
            k => format!("{k} of {n} answered"),
        };
        if !answers.is_empty() {
            let text = if answers.len() == n {
                answer_parts(&p.ask.ask.questions, &answers).join(", ")
            } else {
                format!("{} of {n} — the rest in the terminal", answers.len())
            };
            self.answered.lock().unwrap().insert(p.ask.ask.session.clone(), (text, Instant::now()));
        }
        p.end.get_or_insert(("timeout", result));
        Waited::Timeout(answers)
    }

    /// The phone moved through question ask `id`: on to `step` (== the
    /// number of questions: the review) with `answers` so far. A new step
    /// gets its own [`STEP`] from now; the same step keeps its clock (a
    /// pick doesn't buy time). Every phone hears it, so all show the same.
    pub fn progress(&self, id: &str, step: u32, answers: Vec<(String, String)>) {
        let changed = {
            let mut m = self.pending.lock().unwrap();
            let Some(p) = m.get_mut(id) else { return };
            if p.tx.is_none() {
                return;
            }
            let n = p.ask.ask.questions.len();
            let Some(s) = p.step.as_mut() else { return };
            // Only this ask's questions, once each, in their order: the
            // answers end up in Claude Code's input.
            let answers: Vec<(String, String)> = p
                .ask
                .ask
                .questions
                .iter()
                .filter_map(|q| {
                    answers
                        .iter()
                        .find(|(t, a)| *t == q.question && !a.trim().is_empty())
                        .map(|(t, a)| (t.clone(), a.clone()))
                })
                .collect();
            let step = step.min(n as u32);
            let mut changed = s.answers != answers;
            s.answers = answers;
            if s.step != step {
                let now = tokio::time::Instant::now();
                p.deadline = step_deadline(p.started, now, self.step_for, self.wait_for);
                s.step = step;
                s.since = unix_now();
                s.until = s.since + p.deadline.saturating_duration_since(now).as_secs();
                // Older phones count `until - since` from when the ask
                // reached them: that's this step's end too.
                p.ask.ask.until = s.until;
                p.moved.notify_one();
                changed = true;
            }
            changed
        };
        if changed {
            self.publish();
        }
    }

    /// The phone's answer. False when that ask is gone already.
    pub fn answer(&self, id: &str, answer: AgentAnswer) -> bool {
        let tx = {
            let mut m = self.pending.lock().unwrap();
            let Some(p) = m.get_mut(id) else { return false };
            let tx = p.tx.take();
            if tx.is_some() {
                let (how, result) = result_of(&answer);
                p.end.get_or_insert((how, result.into()));
                if how == "answered" {
                    let text = match &answer {
                        AgentAnswer::Answers(a) => answer_parts(&p.ask.ask.questions, a).join(", "),
                        _ => result.to_string(),
                    };
                    self.answered.lock().unwrap().insert(p.ask.ask.session.clone(), (text, Instant::now()));
                }
            }
            tx
        };
        tx.is_some_and(|tx| tx.send(answer).is_ok())
    }

    /// What `session` waits for on the phone (its oldest ask), or how a
    /// phone just answered it; None: nothing to say. `cwd` picks the
    /// session when the status line has no session id.
    pub fn live(&self, session: &str, cwd: &str) -> Option<Live> {
        let cwd = tilde(cwd.trim_end_matches(['/', '\\']));
        let mine = |a: &AgentAskMore| {
            if session.is_empty() { !cwd.is_empty() && a.cwd == cwd } else { a.ask.session == session }
        };
        let waiting = {
            let m = self.pending.lock().unwrap();
            let now = tokio::time::Instant::now();
            m.values()
                .filter(|p| p.tx.is_some() && mine(&p.ask))
                .min_by_key(|p| (p.ask.ask.since, p.ask.ask.id.len(), p.ask.ask.id.clone()))
                .map(|p| Live::Waiting {
                    ask: Box::new(p.ask.clone()),
                    step: p.step.clone(),
                    left: p.deadline.saturating_duration_since(now).as_secs(),
                })
        };
        if waiting.is_some() {
            return waiting;
        }
        let mut a = self.answered.lock().unwrap();
        a.retain(|_, (_, at)| at.elapsed() < ANSWERED_FOR);
        let key = if session.is_empty() { None } else { Some(session) };
        key.and_then(|k| a.get(k)).map(|(t, _)| Live::Answered(t.clone()))
    }

    /// The agent's process (for focusing its terminal).
    pub fn pid(&self, id: &str) -> Option<u32> {
        self.pending.lock().unwrap().get(id).and_then(|p| p.pid)
    }

    /// The plan of `session` was approved with "auto-accept edits": its
    /// next ExitPlanMode permission prompt gets that answer.
    pub fn accept_plan(&self, session: &str) {
        self.plan_accept.lock().unwrap().insert(session.into(), Instant::now());
    }

    /// Takes a fresh [`Asks::accept_plan`] for `session`.
    pub fn take_plan_accept(&self, session: &str) -> bool {
        let mut m = self.plan_accept.lock().unwrap();
        m.retain(|_, at| at.elapsed() < Duration::from_secs(30));
        m.remove(session).is_some()
    }

    /// A Claude Code event shows the session moved on (answered in the
    /// terminal): drop what it no longer waits for. A finished tool only
    /// clears the ask for that same call, since tools run side by side.
    pub fn on_event(&self, v: &Value) {
        let Some(session) = v["session_id"].as_str() else {
            return;
        };
        match v["hook_event_name"].as_str().unwrap_or_default() {
            ev @ ("PostToolUse" | "PostToolUseFailure" | "PermissionDenied") => {
                let tool = v["tool_name"].as_str().unwrap_or_default();
                let input = &v["tool_input"];
                let result = if ev == "PermissionDenied" { "Denied" } else { "Allowed" };
                self.remove(
                    |_, p| p.ask.ask.session == session && p.ask.ask.tool == tool && p.input == *input,
                    Some(("terminal", result)),
                );
            }
            "UserPromptSubmit" | "Stop" | "SessionEnd" => {
                self.remove(|_, p| p.ask.ask.session == session, Some(("gone", "")));
            }
            _ => {}
        }
    }

    /// Drops the asks `f` picks; `end` says why unless they know already
    /// (none: the agent went away).
    fn remove(&self, f: impl Fn(&str, &Pending) -> bool, end: Option<(&'static str, &str)>) {
        let now = unix_now();
        let gone: Vec<AgentEnd> = {
            let mut m = self.pending.lock().unwrap();
            let ids: Vec<String> = m.iter().filter(|(id, p)| f(id, p)).map(|(id, _)| id.clone()).collect();
            ids.into_iter()
                .filter_map(|id| m.remove(&id))
                .map(|p| {
                    let (how, result) = p
                        .end
                        .or(end.map(|(h, r)| (h, r.to_string())))
                        .unwrap_or(("gone", String::new()));
                    AgentEnd { id: p.ask.ask.id, how: how.into(), result, at: now }
                })
                .collect()
        };
        if !gone.is_empty() {
            let mut e = self.ended.lock().unwrap();
            e.extend(gone);
            while e.len() > 16 {
                e.pop_front();
            }
            drop(e);
            self.publish();
        }
    }

    fn publish(&self) {
        let (mut asks, mut steps): (Vec<AgentAskMore>, Vec<AgentStep>) = {
            let m = self.pending.lock().unwrap();
            (m.values().map(|p| p.ask.clone()).collect(), m.values().filter_map(|p| p.step.clone()).collect())
        };
        asks.sort_by_key(|a| (a.ask.since, a.ask.id.len(), a.ask.id.clone()));
        steps.sort_by_key(|s| (s.id.len(), s.id.clone()));
        let now = unix_now();
        let ended = {
            let mut e = self.ended.lock().unwrap();
            e.retain(|x| x.at + ENDED_FOR >= now);
            e.iter().cloned().collect()
        };
        let profiles = {
            let m = self.profiles.lock().unwrap();
            asks.iter()
                .filter_map(|a| Some((a.ask.session.clone(), m.get(&a.ask.session)?.clone())))
                .collect()
        };
        self.list.send_replace(Queue { asks, ended, steps, profiles });
    }
}

/// The Claude Code profile a transcript belongs to: `~/.claude/projects/…`
/// is "default", `~/.claude-sol/projects/…` is "sol" (the config dirs used
/// with CLAUDE_CONFIG_DIR), any other config dir its own name. Empty when
/// the path has no `projects` folder to go by.
pub fn profile_of(transcript_path: &str) -> String {
    let parts: Vec<&str> = transcript_path.split(['/', '\\']).collect();
    let Some(i) = parts.iter().rposition(|p| *p == "projects") else {
        return String::new();
    };
    let Some(dir) = i.checked_sub(1).and_then(|j| parts.get(j)) else {
        return String::new();
    };
    match *dir {
        "" => String::new(),
        ".claude" | "claude" => "default".into(),
        d => {
            let d = d.trim_start_matches('.');
            d.strip_prefix("claude-").filter(|n| !n.is_empty()).unwrap_or(d).to_string()
        }
    }
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut t: String = s.chars().take(n).collect();
    t.push('…');
    t
}

fn file_name(p: &str) -> &str {
    p.rsplit(['/', '\\']).next().unwrap_or(p)
}

/// `path` with the home folder written `~`.
fn tilde(path: &str) -> String {
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
    match path.strip_prefix(home.as_str()) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with(['/', '\\'])) => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// A line diff of `old` → `new` the phone colours: "- " removed, "+ "
/// added, "  " kept, and "@@ <old line> <new line>" where a hunk starts
/// (`first` = the line `old` starts at in its file, 0 = unknown). Kept
/// lines further than three from a change are left out. Returns the
/// text and the added / removed counts.
fn diff(old: &str, new: &str, first: u32) -> (String, u32, u32) {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    // (op, old index, new index); ' ' kept, '-' removed, '+' added.
    let mut ops: Vec<(char, usize, usize)> = Vec::new();
    if a.len().saturating_mul(b.len()) > 1_000_000 {
        // Too big to match up: all old out, all new in.
        ops.extend((0..a.len()).map(|i| ('-', i, 0)));
        ops.extend((0..b.len()).map(|j| ('+', a.len(), j)));
    } else {
        // Longest common subsequence, from the end.
        let (n, m) = (a.len(), b.len());
        let mut l = vec![0u32; (n + 1) * (m + 1)];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                l[i * (m + 1) + j] = if a[i] == b[j] {
                    l[(i + 1) * (m + 1) + j + 1] + 1
                } else {
                    l[(i + 1) * (m + 1) + j].max(l[i * (m + 1) + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && a[i] == b[j] {
                ops.push((' ', i, j));
                i += 1;
                j += 1;
            } else if i < n && (j == m || l[(i + 1) * (m + 1) + j] >= l[i * (m + 1) + j + 1]) {
                // Removed before added, like the terminal shows it.
                ops.push(('-', i, j));
                i += 1;
            } else {
                ops.push(('+', i, j));
                j += 1;
            }
        }
    }
    let near = |k: usize| {
        let lo = k.saturating_sub(3);
        let hi = (k + 4).min(ops.len());
        ops[lo..hi].iter().any(|o| o.0 != ' ')
    };
    let base = first.max(1) as usize;
    let (mut out, mut adds, mut dels, mut skipped) = (String::new(), 0, 0, true);
    for (k, &(op, i, j)) in ops.iter().enumerate() {
        if op == ' ' && !near(k) {
            skipped = true;
            continue;
        }
        if skipped && (first > 0 || !out.is_empty()) {
            out.push_str(&format!("@@ {} {}\n", base + i, base + j));
        }
        skipped = false;
        let text = if op == '+' { b[j] } else { a[i] };
        match op {
            '+' => adds += 1,
            '-' => dels += 1,
            _ => {}
        }
        out.push(op);
        out.push(' ');
        out.push_str(text);
        out.push('\n');
    }
    (out, adds, dels)
}

/// The line `needle` starts on in the file at `path` (0: unknown).
fn line_in_file(path: &str, needle: &str) -> u32 {
    let Ok(meta) = std::fs::metadata(path) else { return 0 };
    if meta.len() > 4 << 20 || needle.is_empty() {
        return 0;
    }
    let Ok(text) = std::fs::read_to_string(path) else { return 0 };
    text.find(needle)
        .map_or(0, |at| text[..at].matches('\n').count() as u32 + 1)
}

/// Title, readable preview, file and diff counts of a tool call.
fn describe(tool: &str, input: &Value) -> (String, String, String, u32, u32) {
    let s = |k: &str| input[k].as_str().unwrap_or_default();
    let edit = |old: &str, new: &str, path: &str| diff(old, new, line_in_file(path, old));
    let (title, preview, file, adds, dels) = match tool {
        "Bash" | "PowerShell" => {
            let d = s("description");
            let title = if d.is_empty() { "Run a command".into() } else { d.to_string() };
            (title, s("command").to_string(), String::new(), 0, 0)
        }
        "Edit" => {
            let (p, a, d) = edit(s("old_string"), s("new_string"), s("file_path"));
            (format!("Edit {}", file_name(s("file_path"))), p, s("file_path").to_string(), a, d)
        }
        "MultiEdit" => {
            let (mut p, mut a, mut d) = (String::new(), 0, 0);
            for e in input["edits"].as_array().into_iter().flatten() {
                let (ep, ea, ed) = edit(
                    e["old_string"].as_str().unwrap_or_default(),
                    e["new_string"].as_str().unwrap_or_default(),
                    s("file_path"),
                );
                p.push_str(&ep);
                (a, d) = (a + ea, d + ed);
            }
            (format!("Edit {}", file_name(s("file_path"))), p, s("file_path").to_string(), a, d)
        }
        "Write" => {
            // Against what's there now, when it fits in memory.
            let path = s("file_path");
            let old = std::fs::metadata(path)
                .ok()
                .filter(|m| m.len() < 1 << 20)
                .and_then(|_| std::fs::read_to_string(path).ok())
                .unwrap_or_default();
            let (p, a, d) = diff(&old, s("content"), if old.is_empty() { 0 } else { 1 });
            (format!("Write {}", file_name(path)), p, path.to_string(), a, d)
        }
        "NotebookEdit" => (
            format!("Edit {}", file_name(s("notebook_path"))),
            s("new_source").to_string(),
            s("notebook_path").to_string(),
            0,
            0,
        ),
        "WebFetch" => (format!("Fetch {}", s("url")), s("prompt").to_string(), String::new(), 0, 0),
        "WebSearch" => ("Search the web".into(), s("query").to_string(), String::new(), 0, 0),
        _ => (
            format!("Use {tool}"),
            serde_json::to_string_pretty(input).unwrap_or_default(),
            String::new(),
            0,
            0,
        ),
    };
    (short(&title, 120), short(preview.trim_end(), 4000), tilde(&file), adds, dels)
}

/// The commands of a shell line (split on `&&`, `||`, `;`, `|` and new
/// lines), each as its words (quotes kept off, `sudo`/`env X=…` dropped).
/// The bool: it reads what the command before it printed (after `|`).
fn commands(line: &str) -> Vec<(Vec<String>, bool)> {
    let (mut out, mut words, mut word, mut piped) = (Vec::new(), Vec::new(), String::new(), false);
    let mut quote: Option<char> = None;
    let mut chars = line.chars().peekable();
    let flush = |words: &mut Vec<String>, piped: bool, out: &mut Vec<(Vec<String>, bool)>| {
        if !words.is_empty() {
            out.push((std::mem::take(words), piped));
        }
    };
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => word.push(c),
            (None, '\'' | '"') => quote = Some(c),
            (None, ' ' | '\t') => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            (None, '&' | '|' | ';' | '\n') => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
                let pipe = c == '|' && chars.peek() != Some(&'|');
                if matches!(chars.peek(), Some('&' | '|')) {
                    chars.next();
                }
                flush(&mut words, piped, &mut out);
                piped = pipe;
            }
            (None, c) => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    flush(&mut words, piped, &mut out);
    for (w, _) in &mut out {
        while w.first().is_some_and(|x| x == "sudo" || x == "env" || (x.contains('=') && !x.starts_with('-'))) {
            w.remove(0);
        }
    }
    out.retain(|(w, _)| !w.is_empty());
    out
}

/// "the build/ folder", "a.txt and b.txt".
fn things(args: &[&String], folders: bool) -> String {
    let names: Vec<String> = args
        .iter()
        .map(|a| if folders || a.ends_with('/') { format!("{a} folder") } else { (*a).clone() })
        .collect();
    let list = match names.as_slice() {
        [] => "files".to_string(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    if names.len() == 1 && list.ends_with(" folder") { format!("the {list}") } else { list }
}

/// How risky a shell command is: ("danger" | "safe" | "", chip, plain-words
/// line). Only commands Mira can explain get a line; read-only ones get a
/// green chip.
pub fn risk_of(line: &str) -> (&'static str, String, String) {
    const READ_ONLY: &[&str] = &[
        "ls", "cat", "head", "tail", "grep", "rg", "pwd", "echo", "wc", "which", "du", "df", "ps", "tree", "stat",
        "file", "jq", "less", "diff", "date", "whoami", "uname", "env", "printenv", "type", "realpath", "basename",
        "dirname", "sort", "uniq", "cut", "true",
    ];
    let cmds = commands(line);
    let mut what: Vec<String> = Vec::new();
    let mut chip: Option<&str> = None;
    let mut safe = !cmds.is_empty();
    for (k, (w, piped)) in cmds.iter().enumerate() {
        let w: Vec<&String> = w.iter().collect();
        let name = file_name(w[0]).to_string();
        let sub = w.get(1).map_or("", |s| s.as_str());
        let flags: Vec<&str> = w[1..].iter().filter(|a| a.starts_with('-')).map(|a| a.as_str()).collect();
        let args: Vec<&String> = w[1..].iter().copied().filter(|a| !a.starts_with('-')).collect();
        let has = |f: &str| flags.iter().any(|x| *x == f || (x.len() > 1 && !x.starts_with("--") && f.len() == 2 && x.contains(&f[1..])));
        let mut danger = |c: &'static str, why: String| {
            chip.get_or_insert(c);
            what.push(why);
        };
        let read_only = match (name.as_str(), sub) {
            ("rm" | "rmdir" | "shred" | "unlink", _) => {
                danger("Deletes files", format!("Deletes {}", things(&args, has("-r") || name == "rmdir")));
                false
            }
            ("git", "push") if flags.iter().any(|f| f.starts_with("--force") || *f == "-f") => {
                danger("Rewrites remote history", "Force-pushes: overwrites the branch on the remote".into());
                false
            }
            ("git", "reset") if has("--hard") => {
                danger("Discards changes", "Throws away uncommitted changes".into());
                false
            }
            ("git", "clean") => {
                danger("Deletes files", "Deletes untracked files".into());
                false
            }
            ("git", "checkout" | "restore") if args.iter().any(|a| *a == ".") => {
                danger("Discards changes", "Discards local changes".into());
                false
            }
            ("git", "branch") if has("-D") => {
                danger("Deletes branches", "Deletes a branch, merged or not".into());
                false
            }
            ("git", "status" | "log" | "diff" | "show" | "blame" | "rev-parse" | "describe") => true,
            ("git", "branch") if flags.is_empty() && args.len() == 1 => true,
            ("chmod" | "chown" | "chgrp", _) => {
                let on = args.get(1).map_or_else(|| "files".to_string(), |a| (*a).clone());
                danger("Changes permissions", format!("Changes who may use {on}"));
                false
            }
            ("sh" | "bash" | "zsh" | "fish" | "python" | "python3" | "node", _) if *piped && k > 0 => {
                let fetched = cmds[k - 1].0.first().is_some_and(|c| matches!(file_name(c), "curl" | "wget"));
                if fetched {
                    // The fetch already said "network": this is the worse part.
                    chip = Some("Runs a downloaded script");
                    what.retain(|x| !x.starts_with("Connects to"));
                    what.push("Downloads a script and runs it".into());
                }
                false
            }
            ("curl" | "wget" | "ssh" | "scp" | "rsync" | "nc" | "ftp" | "telnet", _) => {
                let host = args
                    .iter()
                    .find_map(|a| a.split("://").nth(1).or(a.split_once('@').map(|x| x.1)))
                    .map(|h| h.split(['/', ':']).next().unwrap_or(h).to_string());
                danger("Uses the network", host.map_or("Connects to the network".into(), |h| format!("Connects to {h}")));
                false
            }
            ("npm" | "pnpm" | "cargo" | "yarn", "publish") => {
                danger("Publishes", "Publishes a package for everyone".into());
                false
            }
            ("dd" | "mkfs" | "fdisk" | "parted" | "wipefs", _) => {
                danger("Overwrites a disk", "Writes straight to a disk".into());
                false
            }
            ("kill" | "pkill" | "killall", _) => {
                danger("Stops programs", "Stops running programs".into());
                false
            }
            ("find", _) => !w.iter().any(|a| matches!(a.as_str(), "-delete" | "-exec" | "-execdir")),
            ("sed", _) => !flags.iter().any(|f| f.starts_with("-i")),
            ("cargo", "test" | "check" | "clippy" | "tree" | "metadata") => true,
            ("flutter" | "dart", "test" | "analyze") => true,
            ("npm" | "pnpm" | "yarn", "test" | "check" | "lint") => true,
            (n, _) => READ_ONLY.contains(&n),
        };
        safe &= read_only && !line.contains('>');
    }
    if let Some(chip) = chip {
        let mut why = what.join(", then ");
        // Name the rest too: "…, then runs cargo build".
        let rest: Vec<String> = cmds
            .iter()
            .filter(|(w, _)| !matches!(file_name(&w[0]), "rm" | "rmdir" | "git" | "chmod" | "chown" | "chgrp" | "curl" | "wget" | "sh" | "bash"))
            .map(|(w, _)| w.iter().take(2).cloned().collect::<Vec<_>>().join(" "))
            .take(1)
            .collect();
        if let Some(r) = rest.first() {
            why.push_str(&format!(", then runs {r}"));
        }
        why.push('.');
        return ("danger", chip.into(), why);
    }
    if safe { ("safe", "Read-only".into(), String::new()) } else { ("", String::new(), String::new()) }
}

/// "Always allow" choices from Claude Code's permission suggestions,
/// narrowest first: one exact command, then a prefix, the whole tool,
/// folders, and a mode for the session last.
pub fn scopes_of(suggestions: &Value) -> Vec<AgentScope> {
    let place = |d: &str| match d {
        "session" => "until Claude Code closes",
        "projectSettings" => "in this project, for everyone",
        "userSettings" => "in every project",
        _ => "in this project",
    };
    let mut out: Vec<(u8, u8, AgentScope)> = Vec::new();
    for (i, s) in suggestions.as_array().into_iter().flatten().enumerate() {
        let dest = s["destination"].as_str().unwrap_or("localSettings");
        let near = match dest {
            "session" => 0,
            "localSettings" => 1,
            "projectSettings" => 2,
            _ => 3,
        };
        let (rank, label, detail) = match s["type"].as_str().unwrap_or_default() {
            "addRules" if s["behavior"].as_str().unwrap_or("allow") == "allow" => {
                let rules: Vec<(&str, &str)> = s["rules"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| (r["toolName"].as_str().unwrap_or_default(), r["ruleContent"].as_str().unwrap_or_default()))
                    .collect();
                let Some(&(tool, content)) = rules.first() else { continue };
                let what = if tool == "Bash" || tool == "PowerShell" { "command" } else { "call" };
                if content.is_empty() {
                    (2, format!("Every {tool} {what}"), format!("Any {tool} {what} {}", place(dest)))
                } else if content.contains('*') {
                    let prefix = content.trim_end_matches(['*', ':', ' ']).trim_end();
                    (1, content.to_string(), format!("Any {prefix} {}", place(dest)))
                } else if rules.len() > 1 {
                    (0, format!("These {} {what}s", rules.len()), rules.iter().map(|r| r.1).collect::<Vec<_>>().join(" · "))
                } else {
                    (0, format!("This exact {what}"), content.to_string())
                }
            }
            "addDirectories" => {
                let dirs: Vec<String> = s["directories"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|d| d.as_str())
                    .map(tilde)
                    .collect();
                (3, format!("Allow access to {}", dirs.join(", ")), format!("Read and edit there {}", place(dest)))
            }
            "setMode" => match s["mode"].as_str().unwrap_or_default() {
                "acceptEdits" => (4, "Allow all edits".to_string(), format!("Accept file edits {}", place(dest))),
                // Never offer more power than the terminal would by name.
                "bypassPermissions" => continue,
                m => (4, format!("Switch to {m} mode"), place(dest).to_string()),
            },
            _ => continue,
        };
        out.push((rank, near, AgentScope { index: i as u32, label, detail }));
    }
    out.sort_by_key(|(r, n, _)| (*r, *n));
    out.into_iter().map(|(_, _, s)| s).collect()
}

fn questions_of(input: &Value) -> Vec<AgentQuestion> {
    input["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|q| AgentQuestion {
            question: q["question"].as_str().unwrap_or_default().into(),
            header: q["header"].as_str().unwrap_or_default().into(),
            multi: q["multiSelect"].as_bool().unwrap_or(false),
            options: q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|o| AgentOption {
                    label: o["label"].as_str().unwrap_or_default().into(),
                    description: o["description"].as_str().unwrap_or_default().into(),
                })
                .collect(),
        })
        .collect()
}

/// What to show for a Claude Code hook request, or None when it isn't one
/// the phone answers (then the hook replies `{}` right away).
pub fn ask_of(v: &Value, now: u64) -> Option<AgentAskMore> {
    let tool = v["tool_name"].as_str()?;
    let input = &v["tool_input"];
    let interactive = matches!(tool, "AskUserQuestion" | "ExitPlanMode");
    let cwd = v["cwd"].as_str().unwrap_or_default().trim_end_matches(['/', '\\']);
    let mut more = AgentAskMore {
        ask: AgentAsk {
            agent: "claude".into(),
            session: v["session_id"].as_str().unwrap_or_default().into(),
            project: file_name(cwd).into(),
            tool: tool.into(),
            since: now,
            until: now + STEP.as_secs(),
            ..Default::default()
        },
        cwd: tilde(cwd),
        ..Default::default()
    };
    let ask = &mut more.ask;
    match (v["hook_event_name"].as_str()?, tool) {
        // Asked through PreToolUse, which can carry the answer.
        ("PermissionRequest", _) if interactive => return None,
        ("PermissionRequest", _) => {
            let (title, preview, file, adds, dels) = describe(tool, input);
            (ask.title, ask.preview) = (title, preview);
            (more.file, more.adds, more.dels) = (file, adds, dels);
            ask.kind = "permission".into();
            more.scopes = scopes_of(&v["permission_suggestions"]);
            ask.can_always = !more.scopes.is_empty();
            match tool {
                "Bash" => {
                    let (risk, label, why) = risk_of(input["command"].as_str().unwrap_or_default());
                    (more.risk, more.risk_label, more.why) = (risk.into(), label, why);
                }
                "WebFetch" => more.risk_label = "Uses the network".into(),
                _ => {}
            }
        }
        ("PreToolUse", "AskUserQuestion") => {
            ask.kind = "question".into();
            ask.questions = questions_of(input);
            if ask.questions.is_empty() {
                return None;
            }
            ask.title = if ask.questions.len() == 1 {
                "Claude has a question".into()
            } else {
                format!("Claude has {} questions", ask.questions.len())
            };
        }
        ("PreToolUse", "ExitPlanMode") => {
            ask.kind = "plan".into();
            ask.title = "Plan ready for review".into();
            ask.preview = short(input["plan"].as_str().unwrap_or_default(), 8000);
        }
        _ => return None,
    }
    Some(more)
}

const DENIED: &str = "The user denied this from their phone.";

/// The hook's reply to Claude Code for this answer. `{}` = no decision
/// (the terminal asks as usual).
pub fn reply(v: &Value, answer: &AgentAnswer) -> Value {
    let input = &v["tool_input"];
    let pre = |decision: &str, extra: Value| {
        let mut o = json!({ "hookEventName": "PreToolUse", "permissionDecision": decision });
        if let (Some(o), Some(e)) = (o.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        json!({ "hookSpecificOutput": o })
    };
    let perm = |decision: Value| {
        json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": decision } })
    };
    let suggestion = |i: usize| v["permission_suggestions"].as_array().and_then(|a| a.get(i)).cloned();
    let keep = |what: &str| {
        let mut why = "The user wants to keep planning: don't start yet.".to_string();
        if what.trim().is_empty() {
            why.push_str(" Ask what to change or refine the plan.");
        } else {
            why.push_str(&format!(" What to change: {}", what.trim()));
        }
        pre("deny", json!({ "permissionDecisionReason": why }))
    };
    let event = v["hook_event_name"].as_str().unwrap_or_default();
    let tool = v["tool_name"].as_str().unwrap_or_default();
    match (event, tool, answer) {
        (_, _, AgentAnswer::OpenOnPc) => json!({}),
        ("PermissionRequest", _, AgentAnswer::Allow) => perm(json!({ "behavior": "allow" })),
        ("PermissionRequest", _, AgentAnswer::AlwaysAllow | AgentAnswer::AlwaysAllowAt(_)) => {
            // The one picked, else Claude Code's first (its terminal's default).
            let i = match answer {
                AgentAnswer::AlwaysAllowAt(i) => *i as usize,
                _ => 0,
            };
            match suggestion(i) {
                Some(s) => perm(json!({ "behavior": "allow", "updatedPermissions": [s] })),
                None => perm(json!({ "behavior": "allow" })),
            }
        }
        ("PermissionRequest", _, AgentAnswer::Deny) => perm(json!({ "behavior": "deny", "message": DENIED })),
        ("PermissionRequest", _, AgentAnswer::DenyWith(m)) => perm(json!({
            "behavior": "deny",
            "message": if m.trim().is_empty() { DENIED.to_string() } else { format!("The user denied this from their phone and says: {}", m.trim()) },
        })),
        ("PreToolUse", "AskUserQuestion", AgentAnswer::Answers(a)) if !a.is_empty() => {
            let mut upd = input.clone();
            let answers: serde_json::Map<String, Value> =
                a.iter().map(|(q, ans)| (q.clone(), json!(ans))).collect();
            upd["answers"] = Value::Object(answers);
            pre("allow", json!({ "updatedInput": upd }))
        }
        ("PreToolUse", "AskUserQuestion", AgentAnswer::Deny) => pre(
            "deny",
            json!({ "permissionDecisionReason": "The user skipped this question on their phone." }),
        ),
        ("PreToolUse", "AskUserQuestion", AgentAnswer::DenyWith(m)) => pre(
            "deny",
            json!({ "permissionDecisionReason": format!("The user skipped this question on their phone and says: {}", m.trim()) }),
        ),
        ("PreToolUse", "ExitPlanMode", AgentAnswer::Approve) => {
            pre("allow", json!({ "updatedInput": input }))
        }
        // PreToolUse can't change the permission mode, so this one decides
        // nothing here: Claude Code goes on to its plan prompt, which fires
        // PermissionRequest, and the caller answers that with
        // [`plan_accept_reply`] (see [`Asks::accept_plan`]).
        ("PreToolUse", "ExitPlanMode", AgentAnswer::ApproveAcceptEdits) => json!({}),
        ("PreToolUse", "ExitPlanMode", AgentAnswer::KeepPlanning) => keep(""),
        ("PreToolUse", "ExitPlanMode", AgentAnswer::KeepPlanningWith(t)) => keep(t),
        // An answer that doesn't fit the question: let the terminal ask.
        _ => json!({}),
    }
}

/// The hook's reply when a step's time ran out with `answers` given on the
/// phone (see [`Waited::Timeout`]). Only a question ask keeps answers:
/// - none given: `{}`, the terminal asks everything, as before;
/// - all given (the review timed out): sent as if "Send answers" was hit;
/// - some: "allow" with only the unanswered questions and no answers, so
///   Claude Code shows its own dialog for just those, and the phone's
///   answers go to Claude as `additionalContext`.
///
/// That "allow" with questions but no `answers` shows the terminal's
/// dialog is our reading of the hooks docs (`updatedInput` replaces the
/// tool's input; AskUserQuestion asks whatever it has no answer for), not
/// something they state. If it's wrong, the worst case is still safe:
/// AskUserQuestion has no effect of its own, nothing gets decided for the
/// user (no answer is made up), and Claude still learns the phone's
/// answers from `additionalContext` and can ask the rest again.
pub fn timeout_reply(v: &Value, answers: &[(String, String)]) -> Value {
    if v["tool_name"] != "AskUserQuestion" || answers.is_empty() {
        return json!({});
    }
    let input = &v["tool_input"];
    let questions: Vec<&Value> = input["questions"].as_array().into_iter().flatten().collect();
    let given = |q: &Value| answers.iter().any(|(t, _)| q["question"].as_str() == Some(t.as_str()));
    let rest: Vec<Value> = questions.iter().filter(|q| !given(q)).map(|q| (*q).clone()).collect();
    if rest.is_empty() {
        return reply(v, &AgentAnswer::Answers(answers.to_vec()));
    }
    let mut upd = input.clone();
    upd["questions"] = Value::Array(rest);
    if let Some(o) = upd.as_object_mut() {
        o.remove("answers");
    }
    let said: Vec<String> = answers.iter().map(|(q, a)| format!("{q} → {a}")).collect();
    json!({ "hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": "allow",
        "updatedInput": upd,
        "additionalContext": format!(
            "Answered on the phone: {}. The other questions timed out on the phone and are asked in the terminal.",
            said.join("; ")
        ),
    } })
}

/// The plan prompt after "Approve · auto-accept edits" on the phone:
/// approved, and the session switches to accepting edits (what the
/// terminal's own "Yes, and auto-accept edits" does). None when `v` isn't
/// that prompt.
pub fn plan_accept_reply(v: &Value) -> Option<Value> {
    (v["hook_event_name"] == "PermissionRequest" && v["tool_name"] == "ExitPlanMode").then(|| {
        json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": {
            "behavior": "allow",
            "updatedInput": v["tool_input"],
            "updatedPermissions": [{ "type": "setMode", "mode": "acceptEdits", "destination": "session" }],
        } } })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bash() -> Value {
        json!({
            "session_id": "s1", "cwd": "/home/u/proj", "hook_event_name": "PermissionRequest",
            "tool_name": "Bash", "tool_input": { "command": "rm -rf node_modules", "description": "Remove node_modules" },
            "permission_suggestions": [{ "type": "addRules", "rules": [{ "toolName": "Bash", "ruleContent": "rm -rf node_modules" }], "behavior": "allow", "destination": "localSettings" }]
        })
    }

    #[test]
    fn permission_asks_and_replies() {
        let m = ask_of(&bash(), 100).unwrap();
        let a = &m.ask;
        assert_eq!((a.kind.as_str(), a.project.as_str(), a.title.as_str()), ("permission", "proj", "Remove node_modules"));
        assert_eq!(a.preview, "rm -rf node_modules");
        assert!(a.can_always);
        assert_eq!((m.risk.as_str(), m.risk_label.as_str()), ("danger", "Deletes files"));
        assert_eq!(m.why, "Deletes the node_modules folder.");
        assert_eq!(m.scopes, [AgentScope { index: 0, label: "This exact command".into(), detail: "rm -rf node_modules".into() }]);
        let r = reply(&bash(), &AgentAnswer::Allow);
        assert_eq!(r["hookSpecificOutput"]["decision"]["behavior"], "allow");
        let r = reply(&bash(), &AgentAnswer::AlwaysAllow);
        assert_eq!(r["hookSpecificOutput"]["decision"]["updatedPermissions"][0]["type"], "addRules");
        let r = reply(&bash(), &AgentAnswer::Deny);
        assert_eq!(r["hookSpecificOutput"]["decision"]["behavior"], "deny");
        assert_eq!(r["hookSpecificOutput"]["decision"]["message"], DENIED);
        let r = reply(&bash(), &AgentAnswer::DenyWith("use cargo clean".into()));
        assert_eq!(r["hookSpecificOutput"]["decision"]["behavior"], "deny");
        assert!(r["hookSpecificOutput"]["decision"]["message"].as_str().unwrap().ends_with("says: use cargo clean"));
        assert_eq!(reply(&bash(), &AgentAnswer::OpenOnPc), json!({}));
        // A plan answer to a permission prompt decides nothing.
        assert_eq!(reply(&bash(), &AgentAnswer::Approve), json!({}));
    }

    #[test]
    fn questions_carry_answers() {
        let v = json!({
            "session_id": "s1", "cwd": "/p", "hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion",
            "tool_input": { "questions": [{ "question": "Which framework?", "header": "Framework",
                "options": [{ "label": "React", "description": "Component library" }, { "label": "Vue", "description": "" }], "multiSelect": false }] }
        });
        let a = ask_of(&v, 0).unwrap().ask;
        assert_eq!(a.kind, "question");
        assert_eq!(a.questions[0].options[1].label, "Vue");
        let r = reply(&v, &AgentAnswer::Answers(vec![("Which framework?".into(), "React".into())]));
        let o = &r["hookSpecificOutput"];
        assert_eq!(o["permissionDecision"], "allow");
        assert_eq!(o["updatedInput"]["answers"]["Which framework?"], "React");
        assert_eq!(o["updatedInput"]["questions"], v["tool_input"]["questions"]);
        // The same tool through PermissionRequest is left to PreToolUse.
        let mut p = v.clone();
        p["hook_event_name"] = json!("PermissionRequest");
        assert!(ask_of(&p, 0).is_none());
    }

    #[test]
    fn plans() {
        let v = json!({ "session_id": "s", "hook_event_name": "PreToolUse", "tool_name": "ExitPlanMode", "tool_input": { "plan": "1. do it" } });
        assert_eq!(ask_of(&v, 0).unwrap().ask.preview, "1. do it");
        let r = reply(&v, &AgentAnswer::Approve);
        assert_eq!(r["hookSpecificOutput"]["permissionDecision"], "allow");
        assert_eq!(r["hookSpecificOutput"]["updatedInput"]["plan"], "1. do it");
        let r = reply(&v, &AgentAnswer::KeepPlanning);
        assert_eq!(r["hookSpecificOutput"]["permissionDecision"], "deny");
        let r = reply(&v, &AgentAnswer::KeepPlanningWith("split step 2".into()));
        assert!(r["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap().ends_with("What to change: split step 2"));
        // Auto-accept: no decision in PreToolUse; the plan prompt that
        // follows is approved and switches the mode.
        assert_eq!(reply(&v, &AgentAnswer::ApproveAcceptEdits), json!({}));
        assert!(plan_accept_reply(&v).is_none());
        let mut p = v.clone();
        p["hook_event_name"] = json!("PermissionRequest");
        let d = &plan_accept_reply(&p).unwrap()["hookSpecificOutput"]["decision"];
        assert_eq!(d["behavior"], "allow");
        assert_eq!(d["updatedInput"]["plan"], "1. do it");
        assert_eq!(d["updatedPermissions"][0], json!({ "type": "setMode", "mode": "acceptEdits", "destination": "session" }));
        let asks = Asks::default();
        assert!(!asks.take_plan_accept("s"));
        asks.accept_plan("s");
        assert!(asks.take_plan_accept("s"));
        assert!(!asks.take_plan_accept("s"), "only the next prompt");
    }

    #[tokio::test]
    async fn answers_reach_their_ask_only() {
        let asks = Asks::default();
        let (t1, rx1) = asks.open(ask_of(&bash(), 1).unwrap(), json!({}), None);
        let (t2, rx2) = asks.open(ask_of(&bash(), 2).unwrap(), json!({}), Some(7));
        assert_eq!(asks.list.borrow().asks.len(), 2);
        assert_eq!(asks.pid(&t2.id), Some(7));
        assert!(!asks.answer("nope", AgentAnswer::Allow));
        assert!(asks.answer(&t2.id, AgentAnswer::Deny));
        // Only once.
        assert!(!asks.answer(&t2.id, AgentAnswer::Allow));
        assert_eq!(rx2.await.unwrap(), AgentAnswer::Deny);
        drop(t2);
        assert_eq!(asks.list.borrow().asks.len(), 1);
        assert_eq!(asks.list.borrow().asks[0].ask.id, t1.id);
        drop(t1);
        assert!(rx1.await.is_err());
        assert!(asks.list.borrow().asks.is_empty());
    }

    #[tokio::test]
    async fn unanswered_asks_time_out() {
        let asks = std::sync::Arc::new(Asks::with_times(Duration::from_millis(30), Duration::from_secs(5)));
        let _phone = PhoneLink::new(asks.clone());
        let got = asks.wait(ask_of(&bash(), 1).unwrap(), json!({}), None).await;
        assert_eq!(got, Waited::Timeout(vec![]));
        assert!(asks.list.borrow().asks.is_empty());
        // Answered in time.
        let asks = std::sync::Arc::new(Asks::with_times(Duration::from_secs(5), Duration::from_secs(5)));
        let _phone = PhoneLink::new(asks.clone());
        let a2 = asks.clone();
        let mut rx = asks.list.subscribe();
        let answer = tokio::spawn(async move {
            rx.wait_for(|l| !l.asks.is_empty()).await.unwrap();
            let id = rx.borrow().asks[0].ask.id.clone();
            a2.answer(&id, AgentAnswer::Allow)
        });
        let got = asks.wait(ask_of(&bash(), 1).unwrap(), json!({}), None).await;
        assert!(answer.await.unwrap());
        assert_eq!(got, Waited::Answer(AgentAnswer::Allow));
    }

    fn three_questions() -> Value {
        let q = |t: &str, h: &str| json!({ "question": t, "header": h, "multiSelect": false,
            "options": [{ "label": "A", "description": "" }, { "label": "B", "description": "" }] });
        json!({
            "session_id": "s1", "cwd": "/p", "hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion",
            "tool_input": { "questions": [q("Which music?", "Music"), q("Which lights?", "Lights"), q("Which scene?", "Scene")] }
        })
    }

    /// Each question gets the whole step from when it comes up: moving on
    /// restarts the clock, a pick on the same question doesn't.
    #[tokio::test]
    async fn every_question_gets_its_own_time() {
        let asks = std::sync::Arc::new(Asks::with_times(Duration::from_millis(150), Duration::from_secs(5)));
        let _phone = PhoneLink::new(asks.clone());
        let a2 = asks.clone();
        let mut rx = asks.list.subscribe();
        let phone = tokio::spawn(async move {
            rx.wait_for(|l| !l.asks.is_empty()).await.unwrap();
            let id = rx.borrow().asks[0].ask.id.clone();
            assert_eq!(rx.borrow().steps.len(), 1, "a question ask has a step");
            assert_eq!(rx.borrow().steps[0].step, 0);
            // 100 ms into the first question's 150: a pick keeps the clock…
            tokio::time::sleep(Duration::from_millis(100)).await;
            a2.progress(&id, 0, vec![("Which music?".into(), "A".into())]);
            // …moving on starts the next question's 150 ms.
            a2.progress(&id, 1, vec![("Which music?".into(), "A".into()), ("Nope?".into(), "x".into())]);
            let s = a2.list.borrow().steps[0].clone();
            assert_eq!((s.step, s.answers.len()), (1, 1), "only this ask's questions");
            tokio::time::sleep(Duration::from_millis(100)).await;
            // 200 ms after the start: past the first step, still waiting.
            assert!(!a2.list.borrow().asks.is_empty());
            a2.progress(&id, 2, vec![("Which music?".into(), "A".into()), ("Which lights?".into(), "B".into())]);
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(!a2.list.borrow().asks.is_empty(), "the third question has its own time");
            id
        });
        let t0 = tokio::time::Instant::now();
        let got = asks.wait(ask_of(&three_questions(), 1).unwrap(), json!({}), None).await;
        phone.await.unwrap();
        let took = t0.elapsed();
        assert!(took >= Duration::from_millis(340) && took < Duration::from_millis(1000), "{took:?}");
        assert_eq!(
            got,
            Waited::Timeout(vec![("Which music?".into(), "A".into()), ("Which lights?".into(), "B".into())])
        );
        assert_eq!(asks.list.borrow().ended.last().map(|e| e.result.clone()), Some("2 of 3 answered".into()));
    }

    /// However often the user moves, the ask never outlasts the hook.
    #[tokio::test]
    async fn moving_around_never_outlasts_the_hook() {
        let asks = std::sync::Arc::new(Asks::with_times(Duration::from_millis(100), Duration::from_millis(250)));
        let _phone = PhoneLink::new(asks.clone());
        let a2 = asks.clone();
        let mut rx = asks.list.subscribe();
        tokio::spawn(async move {
            rx.wait_for(|l| !l.asks.is_empty()).await.unwrap();
            let id = rx.borrow().asks[0].ask.id.clone();
            for i in 0..20 {
                tokio::time::sleep(Duration::from_millis(60)).await;
                a2.progress(&id, i % 2, vec![]);
            }
        });
        let t0 = tokio::time::Instant::now();
        asks.wait(ask_of(&three_questions(), 1).unwrap(), json!({}), None).await;
        assert!(t0.elapsed() < Duration::from_millis(400), "{:?}", t0.elapsed());
    }

    #[test]
    fn step_deadlines() {
        let t0 = tokio::time::Instant::now();
        let (s, max) = (Duration::from_secs(120), Duration::from_secs(585));
        assert_eq!(step_deadline(t0, t0, s, max), t0 + s);
        assert_eq!(step_deadline(t0, t0 + Duration::from_secs(100), s, max), t0 + Duration::from_secs(220));
        assert_eq!(step_deadline(t0, t0 + Duration::from_secs(500), s, max), t0 + max);
        // Four questions and the review fit in the hook's timeout.
        assert!(5 * STEP.as_secs() >= WAIT.as_secs() && WAIT.as_secs() + 10 <= HOOK_TIMEOUT);
    }

    #[test]
    fn a_timed_out_question_hands_over_only_the_rest() {
        let v = three_questions();
        // Nothing answered: the terminal asks everything.
        assert_eq!(timeout_reply(&v, &[]), json!({}));
        // Some: only the unanswered ones, no answers, the rest as context.
        let r = timeout_reply(&v, &[("Which music?".into(), "A".into())]);
        let o = &r["hookSpecificOutput"];
        assert_eq!(o["permissionDecision"], "allow");
        let qs: Vec<&str> = o["updatedInput"]["questions"].as_array().unwrap().iter().map(|q| q["question"].as_str().unwrap()).collect();
        assert_eq!(qs, ["Which lights?", "Which scene?"]);
        assert!(o["updatedInput"].get("answers").is_none(), "no answers: Claude Code asks");
        assert_eq!(o["updatedInput"]["questions"][0], v["tool_input"]["questions"][1], "as Claude asked them");
        assert!(o["additionalContext"].as_str().unwrap().starts_with("Answered on the phone: Which music? → A."));
        // All answered (the review timed out): sent as they are.
        let all: Vec<(String, String)> =
            ["Which music?", "Which lights?", "Which scene?"].iter().map(|q| (q.to_string(), "B".into())).collect();
        let r = timeout_reply(&v, &all);
        assert_eq!(r["hookSpecificOutput"]["updatedInput"]["answers"]["Which scene?"], "B");
        assert_eq!(r["hookSpecificOutput"]["updatedInput"]["questions"], v["tool_input"]["questions"]);
        // Never for a permission prompt or a plan.
        assert_eq!(timeout_reply(&bash(), &all), json!({}));
    }

    #[test]
    fn the_status_line_follows_the_ask() {
        let asks = Asks::default();
        assert_eq!(asks.live("s1", ""), None);
        let (t, _rx) = asks.open(ask_of(&three_questions(), 1).unwrap(), json!({}), None);
        let Some(Live::Waiting { step, left, .. }) = asks.live("s1", "") else { panic!() };
        assert_eq!((step.unwrap().step, left), (0, 119));
        assert_eq!(asks.live("other", ""), None);
        assert!(matches!(asks.live("", "/p"), Some(Live::Waiting { .. })), "by folder without a session");
        asks.progress(&t.id, 1, vec![("Which music?".into(), "Spotify".into())]);
        let Some(Live::Waiting { step, .. }) = asks.live("s1", "") else { panic!() };
        assert_eq!(step.unwrap().answers, [("Which music?".to_string(), "Spotify".to_string())]);
        asks.answer(&t.id, AgentAnswer::Answers(vec![("Which music?".into(), "Spotify".into())]));
        drop(t);
        assert_eq!(asks.live("s1", ""), Some(Live::Answered("Music: Spotify".into())));
        let (t, _rx) = asks.open(ask_of(&bash(), 1).unwrap(), json!({}), None);
        asks.answer(&t.id, AgentAnswer::Allow);
        assert_eq!(asks.live("s1", ""), Some(Live::Answered("Allowed".into())));
    }

    /// No phone (or only one whose link is down, its session lingering):
    /// the hook gets `{}` at once and the terminal asks, not after a step.
    #[tokio::test]
    async fn no_phone_means_no_wait() {
        let asks = std::sync::Arc::new(Asks::default());
        assert!(!asks.has_phone());
        let t = std::time::Instant::now();
        let got = asks.wait(ask_of(&bash(), 1).unwrap(), json!({}), None).await;
        assert_eq!(got, Waited::Timeout(vec![]));
        assert!(t.elapsed() < Duration::from_millis(200));

        // A phone that's connected counts; unplugged (session lingering),
        // it doesn't; plugged back in, it does again.
        let mut phone = PhoneLink::new(asks.clone());
        assert!(asks.has_phone());
        phone.set(false);
        assert!(!asks.has_phone());
        phone.set(true);
        assert!(asks.has_phone());
        drop(phone);
        assert!(!asks.has_phone(), "session ended");
    }

    /// The last phone going away mid-wait hands the ask back at once.
    #[tokio::test]
    async fn the_last_phone_leaving_ends_the_wait() {
        let asks = std::sync::Arc::new(Asks::default());
        let mut phone = PhoneLink::new(asks.clone());
        let mut rx = asks.list.subscribe();
        let leaver = tokio::spawn(async move {
            rx.wait_for(|l| !l.asks.is_empty()).await.unwrap();
            phone.set(false);
            phone
        });
        let t = std::time::Instant::now();
        let got = asks.wait(ask_of(&bash(), 1).unwrap(), json!({}), None).await;
        assert_eq!(got, Waited::Timeout(vec![]));
        assert!(t.elapsed() < Duration::from_secs(2), "not the full step");
        drop(leaver.await.unwrap());
    }

    /// The phone going away mid-ask keeps the answers it gave, like a
    /// timeout: the terminal asks only the rest.
    #[tokio::test]
    async fn the_last_phone_leaving_keeps_its_answers() {
        let asks = std::sync::Arc::new(Asks::default());
        let mut phone = PhoneLink::new(asks.clone());
        let (a2, mut rx) = (asks.clone(), asks.list.subscribe());
        let leaver = tokio::spawn(async move {
            rx.wait_for(|l| !l.asks.is_empty()).await.unwrap();
            let id = rx.borrow().asks[0].ask.id.clone();
            a2.progress(&id, 1, vec![("Which music?".into(), "A".into())]);
            phone.set(false);
            phone
        });
        let got = asks.wait(ask_of(&three_questions(), 1).unwrap(), json!({}), None).await;
        assert_eq!(got, Waited::Timeout(vec![("Which music?".into(), "A".into())]));
        drop(leaver.await.unwrap());
    }

    #[test]
    fn profiles_come_from_the_transcript_path() {
        assert_eq!(profile_of("/home/u/.claude/projects/-home-u-mira/abc.jsonl"), "default");
        assert_eq!(profile_of("/home/u/.claude-sol/projects/-home-u-mira/abc.jsonl"), "sol");
        assert_eq!(profile_of("/home/u/.claude-mov/projects/x/abc.jsonl"), "mov");
        assert_eq!(profile_of("C:\\Users\\u\\.claude-work\\projects\\p\\a.jsonl"), "work");
        assert_eq!(profile_of("/srv/claude-team/projects/p/a.jsonl"), "team");
        assert_eq!(profile_of("/tmp/a.jsonl"), "");
        assert_eq!(profile_of(""), "");

        // Each waiting ask's session gets its profile in the queue.
        let asks = Asks::default();
        let mut v = bash();
        v["transcript_path"] = json!("/home/u/.claude-sol/projects/-home-u-proj/s1.jsonl");
        asks.note_profile(&v);
        let (_t, _rx) = asks.open(ask_of(&v, 1).unwrap(), json!({}), None);
        let q = asks.list.borrow().clone();
        assert_eq!(q.profiles.get("s1").map(String::as_str), Some("sol"));
    }

    #[test]
    fn terminal_answers_clear_the_card() {
        let asks = Asks::default();
        let input = bash()["tool_input"].clone();
        let (_t, _rx) = asks.open(ask_of(&bash(), 1).unwrap(), input.clone(), None);
        // Another call finishing leaves it.
        asks.on_event(&json!({ "session_id": "s1", "hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_input": { "command": "ls" } }));
        assert_eq!(asks.list.borrow().asks.len(), 1);
        asks.on_event(&json!({ "session_id": "s1", "hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": input }));
        assert_eq!(asks.list.borrow().asks.len(), 1);
        asks.on_event(&json!({ "session_id": "s1", "hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_input": input }));
        assert!(asks.list.borrow().asks.is_empty());
    }

    fn ended(asks: &Asks) -> Vec<(String, String)> {
        asks.list.borrow().ended.iter().map(|e| (e.how.clone(), e.result.clone())).collect()
    }

    #[tokio::test]
    async fn the_phone_learns_how_an_ask_ended() {
        let asks = Asks::default();
        let e = |x: &str, y: &str| (x.to_string(), y.to_string());
        // Answered on a phone.
        let (t, _rx) = asks.open(ask_of(&bash(), 1).unwrap(), json!({}), None);
        asks.answer(&t.id, AgentAnswer::Deny);
        drop(t);
        assert_eq!(ended(&asks), [e("answered", "Denied")]);
        // Handed to the terminal from a phone.
        let (t, _rx) = asks.open(ask_of(&bash(), 1).unwrap(), json!({}), None);
        asks.answer(&t.id, AgentAnswer::OpenOnPc);
        drop(t);
        assert_eq!(ended(&asks)[1], e("handoff", ""));
        // Nobody answered in time.
        let quick = std::sync::Arc::new(Asks::with_times(Duration::from_millis(10), Duration::from_millis(10)));
        let _phone = PhoneLink::new(quick.clone());
        quick.wait(ask_of(&bash(), 1).unwrap(), json!({}), None).await;
        assert_eq!(ended(&quick), [e("timeout", "")]);
        assert_eq!(ended(&asks).len(), 2);
        // The terminal moved on: ran it (allowed there), or the session ended.
        let input = bash()["tool_input"].clone();
        let (_t, _rx) = asks.open(ask_of(&bash(), 1).unwrap(), input.clone(), None);
        asks.on_event(&json!({ "session_id": "s1", "hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_input": input }));
        assert_eq!(ended(&asks)[2], e("terminal", "Allowed"));
        let (_t, _rx) = asks.open(ask_of(&bash(), 1).unwrap(), input.clone(), None);
        asks.on_event(&json!({ "session_id": "s1", "hook_event_name": "Stop" }));
        assert_eq!(ended(&asks)[3], e("gone", ""));
        // The hook went away by itself (Esc in the terminal).
        let (t, _rx) = asks.open(ask_of(&bash(), 1).unwrap(), json!({}), None);
        drop(t);
        assert_eq!(ended(&asks)[4], e("gone", ""));
    }

    #[test]
    fn plain_words_for_risky_commands() {
        let r = |c: &str| risk_of(c);
        assert_eq!(r("rm -rf build/ && cargo build --release"), ("danger", "Deletes files".into(), "Deletes the build/ folder, then runs cargo build.".into()));
        assert_eq!(r("git push --force origin main").1, "Rewrites remote history");
        assert_eq!(r("git push origin feat").0, "");
        assert_eq!(r("chmod 600 ~/.ssh/id_ed25519"), ("danger", "Changes permissions".into(), "Changes who may use ~/.ssh/id_ed25519.".into()));
        assert_eq!(r("curl -fsSL https://get.example.com/install | sh"), ("danger", "Runs a downloaded script".into(), "Downloads a script and runs it.".into()));
        assert_eq!(r("curl https://api.github.com/repos"), ("danger", "Uses the network".into(), "Connects to api.github.com.".into()));
        assert_eq!(r("sudo rm notes.txt").2, "Deletes notes.txt.");
        assert_eq!(r("cargo test -p mira-daemon -- history").0, "safe");
        assert_eq!(r("git status && ls -la | grep foo").0, "safe");
        assert_eq!(r("echo hi > out.txt").0, "", "a redirect writes a file");
        assert_eq!(r("find . -name '*.tmp' -delete").0, "");
        assert_eq!(r("sed -i s/a/b/ f").0, "");
        assert_eq!(r("npm run build").0, "");
    }

    #[test]
    fn always_allow_scopes_narrowest_first() {
        let s = json!([
            { "type": "setMode", "mode": "acceptEdits", "destination": "session" },
            { "type": "addRules", "rules": [{ "toolName": "Bash", "ruleContent": "cargo build:*" }], "behavior": "allow", "destination": "localSettings" },
            { "type": "addRules", "rules": [{ "toolName": "Bash", "ruleContent": "cargo build --release" }], "behavior": "allow", "destination": "localSettings" },
            { "type": "addDirectories", "directories": ["/tmp/x"], "destination": "session" },
            { "type": "setMode", "mode": "bypassPermissions", "destination": "session" },
        ]);
        let got = scopes_of(&s);
        let labels: Vec<(u32, &str)> = got.iter().map(|x| (x.index, x.label.as_str())).collect();
        assert_eq!(labels, [(2, "This exact command"), (1, "cargo build:*"), (3, "Allow access to /tmp/x"), (0, "Allow all edits")]);
        assert_eq!(got[1].detail, "Any cargo build in this project");
        assert_eq!(got[3].detail, "Accept file edits until Claude Code closes");
        // The answer names the agent's own index.
        let mut v = bash();
        v["permission_suggestions"] = s.clone();
        let r = reply(&v, &AgentAnswer::AlwaysAllowAt(1));
        assert_eq!(r["hookSpecificOutput"]["decision"]["updatedPermissions"][0], s[1]);
        let r = reply(&v, &AgentAnswer::AlwaysAllowAt(9));
        assert_eq!(r["hookSpecificOutput"]["decision"], json!({ "behavior": "allow" }));
    }

    #[test]
    fn diffs_show_what_changed() {
        let (d, a, r) = diff("a\nb\nc\n", "a\nB\nc\nd\n", 41);
        assert_eq!(d, "@@ 41 41\n  a\n- b\n+ B\n  c\n+ d\n");
        assert_eq!((a, r), (2, 1));
        // Far from a change: left out, with where the next part starts.
        let old: String = (1..=20).map(|i| format!("l{i}\n")).collect();
        let new = old.replace("l15\n", "x\n");
        let (d, a, r) = diff(&old, &new, 1);
        assert_eq!((a, r), (1, 1));
        assert!(d.starts_with("@@ 12 12\n  l12\n"), "{d}");
        assert!(!d.contains("l1\n"));
        // A new file: every line added, no header.
        assert_eq!(diff("", "x\ny\n", 0), ("+ x\n+ y\n".into(), 2, 0));
    }
}
