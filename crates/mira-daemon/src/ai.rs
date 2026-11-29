//! AI coding sessions gallery (E6): what each Claude Code session is doing,
//! whether it waits for you, its agents, worktrees and activity, and usage.
//!
//! Source: Claude Code's local session logs (`~/.claude*/projects/*/*.jsonl`
//! and their `subagents/`), read incrementally. Optional Claude Code hooks
//! (`/api/claude-hook`) mark permission prompts precisely. Live subscription
//! limits come from Anthropic only when turned on (see `quota`).

use mira_proto::{
    AiAgent, AiDay, AiEvent, AiModelUse, AiOverview, AiProfileUse, AiQuota, AiSession,
    AiSessionDetail, AiShare, AiTask, AiTodo, AiUsage, AiWorktree,
};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

const SCAN_EVERY: Duration = Duration::from_secs(3);
/// Look through every folder for new logs this often (in between, only the
/// logs that changed lately are checked).
const WALK_EVERY: u32 = 10; // scans
/// A log changed within this long is "hot" (checked every scan).
const HOT_FOR: u64 = 15 * 60;
/// Sessions untouched for longer than this aren't shown.
const SHOW_FOR: Duration = Duration::from_secs(12 * 3600);
/// Logs read for usage statistics.
const USAGE_FOR: Duration = Duration::from_secs(8 * 86_400);

/// One API response's tokens (deduplicated by message id: Claude Code logs
/// every content block of a reply on its own line with the same usage).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Use {
    ts: u64,
    model: String,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
}

impl Use {
    /// Tokens that count against limits (cache reads are nearly free).
    fn tokens(&self) -> u64 {
        self.input + self.output + self.cache_write
    }
}

/// $ per million tokens: (input, output, cache read). Cache writes are 1.25× input.
fn price(model: &str) -> (f64, f64, f64) {
    const TABLE: &[(&str, (f64, f64, f64))] = &[
        ("fable-5-2", (8.0, 40.0, 0.20)),
        ("mythos-5-2", (8.0, 40.0, 0.20)),
        ("fable-5", (10.0, 50.0, 1.0)),
        ("mythos-5", (10.0, 50.0, 1.0)),
        ("opus-5-5", (4.0, 20.0, 0.20)),
        ("opus-5", (5.0, 25.0, 0.50)),
        ("opus-4", (5.0, 25.0, 0.50)),
        ("sonnet-5-5", (2.0, 10.0, 0.10)),
        ("sonnet-5", (2.0, 10.0, 0.20)),
        ("sonnet-4", (3.0, 15.0, 0.30)),
        ("haiku-5-5", (0.10, 0.50, 0.01)),
        ("haiku-4", (1.0, 5.0, 0.10)),
    ];
    TABLE
        .iter()
        .find(|(k, _)| model.contains(k))
        .map(|(_, p)| *p)
        .unwrap_or((4.0, 20.0, 0.20))
}

fn cost(u: &Use) -> f64 {
    let (i, o, r) = price(&u.model);
    (u.input as f64 * i
        + u.output as f64 * o
        + u.cache_read as f64 * r
        + u.cache_write as f64 * i * 1.25)
        / 1e6
}

#[derive(Default)]
struct FileState {
    offset: u64,
    /// Last modified (unix secs), at the last look.
    mtime: u64,
    /// Untouched for longer than sessions are shown: only `uses` is kept.
    cold: bool,
    partial: Vec<u8>,
    /// Claude Code profile: "claude", "claude-sol"…
    profile: String,
    /// A sub-agent transcript (`<session>/subagents/agent-*.jsonl`).
    sub: bool,
    session_id: String,
    title: String,
    last_prompt: String,
    prompts: VecDeque<String>,
    cwd: String,
    branch: String,
    model: String,
    first_ts: u64,
    last_ts: u64,
    /// Last assistant stop reason ("end_turn", "tool_use", ...).
    stop_reason: String,
    /// A tool call is waiting for its result (permission prompt or running).
    tool_pending: bool,
    /// Name of that tool (Bash, Edit, …) and a one-line summary.
    pending_tool: String,
    pending_summary: String,
    /// The turn is over: Claude finished, or the user interrupted it.
    turn_ended: bool,
    /// "default", "acceptEdits", "plan", "bypassPermissions", "auto".
    permission_mode: String,
    uses: Vec<Use>,
    by_msg: HashMap<String, usize>,
    recent: VecDeque<AiEvent>,
    files: Vec<String>,
    todos: Vec<AiTodo>,
    /// Background shells: (shell id, task).
    background: Vec<(String, AiTask)>,
    /// tool_use id → description, for background commands awaiting their id.
    bg_pending: HashMap<String, (String, u64)>,
}

impl FileState {
    /// Long untouched: keep only its token usage.
    fn go_cold(&mut self) {
        *self = FileState {
            offset: self.offset,
            mtime: self.mtime,
            cold: true,
            profile: std::mem::take(&mut self.profile),
            sub: self.sub,
            session_id: std::mem::take(&mut self.session_id),
            last_ts: self.last_ts,
            uses: std::mem::take(&mut self.uses),
            ..Default::default()
        };
        self.uses.shrink_to_fit();
    }
}

/// Usage generation, minute, tokens today, tokens in 5 h, the breakdown.
type Totals = (u64, u64, u64, u64, AiUsage);

/// Token usage of cold logs on disk (~/.cache/mira/ai-usage.json), keyed by
/// path, valid while the log's size and mtime are unchanged.
#[derive(Default)]
struct UsageCache {
    entries: HashMap<PathBuf, CachedLog>,
    dirty: bool,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct CachedLog {
    len: u64,
    mtime: u64,
    uses: Vec<Use>,
}

impl UsageCache {
    fn path() -> Option<PathBuf> {
        directories::BaseDirs::new().map(|d| d.cache_dir().join("mira/ai-usage.json"))
    }

    fn load() -> Self {
        let entries = Self::path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self { entries, dirty: false }
    }

    fn take(&mut self, p: &Path, len: u64, mtime: u64) -> Option<Vec<Use>> {
        self.entries.remove(p).filter(|c| c.len == len && c.mtime == mtime).map(|c| c.uses)
    }

    /// Writes every cold log's usage (the in-memory state is the truth).
    fn save(&mut self, files: &HashMap<PathBuf, FileState>) {
        self.dirty = false;
        self.entries.clear();
        let out: HashMap<&PathBuf, CachedLog> = files
            .iter()
            .filter(|(_, f)| f.cold)
            .map(|(p, f)| (p, CachedLog { len: f.offset, mtime: f.mtime, uses: f.uses.clone() }))
            .collect();
        let Some(path) = Self::path() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("tmp");
        if serde_json::to_vec(&out).is_ok_and(|b| std::fs::write(&tmp, b).is_ok()) {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

/// From Claude Code hooks: a session is waiting on you with this message.
#[derive(Default)]
pub struct HookState {
    waiting: HashMap<String, (String, u64)>,
    /// Sessions that report through hooks: their "waiting" is exact, so we
    /// don't guess from the log.
    hooked: std::collections::HashSet<String>,
}

pub struct Ai {
    /// Every `~/.claude*/projects` (Claude Code can run with other config dirs).
    roots: Vec<PathBuf>,
    files: Mutex<HashMap<PathBuf, FileState>>,
    /// Usage of logs not touched for a while, kept across restarts so a
    /// start doesn't re-read gigabytes of old logs.
    cache: Mutex<UsageCache>,
    /// Bumped whenever token usage changes (the totals are reused otherwise).
    uses_gen: std::sync::atomic::AtomicU64,
    totals: Mutex<Option<Totals>>,
    pub hooks: Mutex<HookState>,
    pub overview: watch::Sender<AiOverview>,
    /// Live limits from Anthropic (set by `quota::spawn`) and a note.
    pub quota: Mutex<(Vec<AiQuota>, Vec<AiShare>, String)>,
}

/// Tools Claude Code never asks permission for.
const NO_PROMPT_TOOLS: &[&str] = &[
    "Read",
    "Grep",
    "Glob",
    "LS",
    "TodoWrite",
    "TodoRead",
    "Task",
    "Agent",
    "ToolSearch",
    "Skill",
    "AskUserQuestion",
    "ExitPlanMode",
    "EnterPlanMode",
    "TaskStop",
    "Monitor",
];

/// Could this pending tool be sitting on a permission prompt?
fn may_prompt(f: &FileState) -> bool {
    match f.permission_mode.as_str() {
        "bypassPermissions" => false,
        "acceptEdits"
            if matches!(
                f.pending_tool.as_str(),
                "Edit" | "Write" | "MultiEdit" | "NotebookEdit"
            ) =>
        {
            false
        }
        _ => !NO_PROMPT_TOOLS.contains(&f.pending_tool.as_str()),
    }
}

fn ago(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m", secs / 60),
        _ => format!("{}h", secs / 3600),
    }
}

/// (status, detail) for one session.
fn status_of(
    f: &FileState,
    hook: Option<&String>,
    hooked: bool,
    age: u64,
) -> (&'static str, String) {
    if let Some(msg) = hook {
        // Claude's idle reminder isn't a question: it's simply your turn.
        if msg.to_lowercase().contains("waiting for your input") {
            return ("your-turn", String::new());
        }
        return ("waiting", msg.clone());
    }
    if f.turn_ended || (f.stop_reason == "end_turn" && !f.tool_pending) {
        return if age < 3600 {
            ("your-turn", String::new())
        } else {
            ("idle", String::new())
        };
    }
    if f.tool_pending {
        let running = if f.pending_tool.is_empty() {
            "a tool".to_string()
        } else {
            f.pending_tool.clone()
        };
        if age >= 1800 {
            return ("idle", String::new()); // stuck or closed mid-tool
        }
        if !hooked && age >= 10 && may_prompt(f) {
            // Without hooks we can't tell a long command from a prompt.
            return (
                "working",
                format!("Running {running} for {} · may need approval", ago(age)),
            );
        }
        return ("working", format!("Running {running}"));
    }
    if age < 120 {
        ("working", String::new()) // thinking or writing
    } else {
        ("idle", String::new())
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// RFC 3339 "2026-11-27T13:05:01.123Z" -> unix seconds (UTC only).
fn parse_ts(s: &str) -> Option<u64> {
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.trim_end_matches('Z').split(':');
    let (hh, mm) = (
        t.next()?.parse::<i64>().ok()?,
        t.next()?.parse::<i64>().ok()?,
    );
    let ss = t
        .next()?
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse::<i64>()
        .ok()?;
    // Days from civil (Howard Hinnant).
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + hh * 3600 + mm * 60 + ss) as u64)
}

fn profile_of(root: &Path) -> String {
    // root = ~/.claude-sol/projects
    root.parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().trim_start_matches('.').to_string())
        .unwrap_or_default()
}

/// Local day number and weekday name for a unix time.
fn local_day(ts: u64) -> (i64, String) {
    use chrono::{Local, TimeZone};
    let t = Local
        .timestamp_opt(ts as i64, 0)
        .single()
        .unwrap_or_else(Local::now);
    (
        t.date_naive().to_epoch_days() as i64,
        t.format("%a").to_string(),
    )
}

/// 5-hour windows the way Claude's limits work: a window starts at the first
/// message (rounded down to the hour) and lasts 5 hours.
fn current_block(mut ts: Vec<u64>, now: u64) -> Option<(u64, u64)> {
    ts.sort_unstable();
    let mut start: Option<u64> = None;
    for t in ts {
        match start {
            Some(s) if t < s + 5 * 3600 => {}
            _ => start = Some(t - t % 3600),
        }
    }
    start
        .filter(|s| now < s + 5 * 3600)
        .map(|s| (s, s + 5 * 3600))
}

fn short(s: &str, n: usize) -> String {
    let one = s.replace('\n', " ");
    if one.chars().count() <= n {
        one
    } else {
        one.chars().take(n - 1).collect::<String>() + "…"
    }
}

/// One-line summary of a tool call.
fn summarize(name: &str, input: &Value) -> String {
    let s = |k: &str| input[k].as_str().unwrap_or_default();
    let file = |k: &str| {
        Path::new(s(k))
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    short(
        &match name {
            "Bash" => {
                let d = s("description");
                if d.is_empty() {
                    s("command").to_string()
                } else {
                    d.to_string()
                }
            }
            "Read" | "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => file("file_path"),
            "Grep" | "Glob" => s("pattern").to_string(),
            "Task" | "Agent" => s("description").to_string(),
            "WebFetch" => s("url").to_string(),
            "WebSearch" => s("query").to_string(),
            "TodoWrite" => "updated to-dos".to_string(),
            _ => s("description").to_string(),
        },
        90,
    )
}

impl Ai {
    pub fn new() -> Self {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        let mut roots: Vec<PathBuf> = home
            .as_deref()
            .and_then(|h| std::fs::read_dir(h).ok())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".claude"))
            .map(|e| e.path().join("projects"))
            .filter(|p| p.is_dir())
            .collect();
        roots.sort();
        Self {
            roots,
            files: Mutex::new(HashMap::new()),
            cache: Mutex::new(UsageCache::load()),
            uses_gen: Default::default(),
            totals: Mutex::new(None),
            hooks: Mutex::new(HookState::default()),
            overview: watch::Sender::new(AiOverview::default()),
            quota: Mutex::new((vec![], vec![], "off".into())),
        }
    }

    pub fn available(&self) -> bool {
        !self.roots.is_empty()
    }

    /// Claude config dirs (for live limits).
    pub fn config_dirs(&self) -> Vec<(String, PathBuf)> {
        self.roots
            .iter()
            .filter_map(|r| Some((profile_of(r), r.parent()?.to_path_buf())))
            .collect()
    }

    /// Reads new lines from changed session and sub-agent logs: every log
    /// when `walk`, else only the ones that changed lately. Says whether
    /// anything was read.
    fn scan(&self, walk: bool) -> bool {
        let t = now();
        let cutoff = t.saturating_sub(USAGE_FOR.as_secs());
        let mut files = self.files.lock().unwrap();
        let mut cache = self.cache.lock().unwrap();
        let mut changed = false;
        let mut visit = |p: PathBuf, profile: &str, sub: bool, files: &mut HashMap<PathBuf, FileState>| {
            let Ok(meta) = std::fs::metadata(&p) else { return };
            let mtime = meta.modified().ok().and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            if mtime < cutoff {
                return;
            }
            let st = files.entry(p.clone()).or_insert_with(|| {
                // Seen before and unchanged: its usage, without reading it.
                match cache.take(&p, meta.len(), mtime) {
                    Some(uses) => FileState { offset: meta.len(), mtime, cold: true, uses, profile: profile.to_string(), sub, ..Default::default() },
                    None => FileState { profile: profile.to_string(), sub, ..Default::default() },
                }
            });
            if meta.len() < st.offset {
                *st = FileState { profile: profile.to_string(), sub, ..Default::default() }; // rewritten
            }
            if meta.len() > st.offset {
                if st.cold {
                    // Woken up: read it again from the start for its state.
                    *st = FileState { profile: profile.to_string(), sub, ..Default::default() };
                }
                read_new(&p, st);
                changed = true;
                self.uses_gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            st.mtime = mtime;
            if !st.cold && t.saturating_sub(mtime) > SHOW_FOR.as_secs() {
                st.go_cold();
                cache.dirty = true;
            }
        };
        if walk {
            for root in &self.roots {
                let profile = profile_of(root);
                let Ok(projects) = std::fs::read_dir(root) else { continue };
                for proj in projects.flatten() {
                    let Ok(entries) = std::fs::read_dir(proj.path()) else { continue };
                    for e in entries.flatten() {
                        let p = e.path();
                        if p.extension().and_then(|x| x.to_str()) == Some("jsonl") {
                            visit(p, &profile, false, &mut files);
                        } else if p.is_dir() {
                            // <session>/subagents/agent-*.jsonl
                            if let Ok(subs) = std::fs::read_dir(p.join("subagents")) {
                                for s in subs.flatten() {
                                    let sp = s.path();
                                    if sp.extension().and_then(|x| x.to_str()) == Some("jsonl") {
                                        visit(sp, &profile, true, &mut files);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let before = files.len();
            files.retain(|p, f| f.mtime >= cutoff && p.exists());
            changed |= files.len() != before;
            if cache.dirty {
                cache.save(&files);
            }
        } else {
            let hot: Vec<(PathBuf, String, bool)> = files
                .iter()
                .filter(|(_, f)| t.saturating_sub(f.mtime) < HOT_FOR)
                .map(|(p, f)| (p.clone(), f.profile.clone(), f.sub))
                .collect();
            for (p, profile, sub) in hot {
                visit(p, &profile, sub, &mut files);
            }
        }
        changed
    }

    fn session_of(
        &self,
        files: &HashMap<PathBuf, FileState>,
        f: &FileState,
        hooks: &HookState,
        t: u64,
    ) -> AiSession {
        let age = t.saturating_sub(f.last_ts);
        let hook_wait = hooks
            .waiting
            .get(&f.session_id)
            .filter(|(_, at)| *at + 2 >= f.last_ts)
            .map(|(m, _)| m);
        let hooked = hooks.hooked.contains(&f.session_id);
        let (status, detail) = status_of(f, hook_wait, hooked, age);
        let project = Path::new(&f.cwd)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let today: Vec<&Use> = f
            .uses
            .iter()
            .filter(|u| t.saturating_sub(u.ts) < 86_400)
            .collect();
        let agents_running = files
            .values()
            .filter(|a| {
                a.sub
                    && a.session_id == f.session_id
                    && t.saturating_sub(a.last_ts) < 90
                    && !a.turn_ended
            })
            .count()
            .min(255) as u8;
        // Its own turn is over but agents it started are still going.
        let (status, detail) = if agents_running > 0 && status == "your-turn" {
            (
                "working",
                format!(
                    "{agents_running} agent{} working in the background",
                    if agents_running == 1 { "" } else { "s" }
                ),
            )
        } else {
            (status, detail)
        };
        AiSession {
            tool: "claude".into(),
            id: f.session_id.clone(),
            title: if f.title.is_empty() {
                project.clone()
            } else {
                f.title.clone()
            },
            project,
            branch: f.branch.clone(),
            model: f.model.clone(),
            status: status.into(),
            detail,
            last_activity: f.last_ts,
            last_prompt: f.last_prompt.chars().take(140).collect(),
            tokens_today: today.iter().map(|u| u.tokens()).sum(),
            cost_today: today.iter().map(|u| cost(u)).sum(),
            agents_running,
            profile: f.profile.clone(),
        }
    }

    fn build(&self) -> AiOverview {
        let files = self.files.lock().unwrap();
        let hooks = self.hooks.lock().unwrap();
        let t = now();
        let mut sessions: Vec<AiSession> = files
            .values()
            .filter(|f| {
                !f.sub
                    && !f.session_id.is_empty()
                    && t.saturating_sub(f.last_ts) < SHOW_FOR.as_secs()
            })
            .map(|f| self.session_of(&files, f, &hooks, t))
            .collect();
        // Waiting first, then working, then by recency.
        let rank = |s: &str| match s {
            "waiting" => 0,
            "working" => 1,
            "your-turn" => 2,
            _ => 3,
        };
        sessions.sort_by(|a, b| {
            rank(&a.status)
                .cmp(&rank(&b.status))
                .then(b.last_activity.cmp(&a.last_activity))
        });

        // Totals over every log: only redone when usage changed (or a
        // minute passed, for the rolling windows).
        let generation = self.uses_gen.load(std::sync::atomic::Ordering::Relaxed);
        let mut totals = self.totals.lock().unwrap();
        let fresh = totals.as_ref().filter(|x| x.0 == generation && x.1 == t / 60);
        let (today, five, usage) = match fresh {
            Some(x) => (x.2, x.3, x.4.clone()),
            None => {
                let all: Vec<(&str, &Use)> = files
                    .values()
                    .flat_map(|f| f.uses.iter().map(move |u| (f.profile.as_str(), u)))
                    .collect();
                let window = |secs: u64| -> u64 {
                    all.iter()
                        .filter(|(_, u)| t.saturating_sub(u.ts) < secs)
                        .map(|(_, u)| u.tokens())
                        .sum()
                };
                let usage = self.usage(&all, t);
                let (a, b) = (window(86_400), window(5 * 3600));
                *totals = Some((generation, t / 60, a, b, usage.clone()));
                (a, b, usage)
            }
        };
        AiOverview {
            sessions,
            tokens_today: today,
            tokens_5h: five,
            usage,
        }
    }

    fn usage(&self, all: &[(&str, &Use)], t: u64) -> AiUsage {
        let (today, _) = local_day(t);
        let mut u = AiUsage::default();
        let mut models: HashMap<String, AiModelUse> = HashMap::new();
        let mut days: Vec<AiDay> = (0..7)
            .map(|i| AiDay {
                day: local_day(t - (6 - i) * 86_400).1,
                ..Default::default()
            })
            .collect();
        let mut profiles: HashMap<&str, AiProfileUse> = HashMap::new();
        let mut stamps: HashMap<&str, Vec<u64>> = HashMap::new();
        for (p, x) in all {
            let (day, _) = local_day(x.ts);
            let c = cost(x);
            let back = today - day;
            if (0..7).contains(&back) {
                let d = &mut days[(6 - back) as usize];
                d.tokens += x.tokens();
                d.cost += c;
                u.tokens_week += x.tokens();
                u.cost_week += c;
            }
            stamps.entry(p).or_default().push(x.ts);
            let pu = profiles.entry(p).or_insert_with(|| AiProfileUse {
                profile: p.to_string(),
                ..Default::default()
            });
            if back == 0 {
                u.cost_today += c;
                pu.tokens_today += x.tokens();
                pu.cost_today += c;
                let name = x.model.trim_start_matches("claude-").to_string();
                let m = models.entry(name.clone()).or_insert_with(|| AiModelUse {
                    model: name,
                    ..Default::default()
                });
                m.input += x.input;
                m.output += x.output;
                m.cache_read += x.cache_read;
                m.cache_write += x.cache_write;
                m.cost += c;
            }
        }
        for (p, ts) in stamps {
            if let Some(pu) = profiles.get_mut(p) {
                pu.block = current_block(ts, t);
                if let Some((s, _)) = pu.block {
                    let inb: Vec<&&Use> = all
                        .iter()
                        .filter(|(q, x)| *q == p && x.ts >= s)
                        .map(|(_, x)| x)
                        .collect();
                    pu.block_tokens = inb.iter().map(|x| x.tokens()).sum();
                    pu.block_cost = inb.iter().map(|x| cost(x)).sum();
                }
            }
        }
        u.models = models.into_values().filter(|m| m.cost > 0.0).collect();
        u.models.sort_by(|a, b| b.cost.total_cmp(&a.cost));
        u.days = days;
        u.profiles = profiles
            .into_values()
            .filter(|p| p.tokens_today > 0 || p.block.is_some())
            .collect();
        u.profiles
            .sort_by(|a, b| b.cost_today.total_cmp(&a.cost_today));
        let (q, shares, note) = self.quota.lock().unwrap().clone();
        u.quota = q;
        u.shares = shares;
        u.quota_note = note;
        u
    }

    /// Everything about one session: activity, agents, worktrees, tasks.
    pub fn detail(&self, id: &str) -> Option<AiSessionDetail> {
        let files = self.files.lock().unwrap();
        let (path, f) = files.iter().find(|(_, f)| !f.sub && f.session_id == id)?;
        let t = now();
        let mut d = AiSessionDetail {
            id: id.to_string(),
            cwd: f.cwd.clone(),
            permission_mode: f.permission_mode.clone(),
            started: f.first_ts,
            tokens_total: f.uses.iter().map(|u| u.tokens()).sum(),
            cost_total: f.uses.iter().map(cost).sum(),
            prompts: f.prompts.iter().cloned().collect(),
            recent: f.recent.iter().rev().cloned().collect(),
            files: f.files.iter().rev().cloned().collect(),
            todos: f.todos.clone(),
            background: f.background.iter().map(|(_, t)| t.clone()).rev().collect(),
            ..Default::default()
        };
        // Sub-agents: <session>/subagents/agent-<id>.{jsonl,meta.json}
        let dir = path.with_extension("").join("subagents");
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                let p = e.path();
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let Some(aid) = name
                    .strip_prefix("agent-")
                    .and_then(|n| n.strip_suffix(".meta.json"))
                else {
                    continue;
                };
                let meta: Value = std::fs::read(&p)
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or_default();
                let log = files.get(&dir.join(format!("agent-{aid}.jsonl")));
                let last = log.map(|l| l.last_ts).unwrap_or(0);
                let finished = meta["finished"].as_bool() == Some(true);
                let running = !finished && t.saturating_sub(last) < 300;
                d.agents.push(AiAgent {
                    id: aid.to_string(),
                    kind: meta["agentType"].as_str().unwrap_or("agent").to_string(),
                    description: meta["description"].as_str().unwrap_or_default().to_string(),
                    model: meta["model"]
                        .as_str()
                        .unwrap_or_default()
                        .trim_start_matches("claude-")
                        .to_string(),
                    running,
                    background: meta["requestShape"].as_str() == Some("background"),
                    worktree: meta["worktreePath"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    branch: meta["worktreeBranch"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    last_activity: last,
                    current: log
                        .filter(|l| running && l.tool_pending)
                        .map(|l| format!("{}: {}", l.pending_tool, l.pending_summary))
                        .unwrap_or_default(),
                    tokens: log
                        .map(|l| l.uses.iter().map(|u| u.tokens()).sum())
                        .unwrap_or(0),
                });
            }
        }
        d.agents.sort_by(|a, b| {
            b.running
                .cmp(&a.running)
                .then(b.last_activity.cmp(&a.last_activity))
        });
        // Git worktrees of the session's repo.
        if !f.cwd.is_empty()
            && let Ok(out) = std::process::Command::new("git")
                .args(["-C", &f.cwd, "worktree", "list", "--porcelain"])
                .output()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            for (i, block) in text
                .split("\n\n")
                .filter(|b| !b.trim().is_empty())
                .enumerate()
            {
                let mut w = AiWorktree {
                    is_main: i == 0,
                    ..Default::default()
                };
                for line in block.lines() {
                    if let Some(p) = line.strip_prefix("worktree ") {
                        w.path = p.to_string();
                    } else if let Some(b) = line.strip_prefix("branch ") {
                        w.branch = b.trim_start_matches("refs/heads/").to_string();
                    } else if let Some(h) = line.strip_prefix("HEAD ") {
                        w.head = h.chars().take(8).collect();
                    } else if line == "detached" {
                        w.branch = "(detached)".into();
                    }
                }
                w.agent = d
                    .agents
                    .iter()
                    .find(|a| !a.worktree.is_empty() && a.worktree == w.path)
                    .map(|a| a.description.clone())
                    .unwrap_or_default();
                d.worktrees.push(w);
            }
        }
        Some(d)
    }

    /// Claude Code hook event (Notification / Stop / UserPromptSubmit / ...).
    pub fn hook(&self, v: &Value) {
        let Some(id) = v["session_id"].as_str() else {
            return;
        };
        let mut h = self.hooks.lock().unwrap();
        h.hooked.insert(id.to_string());
        match v["hook_event_name"].as_str().unwrap_or_default() {
            "Notification" => {
                let msg = v["message"]
                    .as_str()
                    .unwrap_or("Needs your attention")
                    .to_string();
                h.waiting.insert(id.to_string(), (msg, now()));
            }
            // Anything else means it moved on.
            _ => {
                h.waiting.remove(id);
            }
        }
        drop(h);
        self.overview.send_replace(self.build());
    }

    pub fn spawn(self: std::sync::Arc<Self>) {
        if !self.available() {
            return;
        }
        tokio::spawn(async move {
            let mut n: u32 = 0;
            loop {
                let me = self.clone();
                let walk = n.is_multiple_of(WALK_EVERY);
                n = n.wrapping_add(1);
                let ov = tokio::task::spawn_blocking(move || {
                    let changed = me.scan(walk);
                    // Statuses age with time ("working" → idle): rebuild on
                    // changes, and every walk anyway.
                    (changed || walk).then(|| me.build())
                })
                .await;
                if let Ok(Some(ov)) = ov {
                    self.overview.send_if_modified(|cur| {
                        let changed = *cur != ov;
                        *cur = ov;
                        changed
                    });
                }
                tokio::time::sleep(SCAN_EVERY).await;
            }
        });
    }
}

/// Live subscription limits from Anthropic, for each Claude Code login, when
/// the user turns it on. Uses the login's current access token as-is (never
/// refreshes it: Claude Code owns that) and talks only to api.anthropic.com.
pub fn spawn_quota(hub: std::sync::Arc<crate::hub::Hub>) {
    use std::sync::atomic::Ordering;
    use std::time::Instant;
    // At most every 5 min, only while a phone shows the limits, and never
    // sooner than Anthropic asks after a 429.
    const EVERY: Duration = Duration::from_secs(300);
    tokio::spawn(async move {
        let mut cfg = hub.config.subscribe();
        let mut last: Option<Instant> = None;
        let mut wait_until: Option<Instant> = None;
        let mut was_on = false;
        loop {
            let on = hub.config.borrow().integrations.claude_quota;
            if on != was_on {
                was_on = on;
                last = None;
            }
            let watching = hub.quota_watchers.load(Ordering::Relaxed) > 0;
            let due = last.is_none_or(|t| t.elapsed() >= EVERY) && wait_until.is_none_or(|t| Instant::now() >= t);
            if !on {
                *hub.ai.quota.lock().unwrap() = (vec![], vec![], "off".into());
            } else if hub.offline() {
                // Limits only come from Anthropic: a calm note, fetched again
                // the moment the switch goes off.
                *hub.ai.quota.lock().unwrap() = (vec![], vec![], crate::hub::OFFLINE.into());
                last = None;
            } else if watching && due {
                last = Some(Instant::now());
                let mut all = Vec::new();
                let mut shares = Vec::new();
                let mut notes = Vec::new();
                let mut limited: Option<u64> = None;
                for (profile, dir) in hub.ai.config_dirs() {
                    match fetch_quota(&hub.http, &dir).await {
                        Ok(v) => {
                            let (q, s) = parse_quota(&v);
                            all.extend(q.into_iter().map(|mut x| {
                                x.profile = profile.clone();
                                x
                            }));
                            shares.extend(s.into_iter().map(|mut x| {
                                x.profile = profile.clone();
                                x
                            }));
                        }
                        Err(e) => match e.downcast_ref::<RateLimited>() {
                            Some(RateLimited(secs)) => limited = Some(limited.unwrap_or(0).max(*secs)),
                            None => notes.push(format!("{profile}: {e}")),
                        },
                    }
                }
                let mut q = hub.ai.quota.lock().unwrap();
                if let Some(secs) = limited {
                    // Keep showing the last numbers; try again when allowed.
                    wait_until = Some(Instant::now() + Duration::from_secs(secs));
                    notes.push(format!("Anthropic asked to wait — next update in {} min", secs.div_ceil(60)));
                    if all.is_empty() {
                        all = q.0.clone();
                        shares = q.1.clone();
                    }
                }
                *q = (all, shares, notes.join(" · "));
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(20)) => {}
                _ = hub.quota_wake.notified() => {}
                Ok(()) = cfg.changed() => {}
            }
        }
    });
}

/// Anthropic answered 429: wait this many seconds.
#[derive(Debug)]
struct RateLimited(u64);
impl std::fmt::Display for RateLimited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "rate limited ({} s)", self.0)
    }
}
impl std::error::Error for RateLimited {}

async fn fetch_quota(http: &crate::net::Net, dir: &Path) -> anyhow::Result<Value> {
    let creds: Value = serde_json::from_slice(&std::fs::read(dir.join(".credentials.json"))?)?;
    let o = &creds["claudeAiOauth"];
    let token = o["accessToken"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("not logged in"))?;
    if let Some(exp) = o["expiresAt"].as_u64()
        && exp / 1000 < now()
    {
        anyhow::bail!("login token expired (open Claude Code to refresh it)");
    }
    let r = http
        .get("https://api.anthropic.com/api/oauth/usage")
        .bearer_auth(token)
        .header("anthropic-beta", "oauth-2025-04-20")
        .timeout(Duration::from_secs(20))
        .send()
        .await?;
    if r.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        let secs = r
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(900);
        return Err(RateLimited(secs.clamp(60, 3600)).into());
    }
    if r.status() == reqwest::StatusCode::UNAUTHORIZED {
        anyhow::bail!("login expired (open this Claude Code profile once to refresh it)");
    }
    Ok(r.error_for_status()?.json().await?)
}

/// Limits from Anthropic's usage response: the `limits` list (weekly,
/// per-model weekly like Fable, 5-hour…), else the older `five_hour` /
/// `seven_day*` fields; plus where the week's usage went.
pub fn parse_quota(v: &Value) -> (Vec<AiQuota>, Vec<AiShare>) {
    let ts = |x: &Value| x.as_str().and_then(parse_ts).unwrap_or(0);
    let mut out: Vec<AiQuota> = Vec::new();
    for l in v["limits"].as_array().into_iter().flatten() {
        let Some(pct) = l["percent"].as_f64().or(l["utilization"].as_f64()) else {
            continue;
        };
        let group = match l["group"].as_str().unwrap_or_default() {
            "weekly" => "Week".to_string(),
            "session" | "five_hour" | "5h" => "5-hour".to_string(),
            "daily" => "Today".to_string(),
            g => g.replace('_', " "),
        };
        let scope = &l["scope"];
        let model = scope["model"]["display_name"]
            .as_str()
            .or(scope["model"]["id"].as_str());
        let surface = scope["surface"]["display_name"]
            .as_str()
            .or(scope["surface"].as_str());
        let label = match (model, surface) {
            (Some(m), _) => format!("{group} · {m}"),
            (None, Some(s)) => format!("{group} · {s}"),
            _ => group,
        };
        out.push(AiQuota {
            profile: String::new(),
            label,
            used_pct: pct as f32,
            resets_at: ts(&l["resets_at"]),
        });
    }
    if out.is_empty() {
        let label = |k: &str| match k {
            "five_hour" => "5-hour".to_string(),
            "seven_day" => "Week".to_string(),
            k if k.starts_with("seven_day_") => {
                format!("Week · {}", k["seven_day_".len()..].replace('_', " "))
            }
            k => k.replace('_', " "),
        };
        for (k, x) in v.as_object().into_iter().flatten() {
            if k == "extra_usage" {
                continue;
            }
            if let Some(used) = x["utilization"].as_f64() {
                out.push(AiQuota {
                    profile: String::new(),
                    label: label(k),
                    used_pct: used as f32,
                    resets_at: ts(&x["resets_at"]),
                });
            }
        }
    }
    out.sort_by_key(|q| {
        (
            !q.label.starts_with("5-hour"),
            q.label != "Week",
            q.label.clone(),
        )
    });
    let shares = v["seven_day_breakdown"]["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some(AiShare {
                profile: String::new(),
                name: r["display_name"].as_str()?.to_string(),
                percent_of_limit: r["percent_of_limit"].as_f64()? as f32,
            })
        })
        .filter(|s| s.percent_of_limit > 0.0)
        .collect();
    (out, shares)
}

/// Lines worth parsing (big attachment/API blobs are skipped unparsed).
fn wanted(line: &[u8]) -> bool {
    const KEYS: [&[u8]; 8] = [
        b"\"type\":\"assistant\"",
        b"\"type\":\"user\"",
        b"\"type\":\"system\"",
        b"\"type\":\"ai-title\"",
        b"\"type\":\"last-prompt\"",
        b"\"type\":\"permission-mode\"",
        b"\"queued_command\"",
        b"\"permissionMode\"",
    ];
    let head = &line[..line.len().min(400)];
    KEYS.iter().any(|k| head.windows(k.len()).any(|w| w == *k)) || {
        // "type" may come late in long lines.
        line.len() < 200_000
            && KEYS[..3]
                .iter()
                .any(|k| line.windows(k.len()).any(|w| w == *k))
    }
}

fn read_new(path: &Path, st: &mut FileState) {
    let Ok(mut f) = std::fs::File::open(path) else {
        return;
    };
    if f.seek(SeekFrom::Start(st.offset)).is_err() {
        return;
    }
    // 1 MB at a time: a first look at a huge log doesn't need it all in memory.
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = match f.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        st.offset += n as u64;
        lines_in(st, &buf[..n]);
    }
}

fn lines_in(st: &mut FileState, buf: &[u8]) {
    let mut data = std::mem::take(&mut st.partial);
    data.extend_from_slice(buf);
    let complete = data
        .iter()
        .rposition(|b| *b == b'\n')
        .map(|i| i + 1)
        .unwrap_or(0);
    st.partial = data[complete..].to_vec();
    for line in data[..complete].split(|b| *b == b'\n') {
        if line.is_empty() || !wanted(line) {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        apply(st, &v);
    }
}

fn push_event(st: &mut FileState, at: u64, tool: &str, summary: String) {
    st.recent.push_back(AiEvent {
        at,
        tool: tool.to_string(),
        summary,
    });
    while st.recent.len() > 40 {
        st.recent.pop_front();
    }
}

fn apply(st: &mut FileState, v: &Value) {
    if let Some(m) = v["permissionMode"].as_str() {
        st.permission_mode = m.to_string();
    }
    let side = v["isSidechain"].as_bool() == Some(true) && !st.sub;
    if let Some(id) = v["sessionId"].as_str() {
        st.session_id = id.to_string();
    }
    let ts = v["timestamp"].as_str().and_then(parse_ts);
    if let Some(t) = ts
        && st.first_ts == 0
    {
        st.first_ts = t;
    }
    // Token usage counts everywhere (sub-agents included), once per message.
    if v["type"] == "assistant" {
        let m = &v["message"];
        let u = &m["usage"];
        let x = Use {
            ts: ts.unwrap_or(st.last_ts),
            model: m["model"].as_str().unwrap_or_default().to_string(),
            input: u["input_tokens"].as_u64().unwrap_or(0),
            output: u["output_tokens"].as_u64().unwrap_or(0),
            cache_read: u["cache_read_input_tokens"].as_u64().unwrap_or(0),
            cache_write: u["cache_creation_input_tokens"].as_u64().unwrap_or(0),
        };
        if x.tokens() + x.cache_read > 0 && !x.model.starts_with('<') {
            let key = m["id"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| format!("{}-{}", x.ts, st.uses.len()));
            match st.by_msg.get(&key) {
                Some(&i) => st.uses[i] = x,
                None => {
                    st.by_msg.insert(key, st.uses.len());
                    st.uses.push(x);
                }
            }
            // Keep ~8 days.
            if st.uses.len() > 4000 && st.uses.len().is_multiple_of(500) {
                let cutoff = now().saturating_sub(USAGE_FOR.as_secs());
                st.uses.retain(|u| u.ts >= cutoff);
                st.by_msg.clear();
            }
        }
    }
    // Sub-agent traffic inside a main log doesn't change the session's state.
    if side {
        return;
    }
    if let Some(c) = v["cwd"].as_str() {
        st.cwd = c.to_string();
    }
    if let Some(b) = v["gitBranch"].as_str() {
        st.branch = b.to_string();
    }
    match v["type"].as_str().unwrap_or_default() {
        "ai-title" => {
            if let Some(t) = v["aiTitle"].as_str().or(v["title"].as_str()) {
                st.title = t.to_string();
            }
        }
        "last-prompt" => {
            if let Some(p) = v["lastPrompt"].as_str().or(v["prompt"].as_str()) {
                st.last_prompt = p.replace('\n', " ");
            }
        }
        "attachment" => {
            // Background command finished: <task-notification><task-id>ID…
            let a = &v["attachment"];
            if let Some(p) = a["prompt"].as_str()
                && let Some(id) = p
                    .split("<task-id>")
                    .nth(1)
                    .and_then(|r| r.split("</task-id>").next())
            {
                for (sid, task) in &mut st.background {
                    if sid == id {
                        task.done = true;
                    }
                }
            }
        }
        "system" if v["subtype"] == "turn_duration" => {
            st.turn_ended = true;
            st.tool_pending = false;
            if let Some(t) = ts {
                st.last_ts = st.last_ts.max(t);
            }
        }
        "assistant" => {
            st.turn_ended = false;
            let m = &v["message"];
            if let Some(model) = m["model"].as_str().filter(|m| !m.starts_with('<')) {
                st.model = model.to_string();
            }
            st.stop_reason = m["stop_reason"].as_str().unwrap_or_default().to_string();
            let at = ts.unwrap_or(st.last_ts);
            for c in m["content"].as_array().into_iter().flatten() {
                if c["type"] != "tool_use" {
                    continue;
                }
                let name = c["name"].as_str().unwrap_or_default();
                let input = &c["input"];
                let summary = summarize(name, input);
                st.tool_pending = true;
                st.pending_tool = name.to_string();
                st.pending_summary = summary.clone();
                push_event(st, at, name, summary.clone());
                if matches!(name, "Write" | "Edit" | "MultiEdit" | "NotebookEdit")
                    && let Some(p) = input["file_path"].as_str()
                {
                    st.files.retain(|f| f != p);
                    st.files.push(p.to_string());
                    if st.files.len() > 40 {
                        st.files.remove(0);
                    }
                }
                if name == "TodoWrite" {
                    st.todos = input["todos"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|t| AiTodo {
                            text: t["content"].as_str().unwrap_or_default().to_string(),
                            status: t["status"].as_str().unwrap_or_default().to_string(),
                        })
                        .collect();
                }
                if name == "TaskStop"
                    && let Some(id) = input["task_id"].as_str().or(input["shell_id"].as_str())
                {
                    for (sid, task) in &mut st.background {
                        if sid == id {
                            task.done = true;
                        }
                    }
                }
                if name == "Bash"
                    && input["run_in_background"].as_bool() == Some(true)
                    && let Some(id) = c["id"].as_str()
                {
                    st.bg_pending.insert(id.to_string(), (summary, at));
                }
            }
            if let Some(t) = ts {
                st.last_ts = st.last_ts.max(t);
            }
        }
        "user" => {
            let content = v["message"]["content"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let text: String = content
                .iter()
                .filter(|c| c["type"] == "text")
                .filter_map(|c| c["text"].as_str())
                .collect::<Vec<_>>()
                .join(" ");
            // Background command started: remember its shell id.
            for c in content.iter().filter(|c| c["type"] == "tool_result") {
                let id = c["tool_use_id"].as_str().unwrap_or_default();
                if let Some((desc, at)) = st.bg_pending.remove(id) {
                    let body = c["content"].to_string();
                    let shell = body
                        .split("with ID: ")
                        .nth(1)
                        .map(|r| {
                            r.chars()
                                .take_while(|c| c.is_ascii_alphanumeric())
                                .collect::<String>()
                        })
                        .unwrap_or_default();
                    st.background.push((
                        shell,
                        AiTask {
                            description: desc,
                            started: at,
                            done: false,
                        },
                    ));
                    if st.background.len() > 20 {
                        st.background.remove(0);
                    }
                }
            }
            if text.starts_with("[Request interrupted") {
                // Esc: the turn is over.
                st.turn_ended = true;
                st.tool_pending = false;
            } else if content.iter().any(|c| c["type"] == "tool_result") {
                st.tool_pending = false;
            } else if v["isMeta"].as_bool() != Some(true) {
                let typed = v["message"]["content"]
                    .as_str()
                    .map(String::from)
                    .or((!text.is_empty()).then_some(text));
                if let Some(t) = typed.filter(|t| !t.starts_with('<')) {
                    // A typed prompt: a new turn starts.
                    st.last_prompt = t.replace('\n', " ");
                    st.prompts.push_back(short(&t, 300));
                    while st.prompts.len() > 5 {
                        st.prompts.pop_front();
                    }
                    st.tool_pending = false;
                    st.turn_ended = false;
                    st.stop_reason.clear();
                }
            }
            if let Some(t) = ts {
                st.last_ts = st.last_ts.max(t);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_timestamps() {
        assert_eq!(parse_ts("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_ts("2026-11-27T13:05:01.123Z"), Some(1795784701));
    }

    #[test]
    fn tracks_session_state() {
        let mut st = FileState::default();
        let lines = [
            r#"{"type":"ai-title","sessionId":"s1","aiTitle":"Fix login"}"#,
            r#"{"type":"user","sessionId":"s1","cwd":"/home/u/proj","gitBranch":"main","timestamp":"2026-11-27T10:00:00Z","message":{"role":"user","content":"make tests pass"}}"#,
            r#"{"type":"assistant","sessionId":"s1","timestamp":"2026-11-27T10:00:05Z","message":{"model":"claude-x","stop_reason":"tool_use","content":[{"type":"tool_use"}],"usage":{"input_tokens":10,"output_tokens":20}}}"#,
        ];
        for l in lines {
            apply(&mut st, &serde_json::from_str(l).unwrap());
        }
        assert_eq!(st.title, "Fix login");
        assert_eq!(st.last_prompt, "make tests pass");
        assert!(st.tool_pending);
        assert_eq!(st.uses.len(), 1);
        assert_eq!(
            (st.uses[0].ts, st.uses[0].tokens()),
            (parse_ts("2026-11-27T10:00:05Z").unwrap(), 30)
        );
        apply(&mut st, &serde_json::from_str(r#"{"type":"user","timestamp":"2026-11-27T10:00:09Z","message":{"content":[{"type":"tool_result"}]}}"#).unwrap());
        assert!(!st.tool_pending);
    }

    fn state(lines: &[&str]) -> FileState {
        let mut st = FileState::default();
        for l in lines {
            apply(&mut st, &serde_json::from_str(l).unwrap());
        }
        st
    }

    const PROMPT: &str = r#"{"type":"user","sessionId":"s","timestamp":"2026-11-27T10:00:00Z","message":{"content":"build it"}}"#;
    const BASH: &str = r#"{"type":"assistant","sessionId":"s","timestamp":"2026-11-27T10:00:05Z","message":{"stop_reason":"tool_use","content":[{"type":"tool_use","name":"Bash"}]}}"#;

    #[test]
    fn long_commands_in_bypass_mode_are_working_not_waiting() {
        let st = state(&[
            r#"{"type":"permission-mode","permissionMode":"bypassPermissions","sessionId":"s"}"#,
            PROMPT,
            BASH,
        ]);
        assert_eq!(
            status_of(&st, None, false, 300),
            ("working", "Running Bash".into())
        );
    }

    #[test]
    fn default_mode_without_hooks_hints_but_does_not_claim_waiting() {
        let st = state(&[PROMPT, BASH]);
        let (s, d) = status_of(&st, None, false, 120);
        assert_eq!(s, "working");
        assert!(d.contains("may need approval"), "{d}");
        // Reading never prompts.
        let st = state(&[
            PROMPT,
            r#"{"type":"assistant","sessionId":"s","timestamp":"2026-11-27T10:00:05Z","message":{"stop_reason":"tool_use","content":[{"type":"tool_use","name":"Read"}]}}"#,
        ]);
        assert_eq!(status_of(&st, None, false, 120).1, "Running Read");
    }

    #[test]
    fn hooks_are_exact() {
        let st = state(&[PROMPT, BASH]);
        let ask = "Claude needs your permission to use Bash".to_string();
        assert_eq!(
            status_of(&st, Some(&ask), true, 30),
            ("waiting", ask.clone())
        );
        let idle = "Claude is waiting for your input".to_string();
        assert_eq!(status_of(&st, Some(&idle), true, 30).0, "your-turn");
        // Hooked but no notification: a long command is just working.
        assert_eq!(
            status_of(&st, None, true, 120),
            ("working", "Running Bash".into())
        );
    }

    #[test]
    fn turn_end_and_interrupts() {
        let done = state(&[
            PROMPT,
            BASH,
            r#"{"type":"user","timestamp":"2026-11-27T10:00:09Z","message":{"content":[{"type":"tool_result"}]}}"#,
            r#"{"type":"system","subtype":"turn_duration","timestamp":"2026-11-27T10:00:12Z"}"#,
        ]);
        assert_eq!(status_of(&done, None, false, 30).0, "your-turn");
        let esc = state(&[
            PROMPT,
            BASH,
            r#"{"type":"user","timestamp":"2026-11-27T10:00:09Z","message":{"content":[{"type":"text","text":"[Request interrupted by user for tool use]"}]}}"#,
        ]);
        assert_eq!(status_of(&esc, None, false, 30).0, "your-turn");
        // Sub-agent tool calls don't make the main session look busy.
        let side = state(&[
            PROMPT,
            r#"{"type":"system","subtype":"turn_duration","timestamp":"2026-11-27T10:00:12Z"}"#,
            r#"{"type":"assistant","isSidechain":true,"timestamp":"2026-11-27T10:00:13Z","message":{"stop_reason":"tool_use","content":[{"type":"tool_use","name":"Bash"}]}}"#,
        ]);
        assert_eq!(status_of(&side, None, false, 5).0, "your-turn");
    }

    #[test]
    fn usage_counted_once_per_message_with_costs() {
        let line = |block: &str, out: u64| {
            format!(
                r#"{{"type":"assistant","sessionId":"s","timestamp":"2026-11-27T10:00:05Z","message":{{"id":"msg_1","model":"claude-opus-5-5","stop_reason":"tool_use","content":[{{"type":"{block}"}}],"usage":{{"input_tokens":1000,"output_tokens":{out},"cache_read_input_tokens":100000,"cache_creation_input_tokens":2000}}}}}}"#
            )
        };
        let st = state(&[
            &line("thinking", 10),
            &line("text", 20),
            &line("tool_use", 500),
        ]);
        assert_eq!(st.uses.len(), 1, "three lines of one reply = one message");
        assert_eq!(st.uses[0].output, 500, "last line has the final count");
        // 1000*4 + 500*20 + 100000*0.2 + 2000*4*1.25 = 4000+10000+20000+10000 = 44000 µ$
        assert!((cost(&st.uses[0]) - 0.044).abs() < 1e-9);
        assert_eq!(price("claude-opus-5").0, 5.0, "opus-5 is not opus-5-5");
        assert_eq!(price("claude-opus-5-5").0, 4.0);
    }

    #[test]
    fn five_hour_blocks() {
        let h = 3600;
        let t0 = 1_800_000_000 - 1_800_000_000 % h; // on the hour
        assert_eq!(
            current_block(vec![t0 + 600, t0 + 2 * h], t0 + 3 * h),
            Some((t0, t0 + 5 * h))
        );
        // A gap of 5h+ starts a new block.
        assert_eq!(
            current_block(vec![t0 + 600, t0 + 6 * h + 30], t0 + 7 * h),
            Some((t0 + 6 * h, t0 + 11 * h))
        );
        assert_eq!(current_block(vec![t0], t0 + 6 * h), None, "expired");
    }

    #[test]
    fn background_tasks_and_activity() {
        let st = state(&[
            PROMPT,
            r#"{"type":"assistant","sessionId":"s","timestamp":"2026-11-27T10:00:05Z","message":{"stop_reason":"tool_use","content":[{"type":"tool_use","id":"tu1","name":"Bash","input":{"command":"cargo test","description":"Run tests","run_in_background":true}}]}}"#,
            r#"{"type":"user","timestamp":"2026-11-27T10:00:06Z","message":{"content":[{"type":"tool_result","tool_use_id":"tu1","content":"Command running in background with ID: b123abc. Output is being written to: /tmp/x"}]}}"#,
            r#"{"type":"assistant","sessionId":"s","timestamp":"2026-11-27T10:00:07Z","message":{"stop_reason":"tool_use","content":[{"type":"tool_use","id":"tu2","name":"Edit","input":{"file_path":"/p/src/main.rs"}}]}}"#,
        ]);
        assert_eq!(st.background.len(), 1);
        assert_eq!(
            (st.background[0].0.as_str(), st.background[0].1.done),
            ("b123abc", false)
        );
        assert_eq!(st.files, vec!["/p/src/main.rs".to_string()]);
        assert_eq!(st.recent.back().unwrap().summary, "main.rs");
        let mut st = st;
        apply(&mut st, &serde_json::from_str(r#"{"type":"attachment","attachment":{"type":"queued_command","prompt":"<task-notification>\n<task-id>b123abc</task-id>\n<status>completed</status>"}}"#).unwrap());
        assert!(st.background[0].1.done);
    }

    #[test]
    fn quota_response() {
        // Current shape: a `limits` list with per-model scopes.
        let v: Value = serde_json::from_str(r#"{"five_hour":null,"seven_day":{"utilization":39.0,"resets_at":"2026-12-01T16:00:00.170075+00:00"},
            "limits":[{"kind":"weekly_all","group":"weekly","percent":39,"resets_at":"2026-12-01T16:00:00.170075+00:00","scope":null},
                      {"kind":"weekly_scoped","group":"weekly","percent":6,"resets_at":"2026-12-01T16:00:00+00:00","scope":{"model":{"id":null,"display_name":"Fable"},"surface":null}}],
            "seven_day_breakdown":{"rows":[{"key":"claude_code","display_name":"Claude Code","percent":80,"percent_of_limit":31},
                                           {"key":"chat","display_name":"Chats","percent":0,"percent_of_limit":0}]}}"#).unwrap();
        let (q, s) = parse_quota(&v);
        assert_eq!(
            q.iter()
                .map(|x| (x.label.as_str(), x.used_pct))
                .collect::<Vec<_>>(),
            [("Week", 39.0), ("Week · Fable", 6.0)]
        );
        assert_eq!(q[0].resets_at, parse_ts("2026-12-01T16:00:00Z").unwrap());
        assert_eq!(s.len(), 1);
        assert_eq!(
            (s[0].name.as_str(), s[0].percent_of_limit),
            ("Claude Code", 31.0)
        );
        // Older shape.
        let v: Value = serde_json::from_str(r#"{"five_hour":{"utilization":23.0,"resets_at":"2026-11-27T20:00:00+00:00"},"seven_day":{"utilization":61.5,"resets_at":"2026-11-30T08:00:00Z"},"seven_day_opus":{"utilization":12,"resets_at":null},"extra_usage":{"utilization":0.0}}"#).unwrap();
        let (q, _) = parse_quota(&v);
        assert_eq!(
            q.iter().map(|x| x.label.as_str()).collect::<Vec<_>>(),
            ["5-hour", "Week", "Week · opus"]
        );
    }
}
