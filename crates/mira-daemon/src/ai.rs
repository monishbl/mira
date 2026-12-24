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
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

/// Without inotify (other systems, or when it fails): stat the logs that
/// changed lately this often, and walk every folder every `WALK_EVERY` looks.
/// Only stat calls unless a log grew.
const SCAN_EVERY: Duration = Duration::from_secs(3);
const WALK_EVERY: u32 = 10; // scans
/// A log changed within this long is "hot" (checked on every poll).
const HOT_FOR: u64 = 15 * 60;
/// With inotify: walk every folder anyway this often, in case an event was
/// missed (a watch couldn't be added, a race while a folder was created…).
const SAFETY_WALK: Duration = Duration::from_secs(300);
/// Statuses age with time ("working" → idle, "Running Bash for 2m"): the
/// overview is rebuilt this often even when no log changed.
const REBUILD_EVERY: Duration = Duration::from_secs(30);
/// Claude streams a reply line by line: wait this long after the first
/// write so a burst is read in one go, and leave this gap between scans.
/// While sessions are busy that is one scan (and totals rebuild) every 2 s
/// at most: quicker than the old 3 s poll, and no busier.
const SETTLE: Duration = Duration::from_millis(300);
const SCAN_GAP: Duration = Duration::from_millis(1700);
/// How often saved log states are brought up to date (each is rewritten
/// only when it is `SAVE_AFTER` s or `SAVE_BYTES` behind: a restart then
/// re-reads at most that much of a log).
const SAVE_EVERY: Duration = Duration::from_secs(60);
const SAVE_AFTER: u64 = 300;
const SAVE_BYTES: u64 = 8 << 20;
/// Bytes before the resume point kept to check that a log is still the
/// file we read (not rewritten in place) before reading on.
const TAIL: usize = 64;
/// Read size: a first look at a huge log doesn't need it all in memory.
const CHUNK: usize = 1 << 20;
/// Saved state format; anything else is ignored (and read again).
const RECORD_V: u32 = 1;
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

/// Everything learnt from one log, saved across restarts so a start reads
/// only what was appended since (see `Ai::save`).
#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct FileState {
    /// Bytes read, a trailing partial line included. Saved as the resume
    /// point (`done`) instead.
    #[serde(skip)]
    offset: u64,
    /// Last modified (unix secs), at the last look.
    mtime: u64,
    /// Device and inode at the last look (0: unknown). Another file under
    /// the same name is read again from the start.
    dev: u64,
    ino: u64,
    /// The last bytes before the resume point, compared with the file
    /// before reading on: a log rewritten in place is read from the start.
    tail: Vec<u8>,
    /// Only `uses` is known (taken over from the old usage cache): read it
    /// again from the start once it changes, for the rest.
    lite: bool,
    /// Compared with the file since it was loaded from disk.
    #[serde(skip)]
    verified: bool,
    /// Resume point and time (unix secs, 0: never) of the last save.
    #[serde(skip)]
    saved_done: u64,
    #[serde(skip)]
    saved_at: u64,
    #[serde(skip)]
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
    #[serde(with = "use_rows")]
    uses: Vec<Use>,
    /// Message id (hashed: 8 bytes instead of a 30-byte string per reply)
    /// → its entry in `uses`.
    #[serde(with = "msg_index")]
    by_msg: HashMap<u64, usize>,
    recent: VecDeque<AiEvent>,
    files: Vec<String>,
    todos: Vec<AiTodo>,
    /// Background shells: (shell id, task).
    background: Vec<(String, AiTask)>,
    /// tool_use id → description, for background commands awaiting their id.
    bg_pending: HashMap<String, (String, u64)>,
}

impl FileState {
    fn new(profile: &str, sub: bool, id: (u64, u64)) -> Self {
        Self {
            profile: profile.to_string(),
            sub,
            dev: id.0,
            ino: id.1,
            verified: true,
            ..Default::default()
        }
    }

    /// Where reading resumes after a restart: the end of the last whole line.
    fn done(&self) -> u64 {
        self.offset - self.partial.len() as u64
    }
}

/// Uses saved as rows (`[ts, model, input, output, cache read, cache
/// write]`): half the size of objects, and most of a saved state.
mod use_rows {
    use super::Use;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[Use], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(
            v.iter()
                .map(|u| (u.ts, &u.model, u.input, u.output, u.cache_read, u.cache_write)),
        )
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Use>, D::Error> {
        let rows = Vec::<(u64, String, u64, u64, u64, u64)>::deserialize(d)?;
        Ok(rows
            .into_iter()
            .map(|(ts, model, input, output, cache_read, cache_write)| Use {
                ts,
                model,
                input,
                output,
                cache_read,
                cache_write,
            })
            .collect())
    }
}

/// `by_msg` saved as `[[hash, index], …]` in index order.
mod msg_index {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::collections::HashMap;

    pub fn serialize<S: Serializer>(m: &HashMap<u64, usize>, s: S) -> Result<S::Ok, S::Error> {
        let mut v: Vec<(u64, usize)> = m.iter().map(|(k, i)| (*k, *i)).collect();
        v.sort_unstable_by_key(|x| x.1);
        s.collect_seq(v)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<HashMap<u64, usize>, D::Error> {
        Ok(Vec::<(u64, usize)>::deserialize(d)?.into_iter().collect())
    }
}

/// FNV-1a: a stable hash (std's may change between Rust releases, and these
/// are saved).
fn fnv(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325, |h, x| {
        (h ^ *x as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

/// One saved log state, in `<cache>/mira/ai-logs/<hash of path>.json`: one
/// file per log, so a save rewrites only the logs that moved on.
#[derive(serde::Serialize)]
struct RecordOut<'a> {
    v: u32,
    path: &'a Path,
    done: u64,
    st: &'a FileState,
}

#[derive(serde::Deserialize)]
struct RecordIn {
    v: u32,
    path: PathBuf,
    done: u64,
    st: FileState,
}

/// The usage cache of earlier versions (`ai-usage.json`): token usage of
/// logs untouched for a while, valid while size and mtime are unchanged.
#[derive(serde::Deserialize)]
struct OldCachedLog {
    len: u64,
    mtime: u64,
    uses: Vec<Use>,
}

/// Usage generation, minute, tokens today, tokens in 5 h, the breakdown.
type Totals = (u64, u64, u64, u64, AiUsage);

/// A log to look at.
struct Log {
    path: PathBuf,
    profile: String,
    sub: bool,
}

/// What the scanner should look at next (filled by the inotify thread).
#[derive(Default)]
struct Pending {
    /// Every folder (an event was lost, or watching failed).
    walk: bool,
    /// Watching stopped working: poll instead.
    poll: bool,
    /// Folders whose logs came or went: (folder, root index).
    dirs: HashSet<(PathBuf, usize)>,
    /// Logs that changed: path → (root index, sub-agent log).
    logs: HashMap<PathBuf, (usize, bool)>,
}

/// One scan's work.
#[derive(Default)]
struct Job {
    walk: bool,
    /// Logs that changed lately (polling mode).
    hot: bool,
    dirs: Vec<(PathBuf, usize)>,
    logs: Vec<Log>,
}

/// How to bring a log's state up to date.
enum Plan {
    /// Unchanged.
    Skip,
    /// Check `tail` ends at `done`, then read on from `offset`.
    Resume { offset: u64, done: u64, tail: Vec<u8> },
    /// Read it from the start.
    Fresh,
}

/// Size, mtime and (device, inode) of a file.
struct Stat {
    len: u64,
    mtime: u64,
    id: (u64, u64),
}

fn stat(meta: &std::fs::Metadata) -> Stat {
    #[cfg(unix)]
    let id = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    #[cfg(not(unix))]
    let id = (0, 0);
    Stat {
        len: meta.len(),
        mtime: meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs()),
        id,
    }
}

/// [stat] of the file at `path`, with its identity on every OS.
fn stat_path(path: &Path) -> std::io::Result<Stat> {
    #[cfg(windows)]
    return stat_file(&File::open(path)?);
    #[cfg(not(windows))]
    std::fs::metadata(path).map(|m| stat(&m))
}

/// [stat] of an open file. Windows keeps a file's identity (volume serial,
/// file index) out of `Metadata`: it's asked through the handle, so a log
/// replaced by a rename is told apart from one that grew.
fn stat_file(f: &File) -> std::io::Result<Stat> {
    #[allow(unused_mut)]
    let mut s = stat(&f.metadata()?);
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
        let mut i = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: a valid handle, owned by `f`, for the length of the call.
        if unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut i) }.is_ok() {
            s.id = (u64::from(i.dwVolumeSerialNumber), (u64::from(i.nFileIndexHigh) << 32) | u64::from(i.nFileIndexLow));
        }
    }
    Ok(s)
}

fn is_jsonl(p: &Path) -> bool {
    p.extension().and_then(|x| x.to_str()) == Some("jsonl")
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
    /// Profile of each root: "claude", "claude-sol"…
    profiles: Vec<String>,
    /// Where log states are kept across restarts (`~/.cache/mira`), so a
    /// start reads only what was appended meanwhile, not gigabytes of logs.
    store: Option<PathBuf>,
    files: Mutex<HashMap<PathBuf, FileState>>,
    /// Saved states whose log wasn't under its name at start, by (device,
    /// inode): taken over if the log turns up elsewhere in the first walk.
    orphans: Mutex<HashMap<(u64, u64), (PathBuf, FileState)>>,
    /// The old usage cache was found: removed once its usage is saved anew.
    old_cache: std::sync::atomic::AtomicBool,
    /// Logs and folders that changed (inotify), and the scanner's wake-up.
    pending: Mutex<Pending>,
    wake: tokio::sync::Notify,
    /// Bytes read from logs (their tails too, when checking them).
    bytes_read: AtomicU64,
    /// Bumped whenever token usage changes (the totals are reused otherwise).
    uses_gen: AtomicU64,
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

/// Local day number of a unix time (`local_day` without the name).
fn local_day_num(ts: u64) -> i64 {
    use chrono::{Local, TimeZone};
    Local
        .timestamp_opt(ts as i64, 0)
        .single()
        .unwrap_or_else(Local::now)
        .date_naive()
        .to_epoch_days() as i64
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
        let store = directories::BaseDirs::new().map(|d| d.cache_dir().join("mira"));
        Self::with(roots, store)
    }

    fn with(roots: Vec<PathBuf>, store: Option<PathBuf>) -> Self {
        Self {
            profiles: roots.iter().map(|r| profile_of(r)).collect(),
            roots,
            store,
            files: Mutex::new(HashMap::new()),
            orphans: Mutex::new(HashMap::new()),
            old_cache: Default::default(),
            pending: Mutex::new(Pending::default()),
            wake: tokio::sync::Notify::new(),
            bytes_read: AtomicU64::new(0),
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

    fn records(&self) -> Option<PathBuf> {
        self.store.as_ref().map(|s| s.join("ai-logs"))
    }

    fn record_name(log: &Path) -> String {
        format!("{:016x}.json", fnv(log.as_os_str().as_encoded_bytes()))
    }

    fn delete_record(&self, log: &Path) {
        if let Some(dir) = self.records() {
            let _ = std::fs::remove_file(dir.join(Self::record_name(log)));
        }
    }

    /// Saved log states, before the first walk (and, once, the usage cache
    /// of earlier versions).
    fn load(&self) {
        let Some(store) = &self.store else { return };
        let t = now();
        let mut files = HashMap::new();
        let mut orphans = HashMap::new();
        let dir = store.join("ai-logs");
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            let name = e.file_name();
            let rec = (p.extension().and_then(|x| x.to_str()) == Some("json"))
                .then(|| std::fs::read(&p).ok())
                .flatten()
                .and_then(|b| serde_json::from_slice::<RecordIn>(&b).ok())
                .filter(|r| r.v == RECORD_V && *Self::record_name(&r.path) == *name);
            // Unreadable, another format, or a save cut short (.tmp).
            let Some(rec) = rec else {
                let _ = std::fs::remove_file(&p);
                continue;
            };
            let mut st = rec.st;
            st.offset = rec.done;
            st.saved_done = rec.done;
            st.saved_at = t;
            st.verified = false;
            if rec.path.exists() {
                files.insert(rec.path, st);
            } else if st.ino != 0 {
                orphans.insert((st.dev, st.ino), (rec.path, st));
            } else {
                let _ = std::fs::remove_file(&p);
            }
        }
        let old = store.join("ai-usage.json");
        if let Some(entries) = std::fs::read(&old)
            .ok()
            .and_then(|b| serde_json::from_slice::<HashMap<PathBuf, OldCachedLog>>(&b).ok())
        {
            self.old_cache.store(true, Ordering::Relaxed);
            for (p, c) in entries {
                files.entry(p).or_insert_with(|| FileState {
                    offset: c.len,
                    mtime: c.mtime,
                    lite: true,
                    uses: c.uses,
                    ..Default::default()
                });
            }
        } else if old.exists() {
            let _ = std::fs::remove_file(&old);
        }
        *self.files.lock().unwrap() = files;
        *self.orphans.lock().unwrap() = orphans;
    }

    /// Writes the log states that moved on (`all`: every one not saved
    /// yet, for shutdown), each to its own file, atomically (tmp + rename).
    /// Serialized under the lock, written without it.
    pub fn save(&self, all: bool) {
        let Some(dir) = self.records() else { return };
        let t = now();
        let out: Vec<(PathBuf, Vec<u8>)> = {
            let mut files = self.files.lock().unwrap();
            files
                .iter_mut()
                .filter(|(_, f)| {
                    let behind = f.done().abs_diff(f.saved_done);
                    f.saved_at == 0
                        || (behind > 0
                            && (all
                                || t.saturating_sub(f.saved_at) >= SAVE_AFTER
                                || behind >= SAVE_BYTES))
                })
                .filter_map(|(p, f)| {
                    let rec = RecordOut {
                        v: RECORD_V,
                        path: p,
                        done: f.done(),
                        st: f,
                    };
                    let b = serde_json::to_vec(&rec).ok()?;
                    f.saved_done = f.done();
                    f.saved_at = t;
                    Some((p.clone(), b))
                })
                .collect()
        };
        if out.is_empty() {
            return;
        }
        let _ = std::fs::create_dir_all(&dir);
        for (p, b) in out {
            let path = dir.join(Self::record_name(&p));
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, b).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
        if self.old_cache.swap(false, Ordering::Relaxed)
            && let Some(store) = &self.store
        {
            // Its usage is in the new records now.
            let _ = std::fs::remove_file(store.join("ai-usage.json"));
        }
    }

    /// Logs in a project folder (and its sessions' `subagents/`), or in one
    /// `subagents/` folder.
    fn walk_dir(&self, dir: &Path, root: usize, out: &mut Vec<Log>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let profile = &self.profiles[root];
        let subs = dir.file_name().is_some_and(|n| n == "subagents");
        for e in entries.flatten() {
            let p = e.path();
            if is_jsonl(&p) {
                out.push(Log { path: p, profile: profile.clone(), sub: subs });
            } else if !subs && p.is_dir() {
                // <session>/subagents/agent-*.jsonl
                for s in std::fs::read_dir(p.join("subagents")).into_iter().flatten().flatten() {
                    let sp = s.path();
                    if is_jsonl(&sp) {
                        out.push(Log { path: sp, profile: profile.clone(), sub: true });
                    }
                }
            }
        }
    }

    /// Brings the logs of `job` up to date (and forgets logs that are gone
    /// or too old). No lock is held while reading or listing folders. Says
    /// whether anything changed.
    fn scan(&self, job: Job) -> bool {
        let started = Instant::now();
        let t = now();
        let cutoff = t.saturating_sub(USAGE_FOR.as_secs());
        let mut logs = job.logs;
        if job.walk {
            for (i, root) in self.roots.iter().enumerate() {
                for proj in std::fs::read_dir(root).into_iter().flatten().flatten() {
                    self.walk_dir(&proj.path(), i, &mut logs);
                }
            }
        }
        for (dir, root) in &job.dirs {
            self.walk_dir(dir, *root, &mut logs);
        }
        if job.hot {
            let files = self.files.lock().unwrap();
            logs.extend(
                files
                    .iter()
                    .filter(|(_, f)| t.saturating_sub(f.mtime) < HOT_FOR)
                    .map(|(p, f)| Log { path: p.clone(), profile: f.profile.clone(), sub: f.sub }),
            );
        }
        logs.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        logs.dedup_by(|a, b| a.path == b.path);

        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut gone: HashSet<PathBuf> = HashSet::new();
        let mut todo: Vec<(Log, Stat)> = Vec::new();
        for log in logs {
            match stat_path(&log.path) {
                Ok(s) => {
                    seen.insert(log.path.clone());
                    if s.mtime >= cutoff {
                        todo.push((log, s));
                    }
                }
                Err(_) => {
                    gone.insert(log.path);
                }
            }
        }
        // Most recent first: the sessions on screen are ready first.
        todo.sort_by_key(|a| std::cmp::Reverse(a.1.mtime));
        let mut changed = false;
        let (mut last_pub, mut last_save) = (started, started);
        let mut on_screen = true;
        for (log, s) in todo {
            if on_screen && t.saturating_sub(s.mtime) >= SHOW_FOR.as_secs() {
                on_screen = false;
                // A long first read: show the sessions before the old logs.
                if changed && started.elapsed() > Duration::from_millis(300) {
                    self.publish();
                    last_pub = Instant::now();
                }
            }
            changed |= self.visit(&log, &s);
            if changed && last_pub.elapsed() > Duration::from_secs(2) {
                self.publish();
                last_pub = Instant::now();
            }
            if last_save.elapsed() > Duration::from_secs(10) {
                // Keep what a long first read has done so far.
                self.save(false);
                last_save = Instant::now();
            }
        }

        let mut removed = Vec::new();
        {
            let scope: Vec<&PathBuf> = job.dirs.iter().map(|(d, _)| d).collect();
            let mut files = self.files.lock().unwrap();
            files.retain(|p, f| {
                let unseen = !seen.contains(p);
                let keep = f.mtime >= cutoff
                    && !gone.contains(p)
                    && !(unseen && (job.walk || scope.iter().any(|d| p.starts_with(d))));
                if !keep {
                    removed.push(p.clone());
                }
                keep
            });
        }
        if job.walk {
            // Saved states whose log never turned up.
            let orphans = std::mem::take(&mut *self.orphans.lock().unwrap());
            for (p, _) in orphans.into_values() {
                self.delete_record(&p);
            }
        }
        for p in &removed {
            self.delete_record(p);
        }
        if !removed.is_empty() {
            self.uses_gen.fetch_add(1, Ordering::Relaxed);
            changed = true;
        }
        changed
    }

    /// Brings one log's state up to date. Says whether anything was read.
    fn visit(&self, log: &Log, s: &Stat) -> bool {
        let mut stale = None;
        let plan = {
            let mut files = self.files.lock().unwrap();
            match files.get_mut(&log.path) {
                Some(st) => {
                    if st.profile != log.profile {
                        st.profile = log.profile.clone();
                    }
                    st.sub = log.sub;
                    plan_for(st, s)
                }
                None => {
                    // Moved here (the folder was renamed)? Carry on with it.
                    let orphan = (s.id != (0, 0))
                        .then(|| self.orphans.lock().unwrap().remove(&s.id))
                        .flatten();
                    match orphan {
                        Some((old, mut st)) => {
                            st.profile = log.profile.clone();
                            st.sub = log.sub;
                            st.saved_at = 0; // saved under its new name
                            let plan = plan_for(&st, s);
                            files.insert(log.path.clone(), st);
                            stale = Some(old);
                            plan
                        }
                        None => Plan::Fresh,
                    }
                }
            }
        };
        if let Some(old) = stale {
            self.delete_record(&old);
        }
        let touch = |files: &mut HashMap<PathBuf, FileState>| {
            if let Some(st) = files.get_mut(&log.path) {
                st.mtime = s.mtime;
                st.verified = true;
                (st.dev, st.ino) = s.id;
            }
        };
        match plan {
            Plan::Skip => {
                touch(&mut self.files.lock().unwrap());
                false
            }
            Plan::Fresh => self.read_fresh(log, s),
            Plan::Resume { offset, done, tail } => {
                let Ok(mut f) = File::open(&log.path) else {
                    return false;
                };
                let same = stat_file(&f).is_ok_and(|n| n.id == s.id);
                if !same || !self.tail_matches(&mut f, done, &tail) {
                    return self.read_fresh(log, s);
                }
                let n = self.read_from(&mut f, offset, s, |chunk| {
                    if let Some(st) = self.files.lock().unwrap().get_mut(&log.path) {
                        lines_in(st, chunk);
                    }
                });
                touch(&mut self.files.lock().unwrap());
                if n > 0 {
                    self.uses_gen.fetch_add(1, Ordering::Relaxed);
                }
                n > 0
            }
        }
    }

    /// Reads a log from the start into a new state (out of the map, so no
    /// lock is held meanwhile; the old state stays on screen until then).
    fn read_fresh(&self, log: &Log, s: &Stat) -> bool {
        let mut st = FileState::new(&log.profile, log.sub, s.id);
        if let Ok(mut f) = File::open(&log.path) {
            if let Ok(n) = stat_file(&f) {
                (st.dev, st.ino) = n.id; // what is actually read
            }
            self.read_from(&mut f, 0, s, |chunk| lines_in(&mut st, chunk));
        }
        st.mtime = s.mtime;
        self.files.lock().unwrap().insert(log.path.clone(), st);
        self.uses_gen.fetch_add(1, Ordering::Relaxed);
        true
    }

    /// Does the file still hold `tail` just before `done`?
    fn tail_matches(&self, f: &mut File, done: u64, tail: &[u8]) -> bool {
        if tail.is_empty() {
            return true; // nothing read yet
        }
        let mut b = vec![0; tail.len()];
        let ok = f.seek(SeekFrom::Start(done - tail.len() as u64)).is_ok()
            && f.read_exact(&mut b).is_ok();
        self.bytes_read.fetch_add(b.len() as u64, Ordering::Relaxed);
        ok && b == tail
    }

    /// Reads `f` from `from` to its end, a chunk at a time. Returns the
    /// bytes read.
    fn read_from(&self, f: &mut File, from: u64, s: &Stat, mut each: impl FnMut(&[u8])) -> u64 {
        if f.seek(SeekFrom::Start(from)).is_err() {
            return 0;
        }
        let ahead = s.len.saturating_sub(from);
        // Small appends get a small buffer (most reads are a few lines).
        let mut buf = vec![0u8; (ahead as usize).clamp(16 << 10, CHUNK)];
        let mut total = 0u64;
        loop {
            match f.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    total += n as u64;
                    each(&buf[..n]);
                }
            }
        }
        self.bytes_read.fetch_add(total, Ordering::Relaxed);
        #[cfg(target_os = "linux")]
        if now().saturating_sub(s.mtime) > SHOW_FOR.as_secs() && total > CHUNK as u64 {
            // An old log read once (first start): don't let it push the
            // user's files out of the page cache.
            use std::os::fd::AsRawFd;
            unsafe { libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
        }
        total
    }

    fn publish(&self) {
        let ov = self.build();
        self.overview.send_if_modified(|cur| {
            let changed = *cur != ov;
            *cur = ov;
            changed
        });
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
        drop(totals);
        // The limits are not part of the cached totals: they change on their
        // own (a fetch, a rate limit) and show as soon as they do.
        let mut usage = usage;
        let (q, shares, note) = self.quota.lock().unwrap().clone();
        usage.quota = q;
        usage.shares = shares;
        usage.quota_note = note;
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
        // The local day of each minute, looked up once: replies come many a
        // minute, and the time zone lookup is most of a rebuild otherwise
        // (offsets change on whole minutes).
        let mut minute_day: HashMap<u64, i64> = HashMap::new();
        for (p, x) in all {
            let day = *minute_day
                .entry(x.ts / 60)
                .or_insert_with(|| local_day_num(x.ts));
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
        u
    }

    /// Sets the live limits and their note; true if they changed (then
    /// [`Ai::republish`] puts them on screen at once).
    pub fn set_quota(&self, v: (Vec<AiQuota>, Vec<AiShare>, String)) -> bool {
        let mut q = self.quota.lock().unwrap();
        if *q == v {
            return false;
        }
        *q = v;
        true
    }

    /// Rebuilds the overview now (the limits changed: they must not wait
    /// for the next scan).
    pub fn republish(&self) {
        self.publish();
    }

    /// Everything about one session: activity, agents, worktrees, tasks.
    /// The lock is held only to copy state out: meta files and git run
    /// without it.
    /// The folder session `id` works in.
    pub fn cwd(&self, id: &str) -> Option<String> {
        self.files.lock().unwrap().values().find(|f| !f.sub && f.session_id == id).map(|f| f.cwd.clone()).filter(|c| !c.is_empty())
    }

    pub fn detail(&self, id: &str) -> Option<AiSessionDetail> {
        let t = now();
        let (path, mut d) = {
            let files = self.files.lock().unwrap();
            let (path, f) = files.iter().find(|(_, f)| !f.sub && f.session_id == id)?;
            let d = AiSessionDetail {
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
            (path.clone(), d)
        };
        // Sub-agents: <session>/subagents/agent-<id>.{jsonl,meta.json}
        let dir = path.with_extension("").join("subagents");
        let mut metas: Vec<(String, Value)> = Vec::new();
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
                metas.push((aid.to_string(), meta));
            }
        }
        {
            let files = self.files.lock().unwrap();
            for (aid, meta) in metas {
                let log = files.get(&dir.join(format!("agent-{aid}.jsonl")));
                let last = log.map(|l| l.last_ts).unwrap_or(0);
                let finished = meta["finished"].as_bool() == Some(true);
                let running = !finished && t.saturating_sub(last) < 300;
                d.agents.push(AiAgent {
                    id: aid,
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
        if !d.cwd.is_empty()
            && let Ok(out) = std::process::Command::new("git")
                .args(["-C", &d.cwd, "worktree", "list", "--porcelain"])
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

    /// Saves every log state that isn't saved yet (call at shutdown; the
    /// scanner also saves on its own every `SAVE_EVERY`).
    pub fn persist(&self) {
        self.save(true);
    }

    /// The scanner: inotify wakes it when a log changes (Linux); elsewhere,
    /// or if watching fails, it polls with stat calls.
    pub fn spawn(self: std::sync::Arc<Self>) {
        if !self.available() {
            return;
        }
        tokio::spawn(async move {
            // Watch before the first walk, so nothing written meanwhile is
            // missed.
            let me = self.clone();
            let mut watching = tokio::task::spawn_blocking(move || {
                #[cfg(target_os = "linux")]
                let ok = inotify::start(me.clone());
                #[cfg(not(target_os = "linux"))]
                let ok = false;
                me.load();
                ok
            })
            .await
            .unwrap_or(false);
            let mut job = Job {
                walk: true,
                ..Default::default()
            };
            let mut n: u32 = 0;
            let mut last_walk = Instant::now();
            let mut last_build = Instant::now();
            let mut last_save = Instant::now();
            let mut woke = false;
            loop {
                let walk = job.walk;
                let rebuild = walk || last_build.elapsed() >= REBUILD_EVERY;
                let save = last_save.elapsed() >= SAVE_EVERY;
                let me = self.clone();
                let built = tokio::task::spawn_blocking(move || {
                    let changed = me.scan(job);
                    // Statuses age with time ("working" → idle): rebuild on
                    // changes, and every so often anyway.
                    let build = changed || rebuild;
                    if build {
                        me.publish();
                    }
                    if save {
                        me.save(false);
                    }
                    build
                })
                .await
                .unwrap_or(false);
                let now = Instant::now();
                if walk {
                    last_walk = now;
                }
                if built {
                    last_build = now;
                }
                if save {
                    last_save = now;
                }
                if watching {
                    if woke {
                        // The rest of a burst is read together next time.
                        tokio::time::sleep(SCAN_GAP).await;
                    }
                    let next = (last_walk + SAFETY_WALK)
                        .min(last_build + REBUILD_EVERY)
                        .min(last_save + SAVE_EVERY);
                    woke = tokio::select! {
                        _ = self.wake.notified() => true,
                        _ = tokio::time::sleep_until(next.into()) => false,
                    };
                    if woke {
                        tokio::time::sleep(SETTLE).await;
                    }
                    let p = std::mem::take(&mut *self.pending.lock().unwrap());
                    if p.poll {
                        tracing::warn!("Claude Code logs: inotify stopped; polling instead");
                        watching = false;
                    }
                    job = Job {
                        walk: p.walk || p.poll || last_walk.elapsed() >= SAFETY_WALK,
                        hot: false,
                        dirs: p.dirs.into_iter().collect(),
                        logs: p
                            .logs
                            .into_iter()
                            .map(|(path, (root, sub))| Log {
                                path,
                                profile: self.profiles[root].clone(),
                                sub,
                            })
                            .collect(),
                    };
                } else {
                    tokio::time::sleep(SCAN_EVERY).await;
                    n = n.wrapping_add(1);
                    job = Job {
                        walk: n.is_multiple_of(WALK_EVERY),
                        hot: true,
                        ..Default::default()
                    };
                }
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
            let mut changed = false;
            if !on {
                changed = hub.ai.set_quota((vec![], vec![], "off".into()));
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
                if let Some(secs) = limited {
                    // Keep showing the last numbers; try again when allowed.
                    wait_until = Some(Instant::now() + Duration::from_secs(secs));
                    notes.push(format!("Anthropic asked to wait — next update in {} min", secs.div_ceil(60)));
                    if all.is_empty() {
                        let q = hub.ai.quota.lock().unwrap();
                        all = q.0.clone();
                        shares = q.1.clone();
                    }
                }
                changed = hub.ai.set_quota((all, shares, notes.join(" · ")));
            }
            if changed {
                let ai = hub.ai.clone();
                let _ = tokio::task::spawn_blocking(move || ai.republish()).await;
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

/// How to bring a log's state up to date, from its state and a fresh stat.
fn plan_for(st: &FileState, s: &Stat) -> Plan {
    let same = st.ino == 0 || s.id == (0, 0) || (st.dev, st.ino) == s.id;
    if st.lite {
        // From the old usage cache: valid while size and mtime are as
        // cached; once it changes, all of it is read for the rest.
        let unchanged = same && s.len == st.offset && (st.verified || s.mtime == st.mtime);
        return if unchanged { Plan::Skip } else { Plan::Fresh };
    }
    if !same || s.len < st.offset {
        return Plan::Fresh; // replaced, or truncated
    }
    if s.len > st.offset || !st.verified {
        // Appended to (or just loaded: check it's still the same file).
        Plan::Resume {
            offset: st.offset,
            done: st.done(),
            tail: st.tail.clone(),
        }
    } else {
        Plan::Skip
    }
}

/// The last `TAIL` bytes of `parts` joined.
fn last_bytes(parts: &[&[u8]]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(TAIL);
    for p in parts.iter().rev() {
        let need = TAIL - out.len();
        if need == 0 {
            break;
        }
        let take = &p[p.len().saturating_sub(need)..];
        out.splice(0..0, take.iter().copied());
    }
    out
}

/// Does `hay` contain `"type":"assistant"`, `"type":"user"` or
/// `"type":"system"`? One SIMD search for `"type":"` (instead of three
/// byte-by-byte window scans), then a look at what follows.
fn has_main_type(hay: &[u8]) -> bool {
    static TYPE: std::sync::LazyLock<memchr::memmem::Finder<'static>> =
        std::sync::LazyLock::new(|| memchr::memmem::Finder::new(b"\"type\":\""));
    TYPE.find_iter(hay).any(|i| {
        let rest = &hay[i + 8..];
        rest.starts_with(b"assistant\"") || rest.starts_with(b"user\"") || rest.starts_with(b"system\"")
    })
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
    // Every key starts with a quote: only look at quotes.
    let in_head = memchr::memchr_iter(b'"', head).any(|i| KEYS.iter().any(|k| head[i..].starts_with(k)));
    // "type" may come late in long lines.
    in_head || (line.len() < 200_000 && has_main_type(line))
}

/// Applies the whole lines in `buf` (the next bytes of the log); a line cut
/// at the end waits in `partial` for the rest. Linear in the bytes, however
/// long a line is.
fn lines_in(st: &mut FileState, buf: &[u8]) {
    st.offset += buf.len() as u64;
    let Some(last) = memchr::memrchr(b'\n', buf) else {
        st.partial.extend_from_slice(buf);
        return;
    };
    let carried = std::mem::take(&mut st.partial);
    let mut rest = &buf[..=last];
    // The bytes just before the new resume point (`done`).
    st.tail = last_bytes(&[&st.tail, &carried, rest]);
    if !carried.is_empty() {
        let nl = memchr::memchr(b'\n', rest).unwrap_or(last);
        let mut line = carried;
        line.extend_from_slice(&rest[..nl]);
        one_line(st, &line);
        rest = &rest[nl + 1..];
    }
    let mut start = 0;
    for nl in memchr::memchr_iter(b'\n', rest) {
        one_line(st, &rest[start..nl]);
        start = nl + 1;
    }
    st.partial = buf[last + 1..].to_vec();
}

fn one_line(st: &mut FileState, line: &[u8]) {
    if line.is_empty() || !wanted(line) {
        return;
    }
    // A tool result's text matters only for a background command's id.
    let Some(v) = parse_line(line, !st.bg_pending.is_empty()) else {
        return;
    };
    apply(st, &v);
}

/// Parses a log line into a `Value` holding only what `apply` reads (tool
/// results, file contents and thinking are checked, not kept: they are
/// most of the bytes). Accepts and rejects exactly the lines
/// `serde_json::from_slice` does: the skipped parts go through the same
/// parser, only nothing is built from them.
fn parse_line(line: &[u8], keep_results: bool) -> Option<Value> {
    use serde::de::DeserializeSeed;
    let mut de = serde_json::Deserializer::from_slice(line);
    let v = Prune(Shape::Line, keep_results).deserialize(&mut de).ok()?;
    de.end().ok()?;
    Some(v)
}

/// Where a value sits in a log line.
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Line,
    Attachment,
    Message,
    /// `message.content`: a string, or a list of items.
    Content,
    /// One item of `message.content`.
    Item,
    /// Not read: parsed, dropped.
    Skip,
}

enum Keep {
    All,
    Part(Shape),
    No,
}

/// What `apply` reads under `key` of an object at `shape`.
fn keep(shape: Shape, key: &str, results: bool) -> Keep {
    match (shape, key) {
        (
            Shape::Line,
            "permissionMode" | "isSidechain" | "sessionId" | "timestamp" | "type" | "cwd"
            | "gitBranch" | "aiTitle" | "title" | "lastPrompt" | "prompt" | "subtype" | "isMeta",
        ) => Keep::All,
        (Shape::Line, "attachment") => Keep::Part(Shape::Attachment),
        (Shape::Line, "message") => Keep::Part(Shape::Message),
        (Shape::Attachment, "prompt") => Keep::All,
        (Shape::Message, "model" | "stop_reason" | "id" | "usage") => Keep::All,
        (Shape::Message, "content") => Keep::Part(Shape::Content),
        (Shape::Item, "type" | "text" | "name" | "id" | "tool_use_id" | "input") => Keep::All,
        (Shape::Item, "content") if results => Keep::All,
        _ => Keep::No,
    }
}

/// Builds the pruned `Value` (anything `apply` can't tell from what it
/// reads, e.g. an object where a string was expected, becomes `null`).
struct Prune(Shape, bool);

impl<'de> serde::de::DeserializeSeed<'de> for Prune {
    type Value = Value;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for Prune {
    type Value = Value;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("JSON")
    }
    fn visit_bool<E>(self, _: bool) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_str<E>(self, s: &str) -> Result<Value, E> {
        Ok(if self.0 == Shape::Content {
            Value::String(s.to_string())
        } else {
            Value::Null
        })
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(self)
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        if self.0 == Shape::Content {
            let mut out = Vec::new();
            while let Some(v) = seq.next_element_seed(Prune(Shape::Item, self.1))? {
                out.push(v);
            }
            return Ok(Value::Array(out));
        }
        while seq.next_element_seed(Prune(Shape::Skip, self.1))?.is_some() {}
        Ok(Value::Null)
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        if matches!(self.0, Shape::Content | Shape::Skip) {
            while map
                .next_entry_seed(Prune(Shape::Skip, self.1), Prune(Shape::Skip, self.1))?
                .is_some()
            {}
            return Ok(Value::Null);
        }
        let mut out = serde_json::Map::new();
        while let Some(k) = map.next_key::<String>()? {
            // A repeated key replaces the first, as in a `Value`.
            match keep(self.0, &k, self.1) {
                Keep::All => {
                    out.insert(k, map.next_value::<Value>()?);
                }
                Keep::Part(s) => {
                    out.insert(k, map.next_value_seed(Prune(s, self.1))?);
                }
                Keep::No => {
                    map.next_value_seed(Prune(Shape::Skip, self.1))?;
                }
            }
        }
        Ok(Value::Object(out))
    }
}

/// Watching the logs with inotify (instead of polling): a thread blocks on
/// the inotify descriptor and tells the scanner which logs changed, so an
/// idle desktop costs no wake-ups and a busy session is read within a
/// second.
///
/// Watched: each `projects/` root (new project folders), each project
/// folder (its session logs; new session folders), each session folder
/// (only for `subagents/` appearing) and each `subagents/` folder.
#[cfg(target_os = "linux")]
mod inotify {
    use super::{Ai, Pending};
    use std::collections::HashMap;
    use std::ffi::{CString, OsStr};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Root,
        Project,
        Session,
        Subagents,
    }

    /// Logs written, created, moved or deleted.
    const LOGS: u32 = libc::IN_MODIFY
        | libc::IN_CLOSE_WRITE
        | libc::IN_CREATE
        | libc::IN_MOVED_TO
        | libc::IN_DELETE
        | libc::IN_MOVED_FROM;
    /// Folders created, moved or deleted.
    const DIRS: u32 = libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_DELETE | libc::IN_MOVED_FROM;

    struct Watcher {
        fd: i32,
        wds: HashMap<i32, (Kind, PathBuf, usize)>,
        /// A watch couldn't be added (e.g. the user's watch limit).
        failed: bool,
    }

    /// Starts watching `ai`'s roots. False when inotify can't cover them
    /// all (the caller polls instead).
    pub(super) fn start(ai: Arc<Ai>) -> bool {
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
        if fd < 0 {
            return false;
        }
        let mut w = Watcher {
            fd,
            wds: HashMap::new(),
            failed: false,
        };
        for (i, r) in ai.roots.iter().enumerate() {
            w.add_tree(Kind::Root, r, i);
        }
        if w.failed {
            tracing::warn!("Claude Code logs: can't watch every folder (inotify limit?); polling");
            unsafe { libc::close(fd) };
            return false;
        }
        std::thread::Builder::new()
            .name("mira-ai-watch".into())
            .spawn(move || w.run(&ai))
            .is_ok()
    }

    impl Watcher {
        fn add(&mut self, kind: Kind, dir: &Path, root: usize) -> bool {
            let mask = match kind {
                Kind::Root | Kind::Session => DIRS,
                Kind::Project | Kind::Subagents => LOGS,
            } | libc::IN_ONLYDIR;
            let Ok(c) = CString::new(dir.as_os_str().as_bytes()) else {
                return false;
            };
            let wd = unsafe { libc::inotify_add_watch(self.fd, c.as_ptr(), mask) };
            if wd < 0 {
                let e = std::io::Error::last_os_error().raw_os_error();
                // Gone already, or not a folder: nothing to watch.
                if !matches!(e, Some(libc::ENOENT) | Some(libc::ENOTDIR)) {
                    self.failed = true;
                }
                return false;
            }
            self.wds.insert(wd, (kind, dir.to_path_buf(), root));
            true
        }

        /// Watches a folder and the ones below it that hold logs.
        fn add_tree(&mut self, kind: Kind, dir: &Path, root: usize) {
            if !self.add(kind, dir, root) {
                return;
            }
            let child = match kind {
                Kind::Root => Kind::Project,
                Kind::Project => Kind::Session,
                Kind::Session => Kind::Subagents,
                Kind::Subagents => return,
            };
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if kind == Kind::Session && e.file_name() != "subagents" {
                    continue;
                }
                let p = e.path();
                if p.is_dir() {
                    self.add_tree(child, &p, root);
                }
            }
        }

        fn run(mut self, ai: &Ai) {
            // Room for many events per read (each is 16 bytes + a name).
            let mut buf = vec![0u8; 64 << 10];
            loop {
                let n = unsafe { libc::read(self.fd, buf.as_mut_ptr().cast(), buf.len()) };
                if n < 0 {
                    if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    ai.pending.lock().unwrap().poll = true;
                    ai.wake.notify_one();
                    return;
                }
                let n = n as usize;
                let mut p = ai.pending.lock().unwrap();
                let mut i = 0;
                while i + 16 <= n {
                    let word = |at: usize| u32::from_ne_bytes(buf[i + at..i + at + 4].try_into().unwrap());
                    let (wd, mask, len) = (word(0) as i32, word(4), word(12) as usize);
                    let end = (i + 16 + len).min(n);
                    let name = &buf[i + 16..end];
                    let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
                    self.event(wd, mask, name, &mut p);
                    i = end;
                }
                if self.failed {
                    p.poll = true;
                }
                drop(p);
                ai.wake.notify_one();
                if self.failed {
                    unsafe { libc::close(self.fd) };
                    return;
                }
            }
        }

        fn event(&mut self, wd: i32, mask: u32, name: &[u8], p: &mut Pending) {
            if mask & libc::IN_Q_OVERFLOW != 0 {
                p.walk = true; // events were lost
                return;
            }
            if mask & libc::IN_IGNORED != 0 {
                self.wds.remove(&wd);
                return;
            }
            let Some((kind, dir, root)) = self.wds.get(&wd).cloned() else {
                return;
            };
            let path = dir.join(OsStr::from_bytes(name));
            let created = mask & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0;
            if mask & libc::IN_ISDIR != 0 {
                // Which folder to look through for logs that came or went.
                let look = match kind {
                    Kind::Root => {
                        if created {
                            self.add_tree(Kind::Project, &path, root);
                        }
                        Some(path)
                    }
                    Kind::Project => {
                        if created {
                            self.add_tree(Kind::Session, &path, root);
                        }
                        // A new session folder has no agents yet; one moved
                        // in or deleted may.
                        let subs = path.join("subagents");
                        (!created || subs.is_dir()).then_some(subs)
                    }
                    Kind::Session if name == b"subagents" => {
                        if created {
                            self.add_tree(Kind::Subagents, &path, root);
                        }
                        Some(path)
                    }
                    _ => None,
                };
                if let Some(d) = look {
                    p.dirs.insert((d, root));
                }
            } else if matches!(kind, Kind::Project | Kind::Subagents) && super::is_jsonl(&path) {
                p.logs.insert(path, (root, kind == Kind::Subagents));
            }
        }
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
            let key = match m["id"].as_str() {
                Some(id) => fnv(id.as_bytes()),
                None => fnv(format!("{}-{}", x.ts, st.uses.len()).as_bytes()),
            };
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

    // ---- The incremental scanner ----

    /// The scanner before it went incremental: `wanted` and `lines_in` as
    /// they were (whole `Value` per line), to check the new one against.
    mod old {
        use super::super::*;

        pub fn wanted(line: &[u8]) -> bool {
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
                line.len() < 200_000
                    && KEYS[..3]
                        .iter()
                        .any(|k| line.windows(k.len()).any(|w| w == *k))
            }
        }

        /// The whole log at once, as a first look used to read it.
        pub fn full_read(data: &[u8], profile: &str, sub: bool) -> FileState {
            let mut st = FileState {
                profile: profile.into(),
                sub,
                ..Default::default()
            };
            let complete = data.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
            for line in data[..complete].split(|b| *b == b'\n') {
                if line.is_empty() || !wanted(line) {
                    continue;
                }
                let Ok(v) = serde_json::from_slice::<Value>(line) else {
                    continue;
                };
                apply(&mut st, &v);
            }
            st.offset = data.len() as u64;
            st.partial = data[complete..].to_vec();
            st
        }
    }

    /// What a state says (everything `build`/`detail` read), comparable.
    fn said(st: &FileState) -> Value {
        let mut v = serde_json::to_value(st).unwrap();
        for k in ["dev", "ino", "tail", "mtime"] {
            v.as_object_mut().unwrap().remove(k);
        }
        v["offset"] = st.offset.into();
        v["partial"] = String::from_utf8_lossy(&st.partial).into();
        v
    }

    /// An overview with costs rounded: sums of floats over a HashMap come
    /// out in its (random) order, so the last bit differs between instances
    /// (as it always did between restarts).
    fn rounded(ov: &AiOverview) -> Value {
        fn walk(v: &mut Value) {
            match v {
                Value::Number(n) if n.is_f64() => {
                    *v = ((n.as_f64().unwrap() * 1e9).round() / 1e9).into();
                }
                Value::Array(a) => a.iter_mut().for_each(walk),
                Value::Object(o) => o.values_mut().for_each(walk),
                _ => {}
            }
        }
        let mut v = serde_json::to_value(ov).unwrap();
        walk(&mut v);
        v
    }

    fn iso(ts: u64) -> String {
        chrono::DateTime::from_timestamp(ts as i64, 0)
            .unwrap()
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string()
    }

    /// A session log: prompts, replies split over several lines (one
    /// usage each), tools, a background command, sub-agent traffic, an
    /// interrupted turn, noise lines and a big tool result.
    fn fixture(session: &str, t0: u64, turns: usize) -> String {
        let mut out = String::new();
        let mut l = |s: String| {
            out.push_str(&s);
            out.push('\n');
        };
        l(format!(r#"{{"type":"permission-mode","permissionMode":"acceptEdits","sessionId":"{session}"}}"#));
        l(format!(r#"{{"type":"ai-title","sessionId":"{session}","aiTitle":"Speed up the scanner"}}"#));
        for i in 0..turns {
            let t = t0 + i as u64 * 60;
            l(format!(r#"{{"parentUuid":null,"isSidechain":false,"cwd":"/home/u/proj","sessionId":"{session}","gitBranch":"main","message":{{"role":"user","content":"turn {i}: make it fast"}},"type":"user","timestamp":"{}"}}"#, iso(t)));
            for (k, block) in ["thinking", "text", "tool_use"].iter().enumerate() {
                l(format!(r#"{{"isSidechain":false,"sessionId":"{session}","message":{{"id":"msg_{session}_{i}","model":"claude-opus-5-5","stop_reason":"tool_use","content":[{{"type":"{block}","thinking":"{}","id":"tu{i}","name":"Bash","input":{{"command":"cargo test","description":"Run tests {i}","run_in_background":{}}}}}],"usage":{{"input_tokens":{},"output_tokens":{},"cache_read_input_tokens":5000,"cache_creation_input_tokens":300}}}},"type":"assistant","timestamp":"{}"}}"#,
                    "x".repeat(200), i % 3 == 0, 10 + i, 20 * (k + 1), iso(t + 2)));
            }
            let big = "y".repeat(if i % 4 == 1 { 300_000 } else { 3_000 });
            l(format!(r#"{{"isSidechain":false,"sessionId":"{session}","message":{{"role":"user","content":[{{"tool_use_id":"tu{i}","type":"tool_result","content":"Command running in background with ID: bg{i}x. {big}"}}]}},"type":"user","timestamp":"{}"}}"#, iso(t + 5)));
            l(format!(r#"{{"type":"api-request-blob","blob":"{}"}}"#, "z".repeat(5000)));
            l(format!(r#"{{"isSidechain":true,"sessionId":"{session}","message":{{"id":"side_{i}","model":"claude-haiku-5-5","content":[{{"type":"tool_use","name":"Grep"}}],"usage":{{"input_tokens":3,"output_tokens":4}}}},"type":"assistant","timestamp":"{}"}}"#, iso(t + 6)));
            l(format!(r#"{{"type":"assistant","sessionId":"{session}","timestamp":"{}","message":{{"id":"msg_e_{i}","model":"claude-opus-5-5","stop_reason":"tool_use","content":[{{"type":"tool_use","id":"te{i}","name":"Edit","input":{{"file_path":"/home/u/proj/src/f{i}.rs"}}}},{{"type":"tool_use","name":"TodoWrite","input":{{"todos":[{{"content":"step {i}","status":"in_progress"}}]}}}}],"usage":{{"input_tokens":1,"output_tokens":2}}}}}}"#, iso(t + 7)));
            if i % 5 == 4 {
                l(format!(r#"{{"type":"user","sessionId":"{session}","timestamp":"{}","message":{{"content":[{{"type":"text","text":"[Request interrupted by user]"}}]}}}}"#, iso(t + 8)));
            } else {
                l(format!(r#"{{"type":"system","subtype":"turn_duration","sessionId":"{session}","timestamp":"{}"}}"#, iso(t + 9)));
            }
            l(format!(r#"{{"type":"attachment","attachment":{{"type":"queued_command","prompt":"<task-notification><task-id>bg{i}x</task-id>"}}}}"#));
            l(format!(r#"{{"type":"last-prompt","sessionId":"{session}","lastPrompt":"turn {i}\nmake it fast"}}"#));
        }
        // A line cut short (being written).
        out.push_str(&format!(r#"{{"type":"user","sessionId":"{session}","timestamp":"{}""#, iso(t0)));
        out
    }

    #[test]
    fn new_wanted_matches_old() {
        let lines: Vec<Vec<u8>> = vec![
            br#"{"type":"user"}"#.to_vec(),
            br#"{"type":"usera"}"#.to_vec(),
            br#"{"type": "user"}"#.to_vec(),
            br#"{"permissionMode":"plan"}"#.to_vec(),
            br#"{"x":"queued_command"}"#.to_vec(),
            br#"{"attachment":{"type":"queued_command"}}"#.to_vec(),
            // A key straddling the 400-byte head.
            format!(r#"{{"a":"{}","type":"ai-title"}}"#, "q".repeat(380)).into_bytes(),
            format!(r#"{{"a":"{}","type":"system"}}"#, "q".repeat(5000)).into_bytes(),
            format!(r#"{{"a":"{}","type":"system"}}"#, "q".repeat(200_000)).into_bytes(),
            format!(r#"{{"type":"assistant","a":"{}"}}"#, "q".repeat(200_000)).into_bytes(),
            br#"""""type":"user""#.to_vec(),
            b"".to_vec(),
            b"\"".to_vec(),
        ];
        for l in &lines {
            assert_eq!(wanted(l), old::wanted(l), "{}", String::from_utf8_lossy(&l[..l.len().min(80)]));
        }
        for l in fixture("s", 1_800_000_000, 6).lines() {
            assert_eq!(wanted(l.as_bytes()), old::wanted(l.as_bytes()), "{l}");
        }
    }

    #[test]
    fn pruned_lines_apply_like_whole_ones() {
        let odd = [
            // Repeated keys: the last one counts.
            r#"{"type":"user","type":"assistant","message":{"id":"a","usage":{"input_tokens":5},"usage":{"input_tokens":7},"model":"m"},"timestamp":"2026-11-27T10:00:00Z"}"#,
            r#"{"type":"assistant","message":"not an object","timestamp":"2026-11-27T10:00:00Z"}"#,
            r#"{"type":"user","message":{"content":{"weird":1}},"timestamp":"2026-11-27T10:00:00Z"}"#,
            r#"{"type":"user","message":{"content":["str",1,null,{"type":"text","text":"hi"}]},"timestamp":"2026-11-27T10:00:01Z"}"#,
            r#"{"type":"attachment","attachment":"text"}"#,
            r#"["type","user"]"#,
            r#""type""#,
            // Rejected by serde_json: a lone surrogate, in a part we skip.
            r#"{"type":"assistant","message":{"id":"b","model":"m","usage":{"output_tokens":9},"content":[{"type":"thinking","thinking":"\ud83d"}]},"timestamp":"2026-11-27T10:00:02Z"}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"bad \x"}]}}"#,
            r#"{"type":"user"} trailing"#,
            r#"{"type":"assistant","message":{"id":"c","model":"m","usage":{"output_tokens":1e999}}}"#,
        ];
        for keep in [false, true] {
            for l in odd {
                let full = serde_json::from_str::<Value>(l).ok();
                let pruned = parse_line(l.as_bytes(), keep);
                assert_eq!(full.is_some(), pruned.is_some(), "{l}");
                if let (Some(a), Some(b)) = (full, pruned) {
                    let (mut x, mut y) = (FileState::default(), FileState::default());
                    apply(&mut x, &a);
                    apply(&mut y, &b);
                    assert_eq!(said(&x), said(&y), "{l}");
                }
            }
        }
    }

    #[test]
    fn chunked_reads_match_one_read() {
        let data = fixture("s1", now() - 7200, 12).into_bytes();
        let want = said(&old::full_read(&data, "claude", false));
        for chunk in [1usize, 7, 100, 4096, 300_001, data.len()] {
            let mut st = FileState::new("claude", false, (0, 0));
            for c in data.chunks(chunk) {
                lines_in(&mut st, c);
            }
            assert_eq!(said(&st), want, "chunk {chunk}");
            // The tail is what precedes the resume point.
            let done = st.done() as usize;
            assert_eq!(st.tail, data[done.saturating_sub(TAIL)..done]);
        }
    }

    /// A scratch folder laid out like `~/.claude/projects`, removed on drop.
    struct Sandbox(PathBuf);

    impl Sandbox {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("mira-ai-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(d.join(".claude/projects/-home-u-proj/s1/subagents")).unwrap();
            Self(d)
        }
        fn root(&self) -> PathBuf {
            self.0.join(".claude/projects")
        }
        fn log(&self) -> PathBuf {
            self.root().join("-home-u-proj/s1.jsonl")
        }
        fn agent(&self) -> PathBuf {
            self.root().join("-home-u-proj/s1/subagents/agent-a1.jsonl")
        }
        fn ai(&self) -> Ai {
            Ai::with(vec![self.root()], Some(self.0.join("cache")))
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn walk() -> Job {
        Job {
            walk: true,
            ..Default::default()
        }
    }

    fn append(p: &Path, s: &str) {
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(p)
            .unwrap()
            .write_all(s.as_bytes())
            .unwrap();
    }

    fn read(ai: &Ai) -> u64 {
        ai.bytes_read.load(Ordering::Relaxed)
    }

    fn state_of(ai: &Ai, p: &Path) -> Value {
        said(&ai.files.lock().unwrap()[p])
    }

    /// The limits are not cached with the totals: a new note shows the
    /// moment the quota loop says so, not when the minute turns.
    #[test]
    fn limits_show_at_once_not_with_the_cached_totals() {
        let sb = Sandbox::new("quota");
        append(&sb.log(), &fixture("s1", now() - 7200, 4));
        let ai = sb.ai();
        ai.scan(walk());
        const NOTE: &str = "Anthropic asked to wait";
        assert!(ai.set_quota((vec![], vec![], NOTE.into())));
        ai.republish();
        assert_eq!(ai.overview.borrow().usage.quota_note, NOTE);
        assert!(!ai.set_quota((vec![], vec![], NOTE.into())), "unchanged");
        // Fresh numbers (same usage, same minute: the totals are reused).
        assert!(ai.set_quota((vec![AiQuota { label: "5h".into(), ..Default::default() }], vec![], String::new())));
        ai.republish();
        let u = ai.overview.borrow().usage.clone();
        assert_eq!(u.quota_note, "");
        assert_eq!(u.quota.len(), 1);
    }

    #[test]
    fn appends_are_read_from_where_reading_stopped() {
        let sb = Sandbox::new("append");
        let all = fixture("s1", now() - 7200, 10);
        let cut = all.len() / 2;
        append(&sb.log(), &all[..cut]);
        let ai = sb.ai();
        assert!(ai.scan(walk()));
        assert_eq!(read(&ai), cut as u64);
        append(&sb.log(), &all[cut..]);
        let before = read(&ai);
        let job = Job {
            logs: vec![Log { path: sb.log(), profile: "claude".into(), sub: false }],
            ..Default::default()
        };
        assert!(ai.scan(job));
        // The new bytes, and the few before them that are checked.
        assert_eq!(read(&ai) - before, (all.len() - cut + TAIL) as u64);
        assert_eq!(state_of(&ai, &sb.log()), said(&old::full_read(all.as_bytes(), "claude", false)));
        // Nothing new: nothing read.
        let before = read(&ai);
        assert!(!ai.scan(walk()));
        assert_eq!(read(&ai), before);
    }

    #[test]
    fn truncated_or_replaced_logs_are_read_again() {
        let sb = Sandbox::new("rotate");
        let a = fixture("s1", now() - 7200, 6);
        append(&sb.log(), &a);
        let ai = sb.ai();
        ai.scan(walk());
        // Truncated and rewritten shorter.
        let b = fixture("s2", now() - 3600, 2);
        std::fs::write(sb.log(), &b).unwrap();
        let before = read(&ai);
        assert!(ai.scan(walk()));
        assert_eq!(read(&ai) - before, b.len() as u64);
        assert_eq!(state_of(&ai, &sb.log()), said(&old::full_read(b.as_bytes(), "claude", false)));
        // Replaced by another file (rename over it), longer.
        let c = fixture("s3", now() - 1800, 8);
        let tmp = sb.0.join("new.jsonl");
        std::fs::write(&tmp, &c).unwrap();
        std::fs::rename(&tmp, sb.log()).unwrap();
        let before = read(&ai);
        assert!(ai.scan(walk()));
        assert_eq!(read(&ai) - before, c.len() as u64);
        assert_eq!(state_of(&ai, &sb.log()), said(&old::full_read(c.as_bytes(), "claude", false)));
        // Rewritten in place, same file, longer: the tail check notices.
        let d = fixture("s4", now() - 900, 9).replace("make it fast", "go faster now");
        assert!(d.len() > c.len());
        std::fs::OpenOptions::new()
            .write(true)
            .open(sb.log())
            .and_then(|mut f| std::io::Write::write_all(&mut f, d.as_bytes()))
            .unwrap();
        assert!(ai.scan(walk()));
        assert_eq!(state_of(&ai, &sb.log()), said(&old::full_read(d.as_bytes(), "claude", false)));
        // Deleted: forgotten.
        std::fs::remove_file(sb.log()).unwrap();
        assert!(ai.scan(walk()));
        assert!(ai.files.lock().unwrap().is_empty());
    }

    #[test]
    fn a_restart_reads_almost_nothing() {
        let sb = Sandbox::new("restart");
        let t = now();
        append(&sb.log(), &fixture("s1", t - 7200, 10));
        append(&sb.agent(), &fixture("s1", t - 7000, 3).replace("\"isSidechain\":false", "\"isSidechain\":true"));
        let first = sb.ai();
        first.scan(walk());
        first.persist();
        let ov = first.build();
        assert_eq!(ov.sessions.len(), 1);
        let states: Vec<Value> = [sb.log(), sb.agent()].iter().map(|p| state_of(&first, p)).collect();

        let second = sb.ai();
        second.load();
        second.scan(walk());
        // Only the tails are checked, and the lines cut short (not saved)
        // read again.
        let partials: usize = [sb.log(), sb.agent()]
            .iter()
            .map(|p| first.files.lock().unwrap()[p].partial.len())
            .sum();
        assert_eq!(read(&second) as usize, 2 * TAIL + partials);
        let after: Vec<Value> = [sb.log(), sb.agent()].iter().map(|p| state_of(&second, p)).collect();
        assert_eq!(states, after);
        // Nothing new now.
        let before = read(&second);
        assert!(!second.scan(walk()));
        assert_eq!(read(&second), before);
        assert_eq!(rounded(&second.build()), rounded(&ov));
        // And a log appended while it was down resumes where it stopped.
        append(&sb.log(), "\n");
        let third = sb.ai();
        third.load();
        third.scan(walk());
        let part = fixture("s1", t - 7200, 10);
        let tail_len = part.len() - part.rfind('\n').unwrap() - 1;
        let agent_tail = fixture("s1", t - 7000, 3);
        let agent_tail = agent_tail.len() - agent_tail.rfind('\n').unwrap() - 1;
        assert_eq!(read(&third) as usize, tail_len + 1 + agent_tail + 2 * TAIL);
    }

    #[test]
    fn same_results_as_a_full_scan() {
        let sb = Sandbox::new("same");
        let t = now();
        let main = fixture("s1", t - 7200, 14);
        let agent = fixture("s1", t - 7100, 5).replace("\"isSidechain\":false", "\"isSidechain\":true");
        let ai = sb.ai();
        // Written and read in pieces, with restarts in between.
        let mut ai = ai;
        for (i, step) in [0.1, 0.35, 0.6, 0.61, 1.0].iter().enumerate() {
            for (p, s) in [(sb.log(), &main), (sb.agent(), &agent)] {
                let have = std::fs::metadata(&p).map_or(0, |m| m.len() as usize);
                let to = (s.len() as f64 * step) as usize;
                append(&p, &s[have..to]);
            }
            ai.scan(walk());
            if i % 2 == 1 {
                ai.persist();
                ai = sb.ai();
                ai.load();
                ai.scan(walk());
            }
        }
        // The old way: everything read at once.
        let reference = sb.ai();
        {
            let mut files = reference.files.lock().unwrap();
            files.insert(sb.log(), old::full_read(main.as_bytes(), "claude", false));
            files.insert(sb.agent(), old::full_read(agent.as_bytes(), "claude", true));
        }
        assert_eq!(state_of(&ai, &sb.log()), state_of(&reference, &sb.log()));
        assert_eq!(state_of(&ai, &sb.agent()), state_of(&reference, &sb.agent()));
        let ov = ai.build();
        assert!(!ov.sessions.is_empty() && ov.tokens_today > 0);
        assert_eq!(rounded(&ov), rounded(&reference.build()));
        let d = ai.detail("s1").unwrap();
        assert_eq!(d, reference.detail("s1").unwrap());
    }

    #[test]
    fn old_usage_cache_is_taken_over() {
        let sb = Sandbox::new("migrate");
        let data = fixture("s1", now() - 20 * 3600, 4);
        append(&sb.log(), &data);
        let m = std::fs::metadata(sb.log()).unwrap();
        let full = old::full_read(data.as_bytes(), "claude", false);
        let mut old = HashMap::new();
        old.insert(
            sb.log(),
            serde_json::json!({"len": m.len(), "mtime": stat(&m).mtime, "uses": full.uses}),
        );
        std::fs::create_dir_all(sb.0.join("cache")).unwrap();
        std::fs::write(sb.0.join("cache/ai-usage.json"), serde_json::to_vec(&old).unwrap()).unwrap();
        let ai = sb.ai();
        ai.load();
        ai.scan(walk());
        assert_eq!(read(&ai), 0, "cached usage is used as is");
        assert_eq!(ai.files.lock().unwrap()[&sb.log()].uses, full.uses);
        ai.persist();
        assert!(!sb.0.join("cache/ai-usage.json").exists());
        // Woken up: read from the start for the rest of its state.
        append(&sb.log(), "\n");
        ai.scan(walk());
        assert_eq!(read(&ai), data.len() as u64 + 1);
        assert_eq!(ai.files.lock().unwrap()[&sb.log()].title, "Speed up the scanner");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn inotify_reports_new_and_changed_logs() {
        let sb = Sandbox::new("inotify");
        let ai = std::sync::Arc::new(sb.ai());
        assert!(inotify::start(ai.clone()));
        let wait = |what: &dyn Fn(&Pending) -> bool| {
            for _ in 0..200 {
                if what(&ai.pending.lock().unwrap()) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        };
        append(&sb.log(), "{}\n");
        assert!(wait(&|p| p.logs.get(&sb.log()) == Some(&(0, false))));
        append(&sb.agent(), "{}\n");
        assert!(wait(&|p| p.logs.get(&sb.agent()) == Some(&(0, true))));
        // A new project, and a session in it that gets sub-agents.
        let proj = sb.root().join("-home-u-other");
        std::fs::create_dir_all(proj.join("s9")).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        std::fs::create_dir_all(proj.join("s9/subagents")).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        let a = proj.join("s9/subagents/agent-b.jsonl");
        append(&a, "{}\n");
        assert!(wait(&|p| p.logs.contains_key(&a)));
        assert!(!ai.pending.lock().unwrap().poll);
    }

    /// The real logs (read only): the new reader gives the same states as
    /// the old one, and how long each takes. `cargo test --release -- --ignored real_logs --nocapture`
    #[test]
    #[ignore]
    fn real_logs_read_the_same() {
        let ai = Ai::new();
        let mut logs = Vec::new();
        for (i, root) in ai.roots.iter().enumerate() {
            for proj in std::fs::read_dir(root).into_iter().flatten().flatten() {
                ai.walk_dir(&proj.path(), i, &mut logs);
            }
        }
        let cutoff = now() - USAGE_FOR.as_secs();
        let (mut t_old, mut t_new, mut bytes, mut n) = (Duration::ZERO, Duration::ZERO, 0, 0);
        for log in logs {
            let Ok(m) = std::fs::metadata(&log.path) else { continue };
            if stat(&m).mtime < cutoff {
                continue;
            }
            let data = std::fs::read(&log.path).unwrap();
            let t = Instant::now();
            let a = old::full_read(&data, &log.profile, log.sub);
            t_old += t.elapsed();
            let t = Instant::now();
            let mut b = FileState::new(&log.profile, log.sub, (0, 0));
            for c in data.chunks(CHUNK) {
                lines_in(&mut b, c);
            }
            t_new += t.elapsed();
            assert!(said(&a) == said(&b), "{}", log.path.display());
            bytes += data.len();
            n += 1;
        }
        println!("{n} logs, {} MB: old {t_old:?}, new {t_new:?}", bytes >> 20);
    }

    /// Parse throughput on one log (`MIRA_BENCH_LOG=path`), old vs new.
    #[test]
    #[ignore]
    fn bench_one_log() {
        let Some(p) = std::env::var_os("MIRA_BENCH_LOG") else { return };
        let data = std::fs::read(p).unwrap();
        let mb = data.len() as f64 / 1e6;
        // MIRA_BENCH_NEW_ONLY: just the new reader (for profiling it).
        let new_only = std::env::var_os("MIRA_BENCH_NEW_ONLY").is_some();
        for round in 0..2 {
            let t = Instant::now();
            let a = (!new_only).then(|| old::full_read(&data, "claude", false));
            let old_s = t.elapsed().as_secs_f64();
            let t = Instant::now();
            let mut b = FileState::new("claude", false, (0, 0));
            for c in data.chunks(CHUNK) {
                lines_in(&mut b, c);
            }
            let new_s = t.elapsed().as_secs_f64();
            if let Some(a) = a {
                assert!(said(&a) == said(&b));
            }
            println!("round {round}: {mb:.0} MB  old {:.0} MB/s  new {:.0} MB/s", mb / old_s, mb / new_s);
        }
    }
}

