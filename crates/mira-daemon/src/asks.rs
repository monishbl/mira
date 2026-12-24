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
//! the terminal can't be answered. A new ask therefore only shows on the
//! phone for a [`GLANCE`] (10 s): untouched by then, the terminal asks at
//! once. A touch on the card (see [`Asks::seen`], [`Asks::progress`])
//! keeps it on the phone, and from then on every step gets its own
//! [`STEP`] (two minutes): a permission prompt or a plan once, a question
//! ask once per question and once more for its review, each from when it
//! comes up. When a question's time runs out, what was answered is kept
//! and Claude is told to ask only the rest in the terminal
//! ([`Asks::hand_back`]).
//!
//! Where an ask goes at all is the user's [`Route`] (per Claude Code
//! profile, see [`crate::config::AskRoutes`]), turned into a [`Delivery`]
//! by [`delivery`].
//!
//! "Both" for a question can't wait in the hook (Claude Code shows its
//! dialog only after the hook returns). In a terminal Mira can type into
//! (kitty with remote control, tmux, WezTerm) the hook returns at once,
//! Claude Code's own box shows, and a mirror card ([`Asks::open_mirror`])
//! types the phone's answer into it (see [`crate::termdrive`]). Elsewhere
//! (and for plans) it goes phone first, still through Claude Code's own
//! tool: the card has its [`GLANCE`]; touched, the phone keeps it and its
//! answers go back in the hook's reply (`updatedInput.answers`, no dialog);
//! untouched, the hook lets Claude Code's own box show and the card stays
//! on the phone as "answering in the terminal" ([`Asks::hand_to_terminal`])
//! until PostToolUse says it was answered. Nothing is sent to
//! Mira's MCP tool any more (`mirad mcp` only still serves old
//! registrations).

use mira_proto::{AgentAnswer, AgentAsk, AgentAskMore, AgentEnd, AgentNotice, AgentOption, AgentQuestion, AgentScope, AgentStep};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, oneshot, watch};

/// How long each step waits on the phone (a permission prompt, a plan, one
/// question, the review) before the terminal gets it back, once the card
/// was touched.
pub const STEP: Duration = Duration::from_secs(120);
/// How long a new ask shows on the phone before, untouched, the terminal
/// gets it: short, because the terminal is blocked meanwhile and the user
/// may well be sitting at it.
pub const GLANCE: Duration = Duration::from_secs(10);
/// The longest an ask waits in all, however often the user moves between
/// questions: four questions and the review are 5 × [`STEP`], cut to stay
/// under [`HOOK_TIMEOUT`] (the hook client waits a little longer, and we
/// must answer before Claude Code gives up on the hook).
pub const WAIT: Duration = Duration::from_secs(585);
/// The decide hooks' own timeout in Claude Code's settings (seconds): the
/// worst case above plus a margin, at Claude Code's own default cap.
pub const HOOK_TIMEOUT: u64 = 600;
/// Shown by Claude Code while the decide hook runs (its spinner text), so
/// the blocked terminal says where the question went. (Changed in 1.14,
/// when the wait became a glance: installs with the old "after 2 min" text
/// read as outdated, so Update puts the true one in.)
pub const HOOK_STATUS: &str = "📱 On your phone (Mira) — the terminal asks if it isn't picked up";
/// How long an ended ask's reason stays in the list (a phone that was
/// showing it says what happened).
const ENDED_FOR: u64 = 15;
/// How long the terminal's status line says how the phone answered.
const ANSWERED_FOR: Duration = Duration::from_secs(10);
/// How long the questions a phone timed out on stay bound for the terminal
/// (see [`Asks::take_terminal_bound`]): Claude asks them again within
/// seconds; much later, the same words are a new question.
const BOUND_FOR: Duration = Duration::from_secs(180);
/// How long a notice stays in the queue (phones show it ~6 s, and one
/// connecting just then still gets it).
const NOTICE_FOR: u64 = 8;
/// How long a "Both" card stays on the phone. No glance: the terminal is
/// showing the same question already, so the phone isn't holding anything
/// up. Long, but well inside Claude Code's MCP tool timeout (~28 h), and
/// the terminal's form stays after it.
pub const BOTH_CAP: Duration = Duration::from_secs(30 * 60);
/// Mira's old MCP tool as Claude Code names it (server "mira", tool
/// "ask"): no longer installed or pointed to, but a profile registered by
/// 1.15–1.16 may still call it until the installer's Update removes it.
pub const MCP_TOOL: &str = "mcp__mira__ask";
/// How long an MCP call's session is remembered from its PreToolUse event
/// (see [`Asks::mcp_session`]): the tool call follows at once.
const MCP_CALL_FOR: Duration = Duration::from_secs(60);

/// "AI questions go to": where a Claude Code ask is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Route {
    /// Questions and plans in Claude Code's own box and on the phone: at
    /// once where Mira can type into the terminal, else the phone for a
    /// [`GLANCE`] and then the terminal (see [`Delivery::Both`]).
    /// Permission prompts as [`Route::PhoneFirst`].
    #[default]
    Both,
    /// The phone for a [`GLANCE`], kept there by a touch.
    PhoneFirst,
    /// Only the terminal; the phone just mentions it.
    Terminal,
    /// The phone, [`STEP`] from the start, touched or not.
    Phone,
}

impl Route {
    pub const ALL: [Route; 4] = [Route::Both, Route::PhoneFirst, Route::Terminal, Route::Phone];

    pub fn parse(s: &str) -> Option<Route> {
        Route::ALL.into_iter().find(|r| r.as_str() == s.trim())
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Route::Both => "both",
            Route::PhoneFirst => "phone_first",
            Route::Terminal => "terminal",
            Route::Phone => "phone",
        }
    }
}

/// How long an ask's first window on the phone is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    /// [`GLANCE`], then the terminal, unless the card is touched.
    Glance,
    /// [`STEP`] right away.
    Full,
    /// [`WAIT`] from the start: nobody sees the asking session's own box.
    Long,
}

/// What happens to an ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// The hook answers `{}` at once (the terminal asks); phones only get
    /// a notice.
    Terminal,
    /// A card on the phone, first for this long.
    Phone(Window),
    /// A question or plan in "both" mode, always through Claude Code's own
    /// tool (see [`decide`]): a question in a terminal Mira can type into
    /// shows in the box and on the phone at once (a mirror card); anything
    /// else is [`Window::Glance`], and when the terminal gets it the card
    /// stays as "answering in the terminal" ([`Asks::hand_to_terminal`]).
    Both,
}

/// The one place a route becomes behaviour for a hook. `kind`: the ask's
/// ("question", "plan", "permission").
pub fn delivery(route: Route, kind: &str) -> Delivery {
    match route {
        Route::Terminal => Delivery::Terminal,
        Route::Phone => Delivery::Phone(Window::Full),
        Route::PhoneFirst => Delivery::Phone(Window::Glance),
        Route::Both if matches!(kind, "question" | "plan") => Delivery::Both,
        Route::Both => Delivery::Phone(Window::Glance),
    }
}

/// How a card opened for the old MCP tool behaves, by route (the tool
/// itself decides when the terminal's form shows, see [`crate::mcp`]).
/// None: no card ("terminal": only a notice).
pub fn mcp_hold(route: Route) -> Option<Hold> {
    match route {
        Route::Terminal => None,
        Route::Both => Some(Hold::Both),
        Route::PhoneFirst => Some(Hold::Window(Window::Glance)),
        Route::Phone => Some(Hold::Window(Window::Full)),
    }
}

/// How long a card waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    /// The usual: the first window, then [`STEP`] per step, [`WAIT`] in all.
    Window(Window),
    /// "Both": up for [`BOTH_CAP`] from the start, touched or not.
    Both,
}

/// The hook's reply for ask `v` (shown as `ask`) going to the phone by
/// `delivery` (a phone is connected). `drv`: the terminal Mira can type
/// into, if any. Every reply is one Claude Code's own tool takes: an answer
/// (`allow` with `updatedInput`), a deny, or `{}` (its own box shows).
pub async fn decide(
    asks: &Arc<Asks>,
    v: &Value,
    ask: AgentAskMore,
    delivery: Delivery,
    drv: Option<Arc<dyn crate::termdrive::Driver>>,
    pid: Option<u32>,
    profile: &str,
) -> Value {
    let tool_use_id = v["tool_use_id"].as_str().unwrap_or_default().to_string();
    let input = v["tool_input"].clone();
    let (window, watch) = match delivery {
        Delivery::Terminal => return json!({}),
        Delivery::Phone(w) => (w, false),
        Delivery::Both => match drv {
            // Claude Code's box shows now; the card types into it.
            Some(d) if ask.ask.kind == "question" && !tool_use_id.is_empty() => {
                let (a, p) = (asks.clone(), profile.to_string());
                tokio::spawn(crate::termdrive::mirror(a, ask, input, pid, tool_use_id, d, p, Default::default()));
                return json!({});
            }
            // Phone first. PostToolUse (by the call's id) folds the card
            // once the terminal has it, so that needs the id.
            _ => (Window::Glance, !tool_use_id.is_empty()),
        },
    };
    let session = ask.ask.session.clone();
    let (ticket, rx) = asks.open(ask, input, pid, window);
    match asks.wait_on(&ticket, rx).await {
        Waited::Answer(a) => {
            if a == AgentAnswer::ApproveAcceptEdits {
                asks.accept_plan(&session);
            }
            reply(v, &a)
        }
        // Nothing answered on the phone: Claude Code's own box shows (no
        // decision; an "allow" without answers would skip it), and the
        // card says so until the terminal answers it.
        Waited::Timeout(answers) if answers.is_empty() && watch && asks.has_phone() => {
            asks.hand_to_terminal(ticket, &tool_use_id);
            json!({})
        }
        // Answers given before the time ran out are kept; Claude asks the
        // rest again (AskUserQuestion, in the terminal).
        Waited::Timeout(answers) => asks.hand_back(v, &answers),
        Waited::Gone => json!({}),
    }
}

struct Pending {
    ask: AgentAskMore,
    input: Value,
    pid: Option<u32>,
    tx: Option<oneshot::Sender<AgentAnswer>>,
    /// Questions only: where the user is on the phone.
    step: Option<AgentStep>,
    /// When the current step runs out; `moved` wakes the waiter when a new
    /// step (or the first touch) moves it.
    started: tokio::time::Instant,
    /// The card was touched (or the route skips the glance): steps get
    /// [`STEP`] each. Before that, only the [`GLANCE`].
    armed: bool,
    deadline: tokio::time::Instant,
    moved: Arc<Notify>,
    /// Why it stops waiting, once known (else the agent went away).
    end: Option<(&'static str, String)>,
    /// This ask's [`STEP`] and [`WAIT`]: a "Both" card has [`BOTH_CAP`]
    /// for both, so every step ends with the cap.
    step_for: Duration,
    wait_for: Duration,
    /// Asked in the terminal at the same time ("both"), for the status line.
    both: bool,
    /// The tool call's id (PreToolUse's `tool_use_id`): its PostToolUse
    /// clears exactly this card, whatever its input became.
    tool_use_id: String,
    /// A mirror card ([`Asks::open_mirror`]): the terminal Mira types the
    /// phone's answer into ("kitty", "tmux"…). Empty otherwise.
    drive: String,
    /// Claude Code's own box has it now, and the card only says so (see
    /// [`Asks::hand_to_terminal`]).
    in_terminal: bool,
    /// The PC's own question page shows it (an app without a question box
    /// of its own): it can be answered with no phone around.
    desk: Option<Desk>,
}

/// Where an ask that the PC's question page shows is seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desk {
    /// There and on phones.
    AndPhones,
    /// Only there ("AI questions go to: the PC").
    Only,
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
    /// Asks that went to the terminal instead, recent ones.
    pub notices: Vec<AgentNotice>,
    /// The asks among `asks` that Claude Code's own box has now (see
    /// [`Asks::hand_to_terminal`]): phones show them read-only.
    pub in_terminal: Vec<String>,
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

/// The texts of a question ask's questions, for matching a re-ask: the
/// same words, whatever the spacing.
fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One session's ask as the terminal's status line shows it.
#[derive(Debug, Clone, PartialEq)]
pub enum Live {
    /// Boxed: an ask is much bigger than the answered text. `armed`: the
    /// card was touched (else `left` counts down the [`GLANCE`]). `both`:
    /// the terminal shows it too ([`Asks::open_both`], [`Asks::open_mirror`]).
    /// `drive`: the terminal a mirror card types into, else empty.
    Waiting { ask: Box<AgentAskMore>, step: Option<AgentStep>, left: u64, armed: bool, both: bool, drive: String },
    /// A phone answered a moment ago ("Allowed", "Music: Spotify"…).
    Answered(String),
}

pub struct Asks {
    /// When the PC's question page last looked (see [`Asks::desk`]).
    desk_seen: Mutex<Option<Instant>>,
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
    /// [`GLANCE`]; shorter in tests.
    glance_for: Duration,
    /// Per session: the questions (normalized, see [`norm`]) a phone timed
    /// out on while others were answered there, and when. Claude is told
    /// to ask them again; that ask goes straight to the terminal.
    terminal_bound: Mutex<HashMap<String, (Vec<String>, Instant)>>,
    /// Recent notices for phones (newest last).
    notices: Mutex<VecDeque<AgentNotice>>,
    /// Recent PreToolUse events of the MCP tool: the tool call itself
    /// doesn't know its session (see [`Asks::mcp_session`]).
    mcp_calls: Mutex<VecDeque<McpCall>>,
    /// Tool calls PostToolUse reported finished (by `tool_use_id`), with
    /// their final input (an AskUserQuestion's carries `answers`), and when.
    /// A mirror card confirms its typing with it.
    tools_done: Mutex<HashMap<String, (Value, Instant)>>,
    tool_done_now: Notify,
    /// Per session: the terminal it runs in, as its hooks and status line
    /// last showed it (for the status line and the admin panel).
    terms: Mutex<HashMap<String, TermSeen>>,
}

/// A session's terminal (see [`Asks::note_term`]).
#[derive(Clone, Debug)]
pub struct TermSeen {
    pub found: crate::termdrive::Found,
    pub cwd: String,
    pub profile: String,
    pub at: Instant,
}

/// How long a finished tool call is remembered (the mirror card waits a
/// few seconds for it).
const TOOL_DONE_FOR: Duration = Duration::from_secs(120);
/// A session not heard from for this long drops out of the terminals list.
const TERM_FOR: Duration = Duration::from_secs(600);

/// An MCP tool call as its PreToolUse event showed it.
struct McpCall {
    tool_use_id: String,
    session: String,
    transcript: String,
    cwd: String,
    questions: Vec<String>,
    at: Instant,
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

/// A step that starts `now` and ends at `deadline`, in unix seconds as
/// phones get it (rounded: a fresh two minutes reads 2:00, not 1:59).
fn window_secs(now: tokio::time::Instant, deadline: tokio::time::Instant) -> (u64, u64) {
    let since = unix_now();
    (since, since + deadline.saturating_duration_since(now).as_secs_f64().round() as u64)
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
            desk_seen: Mutex::default(),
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
            glance_for: GLANCE,
            terminal_bound: Mutex::new(HashMap::new()),
            notices: Mutex::new(VecDeque::new()),
            mcp_calls: Mutex::new(VecDeque::new()),
            tools_done: Mutex::new(HashMap::new()),
            tool_done_now: Notify::new(),
            terms: Mutex::new(HashMap::new()),
        }
    }

    /// The same with another [`GLANCE`] (tests).
    pub fn with_glance(mut self, glance: Duration) -> Self {
        self.glance_for = glance;
        self
    }

    /// The profile last seen for `session` (see [`Asks::note_profile`]).
    pub fn profile(&self, session: &str) -> String {
        self.profiles.lock().unwrap().get(session).cloned().unwrap_or_default()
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
        self.set_profile(session, &p);
    }

    /// Remembers `profile` for `session` (the MCP tool knows its profile
    /// from CLAUDE_CONFIG_DIR, not from a transcript). An empty session is
    /// kept too: a card of the MCP tool without hooks has none.
    pub fn set_profile(&self, session: &str, profile: &str) {
        if profile.is_empty() {
            return;
        }
        let mut m = self.profiles.lock().unwrap();
        // Bounded: sessions come and go over days.
        if m.len() > 256 && !m.contains_key(session) {
            m.clear();
        }
        m.insert(session.to_string(), profile.to_string());
    }

    pub fn open(
        &self,
        ask: AgentAskMore,
        input: Value,
        pid: Option<u32>,
        window: Window,
    ) -> (Ticket<'_>, oneshot::Receiver<AgentAnswer>) {
        self.open_hold(ask, input, pid, Hold::Window(window))
    }

    /// [`Asks::open`] for a "Both" card: see [`Hold::Both`].
    pub fn open_both(&self, ask: AgentAskMore, input: Value, pid: Option<u32>) -> (Ticket<'_>, oneshot::Receiver<AgentAnswer>) {
        self.open_hold(ask, input, pid, Hold::Both)
    }

    pub fn open_hold(
        &self,
        mut ask: AgentAskMore,
        input: Value,
        pid: Option<u32>,
        hold: Hold,
    ) -> (Ticket<'_>, oneshot::Receiver<AgentAnswer>) {
        let id = format!("a{}", self.next.fetch_add(1, Ordering::Relaxed));
        ask.ask.id = id.clone();
        let now = tokio::time::Instant::now();
        let (window, step_for, wait_for) = match hold {
            Hold::Window(Window::Long) => (Window::Long, self.wait_for, self.wait_for),
            Hold::Window(w) => (w, self.step_for, self.wait_for),
            // Capped by `wait_for` at every step, so the phone's ring
            // always shows what is left of the cap.
            Hold::Both => (Window::Full, self.both_for(), self.both_for()),
        };
        let first = match window {
            Window::Glance => self.glance_for,
            Window::Full | Window::Long => step_for,
        };
        let deadline = step_deadline(now, now, first, wait_for);
        // Phones count down from this (until - since).
        ask.ask.until = ask.ask.since + first.as_secs();
        // Every ask has a step, not just questions: it carries the clock,
        // which the first touch restarts (phones since 1.13.1 count the
        // step's `until - since`, and only a question ever moves on).
        let step = Some(AgentStep {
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
                armed: window != Window::Glance,
                deadline,
                moved: Arc::new(Notify::new()),
                end: None,
                step_for,
                wait_for,
                both: hold == Hold::Both,
                tool_use_id: String::new(),
                drive: String::new(),
                in_terminal: false,
                // The PC's question page shows one no other screen does.
                desk: (window == Window::Long).then_some(Desk::AndPhones),
            },
        );
        self.publish();
        (Ticket { asks: self, id }, rx)
    }

    /// A card for an app that can't show the question itself: Mira's own
    /// page on the PC does (see [`Asks::desk`]), and phones too.
    pub fn open_desk(&self, ask: AgentAskMore, input: Value, pid: Option<u32>, desk: Desk) -> (Ticket<'_>, oneshot::Receiver<AgentAnswer>) {
        let (t, rx) = self.open_hold(ask, input, pid, Hold::Both);
        if let Some(p) = self.pending.lock().unwrap().get_mut(&t.id) {
            p.desk = Some(desk);
        }
        self.publish();
        (t, rx)
    }

    /// Every waiting ask for the PC's question page, oldest first, with how
    /// far it got; noting that the page is open (it asks every second).
    pub fn desk(&self) -> Vec<(AgentAskMore, Option<AgentStep>, bool)> {
        *self.desk_seen.lock().unwrap() = Some(Instant::now());
        let m = self.pending.lock().unwrap();
        let mut l: Vec<_> = m.values().map(|p| (p.ask.clone(), p.step.clone(), p.in_terminal)).collect();
        l.sort_by_key(|(a, ..)| (a.ask.since, a.ask.id.len(), a.ask.id.clone()));
        l
    }

    /// Is the PC's question page open right now?
    pub fn desk_open(&self) -> bool {
        // Browsers slow a tab in the background to one look a minute.
        self.desk_seen.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(3))
    }

    /// A "both" card for a question whose box Claude Code shows in a
    /// terminal Mira can type into (see [`crate::termdrive::mirror`]): up
    /// like [`Asks::open_both`], cleared by the PostToolUse of call
    /// `tool_use_id`, and `drive` names the terminal for the status line.
    pub fn open_mirror(
        &self,
        ask: AgentAskMore,
        input: Value,
        pid: Option<u32>,
        tool_use_id: &str,
        drive: &str,
    ) -> (Ticket<'_>, oneshot::Receiver<AgentAnswer>) {
        let (t, rx) = self.open_hold(ask, input, pid, Hold::Both);
        if let Some(p) = self.pending.lock().unwrap().get_mut(&t.id) {
            (p.tool_use_id, p.drive) = (tool_use_id.into(), drive.into());
        }
        (t, rx)
    }

    /// How ask `id` ends for phones, whatever was said so far (a mirror
    /// card whose answer couldn't be typed goes back to the terminal).
    pub fn set_end(&self, id: &str, how: &'static str, result: &str) {
        if let Some(p) = self.pending.lock().unwrap().get_mut(id) {
            p.end = Some((how, result.into()));
        }
    }

    /// Remembers a finished tool call from its PostToolUse event `v`.
    pub fn note_tool_done(&self, v: &Value) {
        let Some(id) = v["tool_use_id"].as_str().filter(|i| !i.is_empty()) else { return };
        let mut m = self.tools_done.lock().unwrap();
        m.retain(|_, (_, at)| at.elapsed() < TOOL_DONE_FOR);
        m.insert(id.into(), (v["tool_input"].clone(), Instant::now()));
        drop(m);
        self.tool_done_now.notify_waiters();
    }

    /// The final input of tool call `id`, once PostToolUse said it ran.
    pub fn tool_done(&self, id: &str) -> Option<Value> {
        self.tools_done.lock().unwrap().get(id).map(|(v, _)| v.clone())
    }

    /// [`Asks::tool_done`], waiting up to `wait` for it.
    pub async fn wait_tool_done(&self, id: &str, wait: Duration) -> Option<Value> {
        let until = tokio::time::Instant::now() + wait;
        loop {
            let mut n = std::pin::pin!(self.tool_done_now.notified());
            n.as_mut().enable();
            if let Some(v) = self.tool_done(id) {
                return Some(v);
            }
            if tokio::time::timeout_at(until, n).await.is_err() {
                return self.tool_done(id);
            }
        }
    }

    /// Remembers the terminal `session` runs in.
    pub fn note_term(&self, session: &str, found: crate::termdrive::Found, cwd: &str, profile: &str) {
        if session.is_empty() {
            return;
        }
        let mut m = self.terms.lock().unwrap();
        m.retain(|_, t| t.at.elapsed() < TERM_FOR);
        if m.len() > 256 {
            m.clear();
        }
        m.insert(session.into(), TermSeen { found, cwd: tilde(cwd.trim_end_matches(['/', '\\'])), profile: profile.into(), at: Instant::now() });
    }

    /// The terminal last seen for `session`.
    pub fn term(&self, session: &str) -> Option<crate::termdrive::Found> {
        self.terms.lock().unwrap().get(session).filter(|t| t.at.elapsed() < TERM_FOR).map(|t| t.found.clone())
    }

    /// Every session's terminal, newest first.
    pub fn terms(&self) -> Vec<(String, TermSeen)> {
        let m = self.terms.lock().unwrap();
        let mut v: Vec<(String, TermSeen)> = m.iter().filter(|(_, t)| t.at.elapsed() < TERM_FOR).map(|(k, t)| (k.clone(), t.clone())).collect();
        v.sort_by_key(|(_, t)| std::cmp::Reverse(t.at));
        v
    }

    /// [`BOTH_CAP`], or less in tests (the whole wait, in their scale).
    fn both_for(&self) -> Duration {
        if self.wait_for < WAIT { self.wait_for } else { BOTH_CAP }
    }

    /// Shows `ask` and waits for a phone's answer until the current step
    /// runs out (`window` is the first one; a touch and each new step
    /// restart the clock, see [`Asks::seen`] and [`Asks::progress`]).
    pub async fn wait(&self, ask: AgentAskMore, input: Value, pid: Option<u32>, window: Window) -> Waited {
        let (ticket, rx) = self.open(ask, input, pid, window);
        self.wait_on(&ticket, rx).await
    }

    /// The waiting part of [`Asks::wait`], for an ask opened already (the
    /// MCP tool needs its id first).
    pub async fn wait_on(&self, ticket: &Ticket<'_>, mut rx: oneshot::Receiver<AgentAnswer>) -> Waited {
        loop {
            // Registered before the check, so a link going down in between
            // still wakes this.
            let mut gone = std::pin::pin!(self.no_phone.notified());
            gone.as_mut().enable();
            let desk = self.pending.lock().unwrap().get(&ticket.id).is_some_and(|p| p.desk.is_some());
            if !desk && !self.has_phone() {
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
            // A pick is a touch too (a phone may send it before AgentSeen).
            let armed = self.arm(p);
            let moved = p.ask.ask.kind == "question" && self.move_to(p, step, answers);
            armed || moved
        };
        if changed {
            self.publish();
        }
    }

    /// [`Asks::progress`] for a question ask: true if anything changed.
    fn move_to(&self, p: &mut Pending, step: u32, answers: Vec<(String, String)>) -> bool {
        let n = p.ask.ask.questions.len();
        let Some(s) = p.step.as_mut() else { return false };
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
            p.deadline = step_deadline(p.started, now, p.step_for, p.wait_for);
            s.step = step;
            (s.since, s.until) = window_secs(now, p.deadline);
            // Older phones count `until - since` from when the ask
            // reached them: that's this step's end too.
            p.ask.ask.until = s.until;
            p.moved.notify_one();
            changed = true;
        }
        changed
    }

    /// Someone touched the card of ask `id`: it stays on the phone, its
    /// current step getting a whole [`STEP`] from now (once; later touches
    /// change nothing, moving on is [`Asks::progress`]).
    pub fn seen(&self, id: &str) {
        let armed = {
            let mut m = self.pending.lock().unwrap();
            m.get_mut(id).is_some_and(|p| p.tx.is_some() && self.arm(p))
        };
        if armed {
            self.publish();
        }
    }

    /// Ends `p`'s glance: true if it was still in it.
    fn arm(&self, p: &mut Pending) -> bool {
        if p.armed {
            return false;
        }
        p.armed = true;
        let now = tokio::time::Instant::now();
        p.deadline = step_deadline(p.started, now, p.step_for, p.wait_for);
        let (since, until) = window_secs(now, p.deadline);
        // A new `since`/`until` for the same step: phones restart its ring.
        if let Some(s) = p.step.as_mut() {
            (s.since, s.until) = (since, until);
        }
        p.ask.ask.until = until;
        p.moved.notify_one();
        true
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
            let here = !cwd.is_empty() && a.cwd == cwd;
            // A card of the MCP tool in a session without hooks has no
            // session id: its folder says whose it is.
            if session.is_empty() || a.ask.session.is_empty() { here } else { a.ask.session == session }
        };
        let waiting = {
            let m = self.pending.lock().unwrap();
            let now = tokio::time::Instant::now();
            m.values()
                .filter(|p| p.tx.is_some() && mine(&p.ask))
                .min_by_key(|p| (p.ask.ask.since, p.ask.ask.id.len(), p.ask.ask.id.clone()))
                .map(|p| Live::Waiting {
                    ask: Box::new(p.ask.clone()),
                    // Only a question's step says more than the clock.
                    step: p.step.clone().filter(|_| p.ask.ask.kind == "question"),
                    left: p.deadline.saturating_duration_since(now).as_secs(),
                    armed: p.armed,
                    both: p.both,
                    drive: p.drive.clone(),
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

    /// Ask `id` was settled elsewhere: `how` "terminal" with `result`
    /// "Answered" or "Declined" (the MCP tool's form won), or "gone" (the
    /// tool call was cancelled). Phones show that and fold the card.
    /// False when it's gone already.
    pub fn settle(&self, id: &str, how: &str, result: &str) -> bool {
        let how: &'static str = match how {
            "terminal" => "terminal",
            _ => "gone",
        };
        let known = self.pending.lock().unwrap().contains_key(id);
        self.remove(|i, _| i == id, Some((how, result)));
        known
    }

    /// The ask of `ticket` stopped waiting on the phone with nothing
    /// answered, and the hook lets Claude Code's own box show ("both"): the
    /// card stays on phones, read-only, as "answering in the terminal"
    /// ([`Queue::in_terminal`]) until PostToolUse of call `tool_use_id`
    /// folds it ([`Asks::on_event`]), the session moves on, or
    /// [`BOTH_CAP`] passes (Esc in the terminal sends no event).
    pub fn hand_to_terminal(self: &Arc<Self>, mut ticket: Ticket<'_>, tool_use_id: &str) {
        // The ticket no longer removes it: the cap below does.
        let id = std::mem::take(&mut ticket.id);
        drop(ticket);
        let cap = self.both_for();
        let kept = {
            let mut m = self.pending.lock().unwrap();
            m.get_mut(&id).is_some_and(|p| {
                let now = tokio::time::Instant::now();
                p.tx = None; // nothing more to answer here
                p.end = None;
                p.in_terminal = true;
                p.armed = true;
                p.tool_use_id = tool_use_id.into();
                p.deadline = now + cap;
                let (since, until) = window_secs(now, p.deadline);
                if let Some(s) = p.step.as_mut() {
                    (s.since, s.until) = (since, until);
                }
                p.ask.ask.until = until;
                true
            })
        };
        if !kept {
            return;
        }
        self.publish();
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(cap).await;
            me.remove(|i, _| i == id, Some(("gone", "")));
        });
    }

    /// Notes the PreToolUse event of an MCP tool call (the observer hook
    /// sees it just before the call reaches `mirad mcp`), so the card can
    /// carry the session: the status line and the AI widget go by it.
    fn note_mcp_call(&self, v: &Value) {
        let mut m = self.mcp_calls.lock().unwrap();
        m.retain(|c| c.at.elapsed() < MCP_CALL_FOR);
        m.push_back(McpCall {
            tool_use_id: v["tool_use_id"].as_str().unwrap_or_default().into(),
            session: v["session_id"].as_str().unwrap_or_default().into(),
            transcript: v["transcript_path"].as_str().unwrap_or_default().into(),
            cwd: tilde(v["cwd"].as_str().unwrap_or_default().trim_end_matches(['/', '\\'])),
            questions: questions_of(&v["tool_input"]).iter().map(|q| norm(&q.question)).collect(),
            at: Instant::now(),
        });
        while m.len() > 32 {
            m.pop_front();
        }
    }

    /// The session (and transcript path) of the MCP tool call `tool_use_id`
    /// with `input` in `cwd`: by its id when the event had one, else the
    /// newest call with the same questions in the same folder.
    pub fn mcp_session(&self, tool_use_id: &str, input: &Value, cwd: &str) -> Option<(String, String)> {
        let asked: Vec<String> = questions_of(input).iter().map(|q| norm(&q.question)).collect();
        let cwd = tilde(cwd.trim_end_matches(['/', '\\']));
        let mut m = self.mcp_calls.lock().unwrap();
        m.retain(|c| c.at.elapsed() < MCP_CALL_FOR);
        let i = m
            .iter()
            .rposition(|c| !tool_use_id.is_empty() && c.tool_use_id == tool_use_id)
            .or_else(|| m.iter().rposition(|c| c.questions == asked && c.cwd == cwd))?;
        m.remove(i).map(|c| (c.session, c.transcript))
    }

    /// A Claude Code event shows the session moved on (answered in the
    /// terminal): drop what it no longer waits for. A finished tool only
    /// clears the ask for that same call, since tools run side by side.
    pub fn on_event(&self, v: &Value) {
        let Some(session) = v["session_id"].as_str() else {
            return;
        };
        if v["hook_event_name"] == "PreToolUse" && v["tool_name"] == MCP_TOOL {
            self.note_mcp_call(v);
        }
        match v["hook_event_name"].as_str().unwrap_or_default() {
            ev @ ("PostToolUse" | "PostToolUseFailure" | "PermissionDenied") => {
                self.note_tool_done(v);
                let tool = v["tool_name"].as_str().unwrap_or_default();
                let input = &v["tool_input"];
                let id = v["tool_use_id"].as_str().unwrap_or_default();
                let result = match (ev, tool) {
                    ("PermissionDenied", _) => "Denied",
                    ("PostToolUseFailure", "AskUserQuestion") => "Declined",
                    (_, "AskUserQuestion") => "Answered",
                    ("PostToolUse", "ExitPlanMode") => "Approved",
                    ("PostToolUseFailure", "ExitPlanMode") => "Kept planning",
                    _ => "Allowed",
                };
                // By the call's id where the card has one: an answered
                // question's input has its answers added.
                self.remove(
                    |_, p| {
                        p.ask.ask.session == session
                            && if p.tool_use_id.is_empty() { p.ask.ask.tool == tool && p.input == *input } else { p.tool_use_id == id }
                    },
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
        let (mut asks, mut steps, mut in_terminal): (Vec<AgentAskMore>, Vec<AgentStep>, Vec<String>) = {
            let m = self.pending.lock().unwrap();
            (
                m.values().filter(|p| p.desk != Some(Desk::Only)).map(|p| p.ask.clone()).collect(),
                m.values().filter(|p| p.desk != Some(Desk::Only)).filter_map(|p| p.step.clone()).collect(),
                m.iter().filter(|(_, p)| p.in_terminal).map(|(id, _)| id.clone()).collect(),
            )
        };
        in_terminal.sort();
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
        let notices = {
            let mut n = self.notices.lock().unwrap();
            n.retain(|x| x.at + NOTICE_FOR >= now);
            n.iter().cloned().collect()
        };
        self.list.send_replace(Queue { asks, ended, steps, profiles, notices, in_terminal });
    }

    /// Tells phones in passing that `ask` is asked in the terminal (`text`
    /// says how: "Claude is asking in the terminal"…).
    pub fn notice(&self, ask: &AgentAskMore, profile: &str, text: &str) {
        let id = format!("n{}", self.next.fetch_add(1, Ordering::Relaxed));
        let mut n = self.notices.lock().unwrap();
        n.push_back(AgentNotice {
            id,
            text: text.into(),
            profile: profile.into(),
            project: ask.ask.project.clone(),
            title: ask.ask.title.clone(),
            at: unix_now(),
        });
        while n.len() > 8 {
            n.pop_front();
        }
        drop(n);
        self.publish();
    }

    /// The hook's reply when ask `v` stopped waiting with `answers` given on
    /// the phone (see [`Waited::Timeout`] and [`timeout_reply`]). When some
    /// questions were answered and some not, Claude is told to ask the rest
    /// again, and that ask is bound for the terminal (see
    /// [`Asks::take_terminal_bound`]): the phone gave up on those already.
    pub fn hand_back(&self, v: &Value, answers: &[(String, String)]) -> Value {
        let rest = unanswered(v, answers);
        if !answers.is_empty() && !rest.is_empty() {
            let session = v["session_id"].as_str().unwrap_or_default().to_string();
            let mut m = self.terminal_bound.lock().unwrap();
            m.retain(|_, (_, at)| at.elapsed() < BOUND_FOR);
            m.insert(session, (rest.iter().map(|q| norm(q)).collect(), Instant::now()));
        }
        timeout_reply(v, answers)
    }

    /// True when `v` is the re-ask [`Asks::hand_back`] asked for: an
    /// AskUserQuestion of that session whose questions all are among those
    /// left for the terminal (same words; spacing may differ). Those are
    /// then taken off the list, so a later ask of the same goes to the
    /// phone again.
    pub fn take_terminal_bound(&self, v: &Value) -> bool {
        if v["tool_name"] != "AskUserQuestion" || v["hook_event_name"] != "PreToolUse" {
            return false;
        }
        let Some(session) = v["session_id"].as_str() else { return false };
        let asked: Vec<String> = questions_of(&v["tool_input"]).iter().map(|q| norm(&q.question)).collect();
        let mut m = self.terminal_bound.lock().unwrap();
        m.retain(|_, (_, at)| at.elapsed() < BOUND_FOR);
        let Some((left, _)) = m.get_mut(session) else { return false };
        if asked.is_empty() || !asked.iter().all(|q| left.contains(q)) {
            return false;
        }
        left.retain(|q| !asked.contains(q));
        if left.is_empty() {
            m.remove(session);
        }
        true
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

/// The questions of ask `v` that `answers` has no answer for, as asked.
pub fn unanswered(v: &Value, answers: &[(String, String)]) -> Vec<String> {
    if v["tool_name"] != "AskUserQuestion" {
        return Vec::new();
    }
    questions_of(&v["tool_input"])
        .into_iter()
        .map(|q| q.question)
        .filter(|q| !answers.iter().any(|(t, _)| t == q))
        .collect()
}

/// The hook's reply when a step's time ran out with `answers` given on the
/// phone (see [`Waited::Timeout`]; [`Asks::hand_back`] wraps it). Only a
/// question ask keeps answers:
/// - none given: `{}`, the terminal asks everything;
/// - all given (the review timed out): sent as if "Send answers" was hit;
/// - some: "deny", telling Claude what the phone answered and to ask only
///   the rest again (which then goes to the terminal).
///
/// Not "allow" with just the unanswered questions and no answers (what
/// 1.13.1 did): Claude Code doesn't show its dialog for that, so the rest
/// was never asked. A deny's reason reaches Claude, which re-asks.
pub fn timeout_reply(v: &Value, answers: &[(String, String)]) -> Value {
    if v["tool_name"] != "AskUserQuestion" || answers.is_empty() {
        return json!({});
    }
    let rest = unanswered(v, answers);
    if rest.is_empty() {
        return reply(v, &AgentAnswer::Answers(answers.to_vec()));
    }
    let said: Vec<String> = answers.iter().map(|(q, a)| format!("{q} → {a}")).collect();
    let open: Vec<String> = rest.iter().map(|q| format!("\"{q}\"")).collect();
    json!({ "hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": "deny",
        "permissionDecisionReason": format!(
            "The user answered some of these on their phone (Mira): {}. These are still unanswered: {}. \
             Call AskUserQuestion again with ONLY the unanswered questions (same wording and options), \
             and treat the phone answers as final.",
            said.join("; "),
            open.join(", "),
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

    /// A background session's ask: nobody sees its own box, so it waits for
    /// a phone to come back, and past the usual step.
    #[tokio::test]
    async fn a_background_ask_waits_without_a_phone() {
        let asks = Arc::new(Asks::with_times(Duration::from_millis(40), Duration::from_secs(5)));
        let a = asks.clone();
        let t = tokio::spawn(async move { a.wait(ask_of(&bash(), 1).unwrap(), json!({}), None, Window::Long).await });
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(!t.is_finished());
        let id = asks.list.borrow().asks[0].ask.id.clone();
        assert_eq!(asks.desk().len(), 1, "on the PC's question page too");
        assert!(asks.answer(&id, AgentAnswer::Allow));
        assert!(matches!(t.await.unwrap(), Waited::Answer(AgentAnswer::Allow)));
    }

    #[tokio::test]
    async fn answers_reach_their_ask_only() {
        let asks = Asks::default();
        let (t1, rx1) = asks.open(ask_of(&bash(), 1).unwrap(), json!({}), None, Window::Full);
        let (t2, rx2) = asks.open(ask_of(&bash(), 2).unwrap(), json!({}), Some(7), Window::Full);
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
        let got = asks.wait(ask_of(&bash(), 1).unwrap(), json!({}), None, Window::Full).await;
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
        let got = asks.wait(ask_of(&bash(), 1).unwrap(), json!({}), None, Window::Full).await;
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
        let got = asks.wait(ask_of(&three_questions(), 1).unwrap(), json!({}), None, Window::Full).await;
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
        asks.wait(ask_of(&three_questions(), 1).unwrap(), json!({}), None, Window::Full).await;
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
        // Some: denied, telling Claude what the phone answered and to ask
        // only the rest again.
        let r = timeout_reply(&v, &[("Which music?".into(), "A".into())]);
        let o = &r["hookSpecificOutput"];
        assert_eq!(o["permissionDecision"], "deny");
        assert!(o.get("updatedInput").is_none(), "nothing is allowed without answers");
        let why = o["permissionDecisionReason"].as_str().unwrap();
        assert!(why.starts_with("The user answered some of these on their phone (Mira): Which music? → A. "), "{why}");
        assert!(why.contains(r#"These are still unanswered: "Which lights?", "Which scene?". Call AskUserQuestion again with ONLY"#), "{why}");
        assert!(why.ends_with("treat the phone answers as final."), "{why}");
        assert_eq!(unanswered(&v, &[("Which music?".into(), "A".into())]), ["Which lights?", "Which scene?"]);
        // All answered (the review timed out): sent as they are.
        let all: Vec<(String, String)> =
            ["Which music?", "Which lights?", "Which scene?"].iter().map(|q| (q.to_string(), "B".into())).collect();
        let r = timeout_reply(&v, &all);
        assert_eq!(r["hookSpecificOutput"]["permissionDecision"], "allow");
        assert_eq!(r["hookSpecificOutput"]["updatedInput"]["answers"]["Which scene?"], "B");
        assert_eq!(r["hookSpecificOutput"]["updatedInput"]["questions"], v["tool_input"]["questions"]);
        // Never for a permission prompt or a plan.
        assert_eq!(timeout_reply(&bash(), &all), json!({}));
        assert!(unanswered(&bash(), &[]).is_empty());
    }

    /// The re-ask Claude makes after a partial hand-back: questions with the
    /// words of those left (spacing aside) go straight to the terminal,
    /// once; anything else is a new ask for the phone.
    #[test]
    fn the_rest_is_asked_in_the_terminal() {
        let asks = Asks::default();
        let v = three_questions();
        let reask = |qs: &[&str], session: &str| {
            let qs: Vec<Value> = qs.iter().map(|q| json!({ "question": q, "header": "", "options": [] })).collect();
            json!({ "session_id": session, "hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion", "tool_input": { "questions": qs } })
        };
        // Nothing answered: `{}`, nothing remembered.
        assert_eq!(asks.hand_back(&v, &[]), json!({}));
        assert!(!asks.take_terminal_bound(&reask(&["Which lights?"], "s1")));
        // One answered: a deny, and the other two are bound for the terminal.
        let r = asks.hand_back(&v, &[("Which music?".into(), "A".into())]);
        assert_eq!(r["hookSpecificOutput"]["permissionDecision"], "deny");
        assert!(!asks.take_terminal_bound(&reask(&["Which lights?"], "other")), "another session");
        assert!(!asks.take_terminal_bound(&reask(&["Which lights?", "Which music?"], "s1")), "one was answered: a new ask");
        assert!(!asks.take_terminal_bound(&reask(&["Which light?"], "s1")), "other words");
        let mut perm = reask(&["Which lights?"], "s1");
        perm["tool_name"] = json!("Bash");
        assert!(!asks.take_terminal_bound(&perm));
        assert!(asks.take_terminal_bound(&reask(&["  Which   lights?\n", "Which scene?"], "s1")), "spacing aside");
        assert!(!asks.take_terminal_bound(&reask(&["Which lights?"], "s1")), "only once");
        // A part at a time works too, and it runs out.
        asks.hand_back(&v, &[("Which music?".into(), "A".into())]);
        assert!(asks.take_terminal_bound(&reask(&["Which scene?"], "s1")));
        assert!(asks.take_terminal_bound(&reask(&["Which lights?"], "s1")));
        asks.hand_back(&v, &[("Which music?".into(), "A".into())]);
        asks.terminal_bound.lock().unwrap().get_mut("s1").unwrap().1 = Instant::now() - BOUND_FOR;
        assert!(!asks.take_terminal_bound(&reask(&["Which scene?"], "s1")), "too late: a new question");
        // All answered: nothing is left for the terminal.
        let all: Vec<(String, String)> =
            ["Which music?", "Which lights?", "Which scene?"].iter().map(|q| (q.to_string(), "B".into())).collect();
        asks.hand_back(&v, &all);
        assert!(!asks.take_terminal_bound(&reask(&["Which scene?"], "s1")));
    }

    /// Phone first: untouched for the glance, the terminal gets it at once
    /// (`{}`), long before a step would end.
    #[tokio::test]
    async fn an_untouched_card_goes_back_after_the_glance() {
        let asks = std::sync::Arc::new(Asks::with_times(Duration::from_secs(5), Duration::from_secs(9)).with_glance(Duration::from_millis(60)));
        let _phone = PhoneLink::new(asks.clone());
        let t0 = tokio::time::Instant::now();
        let got = asks.wait(ask_of(&three_questions(), 1).unwrap(), json!({}), None, Window::Glance).await;
        assert_eq!(got, Waited::Timeout(vec![]));
        assert!(t0.elapsed() < Duration::from_millis(1000), "{:?}", t0.elapsed());
        assert_eq!(asks.hand_back(&three_questions(), &[]), json!({}), "the terminal asks everything");
        assert_eq!(ended(&asks), [("timeout".to_string(), String::new())]);
        // "Phone": no glance, the whole step even untouched.
        let asks = std::sync::Arc::new(Asks::with_times(Duration::from_millis(150), Duration::from_secs(9)).with_glance(Duration::from_millis(20)));
        let _phone = PhoneLink::new(asks.clone());
        let t0 = tokio::time::Instant::now();
        asks.wait(ask_of(&bash(), 1).unwrap(), json!({}), None, Window::Full).await;
        assert!(t0.elapsed() >= Duration::from_millis(150));
    }

    /// A touch in the glance keeps the card: from then on each question has
    /// its own step from when it comes up.
    #[tokio::test]
    async fn a_touch_keeps_it_on_the_phone() {
        let asks = std::sync::Arc::new(Asks::with_times(Duration::from_millis(200), Duration::from_secs(9)).with_glance(Duration::from_millis(80)));
        let _phone = PhoneLink::new(asks.clone());
        let (a2, mut rx) = (asks.clone(), asks.list.subscribe());
        let phone = tokio::spawn(async move {
            rx.wait_for(|l| !l.asks.is_empty()).await.unwrap();
            let (id, s0) = (rx.borrow().asks[0].ask.id.clone(), rx.borrow().steps[0].clone());
            assert_eq!(s0.until - s0.since, 0, "the glance (80 ms) rounds to 0 s");
            assert!(!matches!(a2.live("s1", ""), Some(Live::Waiting { armed: true, .. })));
            tokio::time::sleep(Duration::from_millis(50)).await;
            a2.seen(&id);
            let s1 = a2.list.borrow().steps[0].clone();
            assert_eq!((s1.step, s1.until - s1.since), (0, 0), "a new window for the same step");
            assert!(matches!(a2.live("s1", ""), Some(Live::Waiting { armed: true, .. })));
            a2.seen(&id); // again: nothing new
            // Past the glance: still waiting (the touch gave it a step).
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(!a2.list.borrow().asks.is_empty(), "kept by the touch");
            // 150 ms into the first step's 200: moving on starts the next.
            a2.progress(&id, 1, vec![("Which music?".into(), "A".into())]);
            tokio::time::sleep(Duration::from_millis(150)).await;
            assert!(!a2.list.borrow().asks.is_empty(), "the second question has its own time");
        });
        let t0 = tokio::time::Instant::now();
        let got = asks.wait(ask_of(&three_questions(), 1).unwrap(), json!({}), None, Window::Glance).await;
        phone.await.unwrap();
        let took = t0.elapsed();
        assert!(took >= Duration::from_millis(330) && took < Duration::from_millis(1200), "{took:?}");
        assert_eq!(got, Waited::Timeout(vec![("Which music?".into(), "A".into())]));
    }

    /// A pick (AgentProgress) counts as a touch, for phones that send it
    /// first.
    #[tokio::test]
    async fn a_pick_is_a_touch() {
        let asks = std::sync::Arc::new(Asks::with_times(Duration::from_millis(300), Duration::from_secs(9)).with_glance(Duration::from_millis(60)));
        let _phone = PhoneLink::new(asks.clone());
        let (a2, mut rx) = (asks.clone(), asks.list.subscribe());
        tokio::spawn(async move {
            rx.wait_for(|l| !l.asks.is_empty()).await.unwrap();
            let id = rx.borrow().asks[0].ask.id.clone();
            a2.progress(&id, 0, vec![("Which music?".into(), "A".into())]);
        });
        let t0 = tokio::time::Instant::now();
        asks.wait(ask_of(&three_questions(), 1).unwrap(), json!({}), None, Window::Glance).await;
        assert!(t0.elapsed() >= Duration::from_millis(300), "{:?}", t0.elapsed());
    }

    #[test]
    fn routes_become_deliveries() {
        for k in ["question", "plan", "permission"] {
            assert_eq!(delivery(Route::PhoneFirst, k), Delivery::Phone(Window::Glance));
            assert_eq!(delivery(Route::Phone, k), Delivery::Phone(Window::Full));
            assert_eq!(delivery(Route::Terminal, k), Delivery::Terminal);
        }
        // "Both": questions and plans (Claude Code's own box, see
        // `decide`); permission prompts phone first.
        assert_eq!(delivery(Route::Both, "question"), Delivery::Both);
        assert_eq!(delivery(Route::Both, "plan"), Delivery::Both);
        assert_eq!(delivery(Route::Both, "permission"), Delivery::Phone(Window::Glance));
        assert_eq!(mcp_hold(Route::Both), Some(Hold::Both));
        assert_eq!(mcp_hold(Route::PhoneFirst), Some(Hold::Window(Window::Glance)));
        assert_eq!(mcp_hold(Route::Phone), Some(Hold::Window(Window::Full)));
        assert_eq!(mcp_hold(Route::Terminal), None);
        assert_eq!(Route::default(), Route::Both);
        for r in Route::ALL {
            assert_eq!(Route::parse(r.as_str()), Some(r));
        }
        assert_eq!(Route::parse("phone-first"), None);
    }

    /// The route for a profile: its own, else the default, else "both".
    #[test]
    fn routes_resolve_profile_then_default() {
        let mut r = crate::config::AskRoutes::default();
        assert_eq!(r.route_for("sol"), Route::Both);
        r.set("", "phone");
        assert_eq!(r.route_for("sol"), Route::Phone);
        r.set("sol", "terminal");
        assert_eq!((r.route_for("sol"), r.route_for("default"), r.route_for("")), (Route::Terminal, Route::Phone, Route::Phone));
        r.set("sol", "");
        assert_eq!(r.route_for("sol"), Route::Phone, "cleared: the default again");
        r.set("", "nonsense");
        assert!(r.is_empty());
        // A typo in the file counts as unset.
        let r: crate::config::AskRoutes = serde_json::from_value(json!({ "route": "terminal", "profiles": { "mov": "fone" } })).unwrap();
        assert_eq!(r.route_for("mov"), Route::Terminal);
        let r: crate::config::AskRoutes = serde_json::from_value(json!({ "route": "fone" })).unwrap();
        assert_eq!(r.route_for("mov"), Route::Both);
        // Stored compactly: nothing set, nothing written.
        let c = crate::config::Integrations::default();
        assert!(serde_json::to_value(&c).unwrap().get("ai_questions").is_none());
    }

    /// A terminal Mira can type into, as far as `decide` cares: it keeps
    /// what it was sent, and its screen shows nothing yet.
    struct Typist(Mutex<Vec<crate::termdrive::Act>>);

    impl crate::termdrive::Driver for Typist {
        fn name(&self) -> &'static str {
            "kitty"
        }
        fn send(&self, a: &crate::termdrive::Act) -> Result<(), String> {
            self.0.lock().unwrap().push(a.clone());
            Ok(())
        }
        fn screen(&self) -> Result<String, String> {
            Ok(String::new())
        }
    }

    /// AskUserQuestion as the hook gets it, with the call's id.
    fn hooked() -> Value {
        let mut v = three_questions();
        v["tool_use_id"] = json!("toolu_1");
        v
    }

    fn post(event: &str, id: &str) -> Value {
        json!({ "session_id": "s1", "hook_event_name": event, "tool_name": "AskUserQuestion", "tool_use_id": id,
            "tool_input": three_questions()["tool_input"] })
    }

    /// A phone in tests: glance 60 ms, steps 300 ms, cap (the whole wait) 1.5 s.
    fn quick() -> (Arc<Asks>, PhoneLink) {
        let asks = Arc::new(Asks::with_times(Duration::from_millis(300), Duration::from_millis(1500)).with_glance(Duration::from_millis(60)));
        let phone = PhoneLink::new(asks.clone());
        (asks, phone)
    }

    /// No reply ever sends Claude elsewhere: an answer, a deny that names
    /// AskUserQuestion, or `{}`.
    fn native(r: &Value) {
        let s = r.to_string();
        assert!(!s.contains("mcp__mira__ask") && !s.contains("mcp"), "{s}");
    }

    async fn decide_both(asks: &Arc<Asks>, v: &Value, drv: Option<Arc<dyn crate::termdrive::Driver>>) -> Value {
        let r = decide(asks, v, ask_of(v, 1).unwrap(), delivery(Route::Both, "question"), drv, None, "sol").await;
        native(&r);
        r
    }

    /// "Both" in a terminal Mira can type into: Claude Code's box shows at
    /// once ({}), and the card is a mirror of it.
    #[tokio::test]
    async fn both_in_a_drivable_terminal_shows_the_box_at_once() {
        let (asks, _phone) = quick();
        let t0 = tokio::time::Instant::now();
        let typist = Arc::new(Typist(Mutex::new(Vec::new())));
        let r = decide_both(&asks, &hooked(), Some(typist.clone())).await;
        assert_eq!(r, json!({}));
        assert!(t0.elapsed() < Duration::from_millis(50), "no glance: {:?}", t0.elapsed());
        tokio::task::yield_now().await;
        assert!(matches!(asks.live("s1", ""), Some(Live::Waiting { both: true, ref drive, .. }) if drive == "kitty"));
        assert!(asks.list.borrow().in_terminal.is_empty(), "the phone can answer it");
        // Answered in the terminal: the card folds.
        asks.on_event(&post("PostToolUse", "toolu_1"));
        assert!(asks.list.borrow().asks.is_empty());
        assert_eq!(ended(&asks), [("terminal".to_string(), "Answered".to_string())]);
        assert!(typist.0.lock().unwrap().is_empty(), "nothing typed");
        // A plan isn't typed into: phone first even there.
        let plan = json!({ "session_id": "s1", "hook_event_name": "PreToolUse", "tool_name": "ExitPlanMode", "tool_use_id": "toolu_p", "tool_input": { "plan": "x" } });
        let t0 = tokio::time::Instant::now();
        let r = decide(&asks, &plan, ask_of(&plan, 1).unwrap(), delivery(Route::Both, "plan"), Some(typist), None, "sol").await;
        assert_eq!(r, json!({}));
        assert!(t0.elapsed() >= Duration::from_millis(60), "the glance first");
        assert_eq!(asks.list.borrow().in_terminal.len(), 1, "then the terminal's");
    }

    /// "Both" elsewhere, untouched: the 10 s glance, then `{}` (Claude
    /// Code's own box) and the card says it's answered in the terminal
    /// until PostToolUse folds it.
    #[tokio::test]
    async fn both_untouched_hands_the_box_to_the_terminal() {
        let (asks, _phone) = quick();
        let t0 = tokio::time::Instant::now();
        let r = decide_both(&asks, &hooked(), None).await;
        assert_eq!(r, json!({}), "no answers, no decision: the box shows");
        let took = t0.elapsed();
        assert!(took >= Duration::from_millis(60) && took < Duration::from_millis(250), "{took:?}");
        let q = asks.list.borrow().clone();
        assert_eq!(q.asks.len(), 1, "still on the phone");
        let id = q.asks[0].ask.id.clone();
        assert_eq!(q.in_terminal, vec![id.clone()]);
        assert!(q.ended.is_empty(), "not ended as a timeout");
        // Read-only: nothing the phone does reaches it, and the status line
        // doesn't count it as waiting on the phone.
        asks.seen(&id);
        asks.progress(&id, 1, vec![("Which music?".into(), "A".into())]);
        assert!(!asks.answer(&id, AgentAnswer::Answers(vec![("Which music?".into(), "A".into())])));
        assert_eq!(asks.list.borrow().steps[0].step, 0);
        assert_eq!(asks.live("s1", ""), None);
        // Another call finishing leaves it; its own folds it.
        asks.on_event(&post("PostToolUse", "toolu_9"));
        assert_eq!(asks.list.borrow().asks.len(), 1);
        asks.on_event(&post("PostToolUse", "toolu_1"));
        let q = asks.list.borrow().clone();
        assert!(q.asks.is_empty() && q.in_terminal.is_empty());
        assert_eq!(ended(&asks), [("terminal".to_string(), "Answered".to_string())]);
    }

    /// Esc in the terminal sends no event: the card goes when the session
    /// moves on, or at the cap; a failed call says it was declined.
    #[tokio::test]
    async fn both_esc_in_the_terminal() {
        let (asks, _phone) = quick();
        decide_both(&asks, &hooked(), None).await;
        asks.on_event(&json!({ "session_id": "s1", "hook_event_name": "UserPromptSubmit" }));
        assert!(asks.list.borrow().asks.is_empty());
        assert_eq!(ended(&asks), [("gone".to_string(), String::new())]);
        // Nothing at all: the cap (the test's 1.5 s) ends it.
        decide_both(&asks, &hooked(), None).await;
        let t0 = tokio::time::Instant::now();
        let mut rx = asks.list.subscribe();
        tokio::time::timeout(Duration::from_secs(3), rx.wait_for(|q| q.asks.is_empty())).await.unwrap().unwrap();
        assert!(t0.elapsed() >= Duration::from_millis(1400), "{:?}", t0.elapsed());
        assert_eq!(ended(&asks)[1], ("gone".to_string(), String::new()));
        // PostToolUseFailure: declined there.
        decide_both(&asks, &hooked(), None).await;
        asks.on_event(&post("PostToolUseFailure", "toolu_1"));
        assert_eq!(ended(&asks)[2], ("terminal".to_string(), "Declined".to_string()));
    }

    /// "Both", touched on the phone: it stays there (each question its
    /// own step), and the answers go back natively, with no dialog.
    #[tokio::test]
    async fn both_touched_answers_go_back_in_the_hook() {
        let (asks, _phone) = quick();
        let (a2, mut rx) = (asks.clone(), asks.list.subscribe());
        let phone = tokio::spawn(async move {
            rx.wait_for(|l| !l.asks.is_empty()).await.unwrap();
            let id = rx.borrow().asks[0].ask.id.clone();
            tokio::time::sleep(Duration::from_millis(30)).await;
            a2.seen(&id);
            // Past the glance: still waiting.
            tokio::time::sleep(Duration::from_millis(150)).await;
            let all: Vec<(String, String)> = ["Which music?", "Which lights?", "Which scene?"].iter().map(|q| (q.to_string(), "B".into())).collect();
            assert!(a2.answer(&id, AgentAnswer::Answers(all)));
        });
        let t0 = tokio::time::Instant::now();
        let r = decide_both(&asks, &hooked(), None).await;
        phone.await.unwrap();
        assert!(t0.elapsed() >= Duration::from_millis(170));
        let o = &r["hookSpecificOutput"];
        assert_eq!((o["hookEventName"].as_str(), o["permissionDecision"].as_str()), (Some("PreToolUse"), Some("allow")));
        assert_eq!(o["updatedInput"]["answers"]["Which lights?"], "B");
        assert_eq!(o["updatedInput"]["questions"], hooked()["tool_input"]["questions"]);
        assert!(asks.list.borrow().asks.is_empty() && asks.list.borrow().in_terminal.is_empty());
        // Skip on the phone: Claude hears it, from AskUserQuestion itself.
        let (a2, mut rx) = (asks.clone(), asks.list.subscribe());
        tokio::spawn(async move {
            rx.wait_for(|l| !l.asks.is_empty()).await.unwrap();
            let id = rx.borrow().asks[0].ask.id.clone();
            a2.answer(&id, AgentAnswer::Deny);
        });
        let r = decide_both(&asks, &hooked(), None).await;
        assert_eq!(r["hookSpecificOutput"]["permissionDecision"], "deny");
        assert_eq!(r["hookSpecificOutput"]["permissionDecisionReason"], "The user skipped this question on their phone.");
    }

    /// Touched, then the step ran out: what was answered is kept and Claude
    /// asks only the rest with AskUserQuestion (1.14's hand-back); with
    /// nothing answered, the box shows and the card waits for it there.
    #[tokio::test]
    async fn both_touched_then_timed_out() {
        let (asks, _phone) = quick();
        let (a2, mut rx) = (asks.clone(), asks.list.subscribe());
        tokio::spawn(async move {
            rx.wait_for(|l| !l.asks.is_empty()).await.unwrap();
            let id = rx.borrow().asks[0].ask.id.clone();
            a2.progress(&id, 1, vec![("Which music?".into(), "A".into())]);
        });
        let r = decide_both(&asks, &hooked(), None).await;
        let o = &r["hookSpecificOutput"];
        assert_eq!(o["permissionDecision"], "deny");
        let why = o["permissionDecisionReason"].as_str().unwrap();
        assert!(why.contains("Which music? → A") && why.contains("Call AskUserQuestion again with ONLY the unanswered questions"), "{why}");
        assert!(asks.list.borrow().in_terminal.is_empty(), "the re-ask is the terminal's");
        assert_eq!(ended(&asks), [("timeout".to_string(), "1 of 3 answered".to_string())]);
        // The re-ask goes straight to the terminal.
        let mut reask = hooked();
        reask["tool_input"]["questions"].as_array_mut().unwrap().remove(0);
        assert!(asks.take_terminal_bound(&reask));
        // Touched, nothing answered in the step: the box, and the card waits.
        let (a2, mut rx) = (asks.clone(), asks.list.subscribe());
        tokio::spawn(async move {
            rx.wait_for(|l| !l.asks.is_empty()).await.unwrap();
            let id = rx.borrow().asks[0].ask.id.clone();
            a2.seen(&id);
        });
        let t0 = tokio::time::Instant::now();
        assert_eq!(decide_both(&asks, &hooked(), None).await, json!({}));
        assert!(t0.elapsed() >= Duration::from_millis(300), "a whole step: {:?}", t0.elapsed());
        assert_eq!(asks.list.borrow().in_terminal.len(), 1);
    }

    /// Without the call's id nothing could fold the card later: the old
    /// phone-first ending. Without a phone: the box at once. And the other
    /// routes never wait in the terminal.
    #[tokio::test]
    async fn both_without_an_id_or_a_phone_and_other_routes() {
        let (asks, phone) = quick();
        assert_eq!(decide_both(&asks, &three_questions(), None).await, json!({}));
        assert!(asks.list.borrow().asks.is_empty());
        assert_eq!(ended(&asks), [("timeout".to_string(), String::new())]);
        let v = hooked();
        let r = decide(&asks, &v, ask_of(&v, 1).unwrap(), delivery(Route::PhoneFirst, "question"), None, None, "sol").await;
        assert_eq!(r, json!({}));
        assert!(asks.list.borrow().asks.is_empty(), "phone first just hands it back");
        drop(phone);
        let t0 = tokio::time::Instant::now();
        assert_eq!(decide_both(&asks, &hooked(), None).await, json!({}));
        assert!(t0.elapsed() < Duration::from_millis(50));
        assert!(asks.list.borrow().asks.is_empty());
    }

    /// The card of the MCP tool: on the phone for the whole cap with no
    /// glance, its steps still moving; settled from the terminal, phones
    /// learn it was answered there.
    #[tokio::test]
    async fn a_both_card_stays_and_settles_from_the_terminal() {
        let asks = std::sync::Arc::new(Asks::with_times(Duration::from_millis(40), Duration::from_millis(400)).with_glance(Duration::from_millis(10)));
        let _phone = PhoneLink::new(asks.clone());
        let (ticket, rx) = asks.open_both(ask_of(&three_questions(), 1).unwrap(), json!({}), None);
        let id = ticket.id.clone();
        assert!(matches!(asks.live("s1", ""), Some(Live::Waiting { both: true, armed: true, .. })));
        let a2 = asks.clone();
        let t0 = tokio::time::Instant::now();
        let settle = tokio::spawn(async move {
            // Past the glance and a step: still there.
            tokio::time::sleep(Duration::from_millis(120)).await;
            assert_eq!(a2.list.borrow().asks.len(), 1, "no glance, no 2-minute step");
            a2.progress(&id, 1, vec![("Which music?".into(), "A".into())]);
            assert_eq!(a2.list.borrow().steps[0].step, 1, "the phone still moves through the questions");
            assert!(a2.settle(&id, "terminal", "Answered"));
            assert!(!a2.settle(&id, "terminal", "Answered"), "once");
        });
        assert_eq!(asks.wait_on(&ticket, rx).await, Waited::Gone);
        settle.await.unwrap();
        assert!(t0.elapsed() >= Duration::from_millis(120));
        drop(ticket);
        assert!(asks.list.borrow().asks.is_empty());
        assert_eq!(ended(&asks), [("terminal".to_string(), "Answered".to_string())]);
        // Untouched, it lasts the whole cap (the test's wait), then times out.
        let t0 = tokio::time::Instant::now();
        let (ticket, rx) = asks.open_both(ask_of(&three_questions(), 1).unwrap(), json!({}), None);
        assert_eq!(asks.wait_on(&ticket, rx).await, Waited::Timeout(vec![]));
        assert!(t0.elapsed() >= Duration::from_millis(390), "{:?}", t0.elapsed());
        // The real cap.
        assert_eq!(Asks::default().both_for(), BOTH_CAP);
    }

    /// The MCP tool call doesn't know its session; its PreToolUse event
    /// (the observer hook) does, by tool_use_id or by questions and folder.
    #[test]
    fn mcp_calls_find_their_session() {
        let asks = Asks::default();
        let input = three_questions()["tool_input"].clone();
        let ev = |id: &str, session: &str, cwd: &str| json!({ "session_id": session, "hook_event_name": "PreToolUse", "tool_name": MCP_TOOL,
            "tool_use_id": id, "tool_input": input, "cwd": cwd, "transcript_path": format!("/home/u/.claude-sol/projects/p/{session}.jsonl") });
        asks.on_event(&ev("toolu_1", "s1", "/p"));
        asks.on_event(&ev("toolu_2", "s2", "/q"));
        assert_eq!(asks.mcp_session("toolu_1", &json!({}), "").map(|s| s.0), Some("s1".into()));
        assert_eq!(asks.mcp_session("toolu_1", &json!({}), ""), None, "taken once");
        assert_eq!(asks.mcp_session("", &input, "/q/").map(|s| s.0), Some("s2".into()), "by questions and folder");
        assert_eq!(asks.mcp_session("", &input, "/p"), None);
        // Other tools aren't noted.
        let mut other = ev("toolu_3", "s3", "/p");
        other["tool_name"] = json!("Bash");
        asks.on_event(&other);
        assert_eq!(asks.mcp_session("toolu_3", &input, "/p"), None);
        // A card without a session is found by its folder.
        let mut v = three_questions();
        v["session_id"] = json!("");
        let (_t, _rx) = asks.open_both(ask_of(&v, 1).unwrap(), json!({}), None);
        assert!(matches!(asks.live("any-session", "/p"), Some(Live::Waiting { both: true, .. })));
        assert_eq!(asks.live("any-session", "/elsewhere"), None);
    }

    #[test]
    fn notices_reach_the_queue() {
        let asks = Asks::default();
        let m = ask_of(&bash(), 1).unwrap();
        asks.notice(&m, "sol", "Claude is asking in the terminal");
        let n = asks.list.borrow().notices.clone();
        assert_eq!(n.len(), 1);
        assert_eq!((n[0].text.as_str(), n[0].profile.as_str(), n[0].title.as_str(), n[0].project.as_str()), ("Claude is asking in the terminal", "sol", "Remove node_modules", "proj"));
        asks.notice(&m, "", "x");
        let ids: Vec<String> = asks.list.borrow().notices.iter().map(|n| n.id.clone()).collect();
        assert!(ids.len() == 2 && ids[0] != ids[1]);
    }

    #[test]
    fn the_status_line_follows_the_ask() {
        let asks = Asks::default();
        assert_eq!(asks.live("s1", ""), None);
        let (t, _rx) = asks.open(ask_of(&three_questions(), 1).unwrap(), json!({}), None, Window::Full);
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
        let (t, _rx) = asks.open(ask_of(&bash(), 1).unwrap(), json!({}), None, Window::Full);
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
        let got = asks.wait(ask_of(&bash(), 1).unwrap(), json!({}), None, Window::Full).await;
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
        let got = asks.wait(ask_of(&bash(), 1).unwrap(), json!({}), None, Window::Full).await;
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
        let got = asks.wait(ask_of(&three_questions(), 1).unwrap(), json!({}), None, Window::Full).await;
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
        let (_t, _rx) = asks.open(ask_of(&v, 1).unwrap(), json!({}), None, Window::Full);
        let q = asks.list.borrow().clone();
        assert_eq!(q.profiles.get("s1").map(String::as_str), Some("sol"));
    }

    #[test]
    fn terminal_answers_clear_the_card() {
        let asks = Asks::default();
        let input = bash()["tool_input"].clone();
        let (_t, _rx) = asks.open(ask_of(&bash(), 1).unwrap(), input.clone(), None, Window::Full);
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
        let (t, _rx) = asks.open(ask_of(&bash(), 1).unwrap(), json!({}), None, Window::Full);
        asks.answer(&t.id, AgentAnswer::Deny);
        drop(t);
        assert_eq!(ended(&asks), [e("answered", "Denied")]);
        // Handed to the terminal from a phone.
        let (t, _rx) = asks.open(ask_of(&bash(), 1).unwrap(), json!({}), None, Window::Full);
        asks.answer(&t.id, AgentAnswer::OpenOnPc);
        drop(t);
        assert_eq!(ended(&asks)[1], e("handoff", ""));
        // Nobody answered in time.
        let quick = std::sync::Arc::new(Asks::with_times(Duration::from_millis(10), Duration::from_millis(10)));
        let _phone = PhoneLink::new(quick.clone());
        quick.wait(ask_of(&bash(), 1).unwrap(), json!({}), None, Window::Full).await;
        assert_eq!(ended(&quick), [e("timeout", "")]);
        assert_eq!(ended(&asks).len(), 2);
        // The terminal moved on: ran it (allowed there), or the session ended.
        let input = bash()["tool_input"].clone();
        let (_t, _rx) = asks.open(ask_of(&bash(), 1).unwrap(), input.clone(), None, Window::Full);
        asks.on_event(&json!({ "session_id": "s1", "hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_input": input }));
        assert_eq!(ended(&asks)[2], e("terminal", "Allowed"));
        let (_t, _rx) = asks.open(ask_of(&bash(), 1).unwrap(), input.clone(), None, Window::Full);
        asks.on_event(&json!({ "session_id": "s1", "hook_event_name": "Stop" }));
        assert_eq!(ended(&asks)[3], e("gone", ""));
        // The hook went away by itself (Esc in the terminal).
        let (t, _rx) = asks.open(ask_of(&bash(), 1).unwrap(), json!({}), None, Window::Full);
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
