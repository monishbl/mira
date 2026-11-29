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
//! the terminal only says "running … hook" and can't be answered. Hence the
//! short first wait ([`GLANCE`]): only when someone touches the phone does
//! the PC wait the full [`WAIT`]. A phone left face-down, in another room,
//! or showing asks only in the AI widget costs the terminal a few seconds.

use mira_proto::{AgentAnswer, AgentAsk, AgentOption, AgentQuestion};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::{Notify, oneshot, watch};

/// How long an ask waits for someone to pick up the phone (any touch on it)
/// before the terminal gets it back.
pub const GLANCE: Duration = Duration::from_secs(20);
/// How long the PC waits once someone is at the phone (from the start).
pub const WAIT: Duration = Duration::from_secs(110);
/// The hook's own timeout in Claude Code's settings (a bit longer than
/// `WAIT`, so we always answer first).
pub const HOOK_TIMEOUT: u64 = 120;

struct Pending {
    ask: AgentAsk,
    input: Value,
    pid: Option<u32>,
    tx: Option<oneshot::Sender<AgentAnswer>>,
    /// Someone is at the phone: wait the full time.
    seen: Arc<Notify>,
    extended: bool,
}

pub struct Asks {
    pending: Mutex<HashMap<String, Pending>>,
    /// What phones show; each phone session holds a receiver.
    pub list: watch::Sender<Vec<AgentAsk>>,
    next: AtomicU64,
}

/// Removes its ask when dropped: answered, timed out, or the hook went
/// away (Claude Code cancelled it because the terminal got the answer).
pub struct Ticket<'a> {
    asks: &'a Asks,
    pub id: String,
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        self.asks.remove(|id, _| id == self.id);
    }
}

impl Default for Asks {
    fn default() -> Self {
        Self {
            pending: Mutex::new(HashMap::new()),
            list: watch::Sender::new(Vec::new()),
            next: AtomicU64::new(1),
        }
    }
}

impl Asks {
    /// Any phone connected to answer?
    pub fn has_phone(&self) -> bool {
        self.list.receiver_count() > 0
    }

    pub fn open(
        &self,
        mut ask: AgentAsk,
        input: Value,
        pid: Option<u32>,
    ) -> (Ticket<'_>, oneshot::Receiver<AgentAnswer>) {
        let id = format!("a{}", self.next.fetch_add(1, Ordering::Relaxed));
        ask.id = id.clone();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(
            id.clone(),
            Pending {
                ask,
                input,
                pid,
                tx: Some(tx),
                seen: Arc::new(Notify::new()),
                extended: false,
            },
        );
        self.publish();
        (Ticket { asks: self, id }, rx)
    }

    /// Shows `ask` and waits `glance` for the phone, or `full` (from the
    /// start) once [`Asks::seen`]. None: no answer (timed out, cleared, or
    /// the caller went away and dropped this).
    pub async fn wait(
        &self,
        ask: AgentAsk,
        input: Value,
        pid: Option<u32>,
        glance: Duration,
        full: Duration,
    ) -> Option<AgentAnswer> {
        let start = tokio::time::Instant::now();
        let (ticket, mut rx) = self.open(ask, input, pid);
        let seen = self.pending.lock().unwrap().get(&ticket.id)?.seen.clone();
        let mut until = start + glance;
        loop {
            tokio::select! {
                r = &mut rx => return r.ok(),
                () = tokio::time::sleep_until(until) => return None,
                () = seen.notified(), if until < start + full => until = start + full,
            }
        }
    }

    /// Someone touched the phone while it shows ask `id`: keep waiting for
    /// them (the phone's countdown follows the new `until`).
    pub fn seen(&self, id: &str) {
        let changed = {
            let mut m = self.pending.lock().unwrap();
            match m.get_mut(id) {
                Some(p) if !p.extended => {
                    p.extended = true;
                    p.ask.until = p.ask.since + WAIT.as_secs();
                    p.seen.notify_one();
                    true
                }
                _ => false,
            }
        };
        if changed {
            self.publish();
        }
    }

    /// The phone's answer. False when that ask is gone already.
    pub fn answer(&self, id: &str, answer: AgentAnswer) -> bool {
        let tx = self
            .pending
            .lock()
            .unwrap()
            .get_mut(id)
            .and_then(|p| p.tx.take());
        tx.is_some_and(|tx| tx.send(answer).is_ok())
    }

    /// The agent's process (for focusing its terminal).
    pub fn pid(&self, id: &str) -> Option<u32> {
        self.pending.lock().unwrap().get(id).and_then(|p| p.pid)
    }

    /// A Claude Code event shows the session moved on (answered in the
    /// terminal): drop what it no longer waits for. A finished tool only
    /// clears the ask for that same call, since tools run side by side.
    pub fn on_event(&self, v: &Value) {
        let Some(session) = v["session_id"].as_str() else {
            return;
        };
        match v["hook_event_name"].as_str().unwrap_or_default() {
            "PostToolUse" | "PostToolUseFailure" | "PermissionDenied" => {
                let tool = v["tool_name"].as_str().unwrap_or_default();
                let input = &v["tool_input"];
                self.remove(|_, p| {
                    p.ask.session == session && p.ask.tool == tool && p.input == *input
                });
            }
            "UserPromptSubmit" | "Stop" | "SessionEnd" => {
                self.remove(|_, p| p.ask.session == session);
            }
            _ => {}
        }
    }

    fn remove(&self, f: impl Fn(&str, &Pending) -> bool) {
        let gone = {
            let mut m = self.pending.lock().unwrap();
            let n = m.len();
            m.retain(|id, p| !f(id, p));
            m.len() != n
        };
        if gone {
            self.publish();
        }
    }

    fn publish(&self) {
        let mut l: Vec<AgentAsk> = self
            .pending
            .lock()
            .unwrap()
            .values()
            .map(|p| p.ask.clone())
            .collect();
        l.sort_by_key(|a| (a.since, a.id.len(), a.id.clone()));
        self.list.send_replace(l);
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

/// "- old / + new" lines, like the terminal's diff.
fn diff(old: &str, new: &str) -> String {
    let mut out = String::new();
    for l in old.lines() {
        out.push_str("- ");
        out.push_str(l);
        out.push('\n');
    }
    for l in new.lines() {
        out.push_str("+ ");
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// Title and readable preview of a tool call.
fn describe(tool: &str, input: &Value) -> (String, String) {
    let s = |k: &str| input[k].as_str().unwrap_or_default();
    let (title, preview) = match tool {
        "Bash" | "PowerShell" => {
            let d = s("description");
            let title = if d.is_empty() { "Run a command".into() } else { d.to_string() };
            (title, s("command").to_string())
        }
        "Edit" => (
            format!("Edit {}", file_name(s("file_path"))),
            diff(s("old_string"), s("new_string")),
        ),
        "MultiEdit" => {
            let edits = input["edits"].as_array().cloned().unwrap_or_default();
            let p = edits
                .iter()
                .map(|e| {
                    diff(
                        e["old_string"].as_str().unwrap_or_default(),
                        e["new_string"].as_str().unwrap_or_default(),
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            (format!("Edit {}", file_name(s("file_path"))), p)
        }
        "Write" => (
            format!("Write {}", file_name(s("file_path"))),
            s("content").to_string(),
        ),
        "NotebookEdit" => (
            format!("Edit {}", file_name(s("notebook_path"))),
            s("new_source").to_string(),
        ),
        "WebFetch" => (format!("Fetch {}", s("url")), s("prompt").to_string()),
        "WebSearch" => ("Search the web".into(), s("query").to_string()),
        _ => (
            format!("Use {tool}"),
            serde_json::to_string_pretty(input).unwrap_or_default(),
        ),
    };
    (short(&title, 120), short(preview.trim_end(), 4000))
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
pub fn ask_of(v: &Value, now: u64) -> Option<AgentAsk> {
    let tool = v["tool_name"].as_str()?;
    let input = &v["tool_input"];
    let interactive = matches!(tool, "AskUserQuestion" | "ExitPlanMode");
    let mut ask = AgentAsk {
        agent: "claude".into(),
        session: v["session_id"].as_str().unwrap_or_default().into(),
        project: file_name(v["cwd"].as_str().unwrap_or_default().trim_end_matches(['/', '\\'])).into(),
        tool: tool.into(),
        since: now,
        until: now + GLANCE.as_secs(),
        ..Default::default()
    };
    match (v["hook_event_name"].as_str()?, tool) {
        // Asked through PreToolUse, which can carry the answer.
        ("PermissionRequest", _) if interactive => return None,
        ("PermissionRequest", _) => {
            (ask.title, ask.preview) = describe(tool, input);
            ask.kind = "permission".into();
            ask.can_always = v["permission_suggestions"]
                .as_array()
                .is_some_and(|a| !a.is_empty());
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
    Some(ask)
}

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
    let event = v["hook_event_name"].as_str().unwrap_or_default();
    let tool = v["tool_name"].as_str().unwrap_or_default();
    match (event, tool, answer) {
        (_, _, AgentAnswer::OpenOnPc) => json!({}),
        ("PermissionRequest", _, AgentAnswer::Allow) => perm(json!({ "behavior": "allow" })),
        ("PermissionRequest", _, AgentAnswer::AlwaysAllow) => {
            // Claude Code's own suggestion, the one its terminal offers first.
            match v["permission_suggestions"].as_array().and_then(|a| a.first()) {
                Some(s) => perm(json!({ "behavior": "allow", "updatedPermissions": [s] })),
                None => perm(json!({ "behavior": "allow" })),
            }
        }
        ("PermissionRequest", _, AgentAnswer::Deny) => perm(json!({
            "behavior": "deny",
            "message": "The user denied this from their phone.",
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
        ("PreToolUse", "ExitPlanMode", AgentAnswer::Approve) => {
            pre("allow", json!({ "updatedInput": input }))
        }
        ("PreToolUse", "ExitPlanMode", AgentAnswer::KeepPlanning) => pre(
            "deny",
            json!({ "permissionDecisionReason": "The user wants to keep planning: don't start yet. Ask what to change or refine the plan." }),
        ),
        // An answer that doesn't fit the question: let the terminal ask.
        _ => json!({}),
    }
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
        let a = ask_of(&bash(), 100).unwrap();
        assert_eq!((a.kind.as_str(), a.project.as_str(), a.title.as_str()), ("permission", "proj", "Remove node_modules"));
        assert_eq!(a.preview, "rm -rf node_modules");
        assert!(a.can_always);
        let r = reply(&bash(), &AgentAnswer::Allow);
        assert_eq!(r["hookSpecificOutput"]["decision"]["behavior"], "allow");
        let r = reply(&bash(), &AgentAnswer::AlwaysAllow);
        assert_eq!(r["hookSpecificOutput"]["decision"]["updatedPermissions"][0]["type"], "addRules");
        let r = reply(&bash(), &AgentAnswer::Deny);
        assert_eq!(r["hookSpecificOutput"]["decision"]["behavior"], "deny");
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
        let a = ask_of(&v, 0).unwrap();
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
        assert_eq!(ask_of(&v, 0).unwrap().preview, "1. do it");
        let r = reply(&v, &AgentAnswer::Approve);
        assert_eq!(r["hookSpecificOutput"]["permissionDecision"], "allow");
        assert_eq!(r["hookSpecificOutput"]["updatedInput"]["plan"], "1. do it");
        let r = reply(&v, &AgentAnswer::KeepPlanning);
        assert_eq!(r["hookSpecificOutput"]["permissionDecision"], "deny");
    }

    #[tokio::test]
    async fn answers_reach_their_ask_only() {
        let asks = Asks::default();
        let (t1, rx1) = asks.open(ask_of(&bash(), 1).unwrap(), json!({}), None);
        let (t2, rx2) = asks.open(ask_of(&bash(), 2).unwrap(), json!({}), Some(7));
        assert_eq!(asks.list.borrow().len(), 2);
        assert_eq!(asks.pid(&t2.id), Some(7));
        assert!(!asks.answer("nope", AgentAnswer::Allow));
        assert!(asks.answer(&t2.id, AgentAnswer::Deny));
        // Only once.
        assert!(!asks.answer(&t2.id, AgentAnswer::Allow));
        assert_eq!(rx2.await.unwrap(), AgentAnswer::Deny);
        drop(t2);
        assert_eq!(asks.list.borrow().len(), 1);
        assert_eq!(asks.list.borrow()[0].id, t1.id);
        drop(t1);
        assert!(rx1.await.is_err());
        assert!(asks.list.borrow().is_empty());
    }

    #[tokio::test]
    async fn unanswered_asks_time_out() {
        let asks = Asks::default();
        let got = asks
            .wait(ask_of(&bash(), 1).unwrap(), json!({}), None, Duration::from_millis(30), Duration::from_secs(5))
            .await;
        assert_eq!(got, None);
        assert!(asks.list.borrow().is_empty());
        // Answered in time.
        let asks = std::sync::Arc::new(Asks::default());
        let a2 = asks.clone();
        let mut rx = asks.list.subscribe();
        let answer = tokio::spawn(async move {
            rx.wait_for(|l| !l.is_empty()).await.unwrap();
            let id = rx.borrow()[0].id.clone();
            a2.answer(&id, AgentAnswer::Allow)
        });
        let got = asks
            .wait(ask_of(&bash(), 1).unwrap(), json!({}), None, Duration::from_secs(5), Duration::from_secs(5))
            .await;
        assert!(answer.await.unwrap());
        assert_eq!(got, Some(AgentAnswer::Allow));
    }

    #[tokio::test]
    async fn a_touch_on_the_phone_waits_longer() {
        let asks = std::sync::Arc::new(Asks::default());
        let a2 = asks.clone();
        let mut rx = asks.list.subscribe();
        let toucher = tokio::spawn(async move {
            rx.wait_for(|l| !l.is_empty()).await.unwrap();
            let (id, until) = (rx.borrow()[0].id.clone(), rx.borrow()[0].until);
            assert_eq!(until, 1 + GLANCE.as_secs());
            a2.seen(&id);
            assert_eq!(a2.list.borrow()[0].until, 1 + WAIT.as_secs());
            // Past the glance: still waiting, so the answer gets through.
            tokio::time::sleep(Duration::from_millis(120)).await;
            a2.answer(&id, AgentAnswer::Approve)
        });
        let got = asks
            .wait(ask_of(&bash(), 1).unwrap(), json!({}), None, Duration::from_millis(60), Duration::from_secs(5))
            .await;
        assert!(toucher.await.unwrap());
        assert_eq!(got, Some(AgentAnswer::Approve));
    }

    #[test]
    fn terminal_answers_clear_the_card() {
        let asks = Asks::default();
        let input = bash()["tool_input"].clone();
        let (_t, _rx) = asks.open(ask_of(&bash(), 1).unwrap(), input.clone(), None);
        // Another call finishing leaves it.
        asks.on_event(&json!({ "session_id": "s1", "hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_input": { "command": "ls" } }));
        assert_eq!(asks.list.borrow().len(), 1);
        asks.on_event(&json!({ "session_id": "s1", "hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": input }));
        assert_eq!(asks.list.borrow().len(), 1);
        asks.on_event(&json!({ "session_id": "s1", "hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_input": input }));
        assert!(asks.list.borrow().is_empty());
    }
}
