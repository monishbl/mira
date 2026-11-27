//! AI coding sessions gallery (E6): what each Claude Code session is doing,
//! whether it waits for you, and token usage.
//!
//! Source: Claude Code's local session logs (`~/.claude/projects/*/*.jsonl`),
//! read incrementally. Optional Claude Code hooks (`/api/claude-hook`) mark
//! permission prompts precisely.

use mira_proto::{AiOverview, AiSession};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

const SCAN_EVERY: Duration = Duration::from_secs(3);
/// Sessions untouched for longer than this aren't shown.
const SHOW_FOR: Duration = Duration::from_secs(12 * 3600);

#[derive(Default)]
struct FileState {
    offset: u64,
    partial: Vec<u8>,
    session_id: String,
    title: String,
    last_prompt: String,
    cwd: String,
    branch: String,
    model: String,
    last_ts: u64,
    /// Last assistant stop reason ("end_turn", "tool_use", ...).
    stop_reason: String,
    /// A tool call is waiting for its result (permission prompt or running).
    tool_pending: bool,
    /// Name of that tool (Bash, Edit, …).
    pending_tool: String,
    /// The turn is over: Claude finished, or the user interrupted it.
    turn_ended: bool,
    /// "default", "acceptEdits", "plan", "bypassPermissions".
    permission_mode: String,
    /// (unix seconds, tokens) per assistant message, for usage windows.
    usage: Vec<(u64, u64)>,
}

/// From Claude Code hooks: a session is waiting on you with this message.
#[derive(Default)]
pub struct HookState {
    waiting: HashMap<String, (String, u64)>,
    /// Sessions that report through hooks: their "waiting" is exact, so we
    /// don't guess from the log.
    hooked: std::collections::HashSet<String>,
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

pub struct Ai {
    /// Every `~/.claude*/projects` (Claude Code can run with other config dirs).
    roots: Vec<PathBuf>,
    files: Mutex<HashMap<PathBuf, FileState>>,
    pub hooks: Mutex<HookState>,
    pub overview: watch::Sender<AiOverview>,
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
    let ss = t.next()?.split('.').next()?.parse::<i64>().ok()?;
    // Days from civil (Howard Hinnant).
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + hh * 3600 + mm * 60 + ss) as u64)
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
            hooks: Mutex::new(HookState::default()),
            overview: watch::Sender::new(AiOverview::default()),
        }
    }

    pub fn available(&self) -> bool {
        !self.roots.is_empty()
    }

    /// Reads new lines from recently changed session logs.
    fn scan(&self) {
        let cutoff = SystemTime::now() - SHOW_FOR;
        let mut files = self.files.lock().unwrap();
        let dirs = self
            .roots
            .iter()
            .filter_map(|r| std::fs::read_dir(r).ok())
            .flatten();
        for d in dirs.flatten() {
            let Ok(entries) = std::fs::read_dir(d.path()) else {
                continue;
            };
            for e in entries.flatten() {
                let p = e.path();
                if p.extension().and_then(|x| x.to_str()) != Some("jsonl") {
                    continue;
                }
                let Ok(meta) = e.metadata() else { continue };
                if meta.modified().map(|m| m < cutoff).unwrap_or(true) {
                    continue;
                }
                let st = files.entry(p.clone()).or_default();
                if meta.len() < st.offset {
                    *st = FileState::default(); // rewritten
                }
                if meta.len() > st.offset {
                    read_new(&p, st);
                }
            }
        }
        files.retain(|p, _| p.exists());
    }

    fn build(&self) -> AiOverview {
        let files = self.files.lock().unwrap();
        let hooks = self.hooks.lock().unwrap();
        let t = now();
        let mut sessions: Vec<AiSession> = files
            .values()
            .filter(|f| {
                !f.session_id.is_empty() && t.saturating_sub(f.last_ts) < SHOW_FOR.as_secs()
            })
            .map(|f| {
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
                    tokens_today: f
                        .usage
                        .iter()
                        .filter(|(ts, _)| t - ts < 86_400)
                        .map(|(_, n)| n)
                        .sum(),
                }
            })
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
        let window = |secs: u64| -> u64 {
            files
                .values()
                .flat_map(|f| f.usage.iter())
                .filter(|(ts, _)| t.saturating_sub(*ts) < secs)
                .map(|(_, n)| n)
                .sum()
        };
        AiOverview {
            sessions,
            tokens_today: window(86_400),
            tokens_5h: window(5 * 3600),
        }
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
            loop {
                let me = self.clone();
                let ov = tokio::task::spawn_blocking(move || {
                    me.scan();
                    me.build()
                })
                .await;
                if let Ok(ov) = ov {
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

fn read_new(path: &Path, st: &mut FileState) {
    let Ok(mut f) = std::fs::File::open(path) else {
        return;
    };
    if f.seek(SeekFrom::Start(st.offset)).is_err() {
        return;
    }
    let mut buf = Vec::new();
    // Cap a single read (first scan of a huge log): older content matters less.
    if f.take(64 * 1024 * 1024).read_to_end(&mut buf).is_err() {
        return;
    }
    st.offset += buf.len() as u64;
    let mut data = std::mem::take(&mut st.partial);
    data.extend_from_slice(&buf);
    let complete = data
        .iter()
        .rposition(|b| *b == b'\n')
        .map(|i| i + 1)
        .unwrap_or(0);
    st.partial = data[complete..].to_vec();
    for line in data[..complete].split(|b| *b == b'\n') {
        if line.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        apply(st, &v);
    }
}

fn apply(st: &mut FileState, v: &Value) {
    if let Some(m) = v["permissionMode"].as_str() {
        st.permission_mode = m.to_string();
    }
    // Sub-agent traffic doesn't change the main session's state.
    if v["isSidechain"].as_bool() == Some(true) {
        return;
    }
    if let Some(id) = v["sessionId"].as_str() {
        st.session_id = id.to_string();
    }
    if let Some(c) = v["cwd"].as_str() {
        st.cwd = c.to_string();
    }
    if let Some(b) = v["gitBranch"].as_str() {
        st.branch = b.to_string();
    }
    let ts = v["timestamp"].as_str().and_then(parse_ts);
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
            if let Some(model) = m["model"].as_str() {
                st.model = model.to_string();
            }
            st.stop_reason = m["stop_reason"].as_str().unwrap_or_default().to_string();
            let content = m["content"].as_array().cloned().unwrap_or_default();
            if let Some(tool) = content.iter().find(|c| c["type"] == "tool_use") {
                st.tool_pending = true;
                st.pending_tool = tool["name"].as_str().unwrap_or_default().to_string();
            }
            let u = &m["usage"];
            let n = [
                "input_tokens",
                "output_tokens",
                "cache_creation_input_tokens",
            ]
            .iter()
            .filter_map(|k| u[k].as_u64())
            .sum::<u64>();
            if let Some(t) = ts {
                st.last_ts = st.last_ts.max(t);
                if n > 0 {
                    st.usage.push((t, n));
                    let cutoff = t.saturating_sub(86_400);
                    st.usage.retain(|(x, _)| *x >= cutoff);
                }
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
                if let Some(t) = typed {
                    // A typed prompt: a new turn starts.
                    st.last_prompt = t.replace('\n', " ");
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
        assert_eq!(
            st.usage,
            vec![(parse_ts("2026-11-27T10:00:05Z").unwrap(), 30)]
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
}
