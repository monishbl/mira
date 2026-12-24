//! Other coding agents (Codex and anything else that can run a command
//! when something happens): what each session is doing, as the "agents"
//! list on the phone. Claude Code has its own, fuller integration (ai.rs).
//!
//! `mirad agent <name>` is the hook: it passes the event on stdin to the
//! daemon and prints nothing, so it never changes what the agent does.
//! Prompts, commands and answers are not kept: only the project's folder
//! name and the state.

use crate::hub::Hub;
use mira_proto::{Feed, FeedItem};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Working,
    Asks,
    Done,
}

#[derive(Clone, Debug)]
struct Session {
    agent: String,
    project: String,
    state: State,
    at: u64,
}

/// The agents `mirad agent` knows.
pub const NAMES: [&str; 2] = ["codex", "opencode"];

static SESSIONS: LazyLock<Mutex<HashMap<String, Session>>> = LazyLock::new(Default::default);
/// A session that said nothing for this long is gone (closed terminals
/// don't always say goodbye).
const FORGET: u64 = 6 * 3600;

fn label(agent: &str) -> String {
    match agent {
        "codex" => "Codex".into(),
        "opencode" => "OpenCode".into(),
        a => a.chars().take(24).collect(),
    }
}

/// Applies a hook event; true: this session just started waiting for an
/// answer.
fn apply(all: &mut HashMap<String, Session>, agent: &str, v: &Value, now: u64) -> bool {
    let Some(id) = v["session_id"].as_str() else { return false };
    let key = format!("{agent}:{id}");
    let state = match v["hook_event_name"].as_str().unwrap_or_default() {
        "SessionEnd" => {
            all.remove(&key);
            return false;
        }
        "SessionStart" => State::Done,
        "PermissionRequest" => State::Asks,
        "Stop" => State::Done,
        "UserPromptSubmit" | "PreToolUse" | "PostToolUse" => State::Working,
        _ => return false,
    };
    let project = v["cwd"].as_str().and_then(|c| c.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next()).unwrap_or("").to_string();
    let was = all.insert(key, Session { agent: agent.to_string(), project, state, at: now }).map(|s| s.state);
    all.retain(|_, s| now.saturating_sub(s.at) < FORGET);
    state == State::Asks && was != Some(State::Asks)
}

fn feed(all: &HashMap<String, Session>, now: u64) -> Feed {
    let mut list: Vec<&Session> = all.values().filter(|s| now.saturating_sub(s.at) < FORGET).collect();
    list.sort_by_key(|s| (s.state != State::Asks, s.state != State::Working, std::cmp::Reverse(s.at)));
    let working = list.iter().filter(|s| s.state == State::Working).count();
    Feed {
        title: "Coding agents".into(),
        status: if list.is_empty() { "no sessions".into() } else { format!("{working} working") },
        items: list
            .iter()
            .map(|s| {
                let (sub, accent) = match s.state {
                    State::Working => ("working", "blue"),
                    State::Asks => ("waits for your answer on the PC", "orange"),
                    State::Done => ("ready", "green"),
                };
                let mins = now.saturating_sub(s.at) / 60;
                FeedItem {
                    title: if s.project.is_empty() { label(&s.agent) } else { s.project.clone() },
                    sub: format!("{} · {sub}", label(&s.agent)),
                    trailing: if mins == 0 { "now".into() } else if mins < 60 { format!("{mins}m") } else { format!("{}h", mins / 60) },
                    accent: accent.into(),
                    ..Default::default()
                }
            })
            .collect(),
    }
}

/// `POST /api/agent-event/<agent>`.
pub fn event(hub: &Hub, agent: &str, v: &Value) {
    let now = crate::unix_now();
    let mut all = SESSIONS.lock().unwrap();
    let asks = apply(&mut all, agent, v, now);
    hub.set_feed("agents", feed(&all, now));
    drop(all);
    if asks {
        hub.toast(format!("{} waits for your answer on the PC", label(agent)));
    }
}

/// Keeps the times ("5m") right.
pub fn spawn(hub: Arc<Hub>) {
    tokio::spawn(async move {
        loop {
            hub.set_feed("agents", feed(&SESSIONS.lock().unwrap(), crate::unix_now()));
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sessions_follow_the_events() {
        let mut all = HashMap::new();
        let e = |name: &str| json!({ "session_id": "s1", "hook_event_name": name, "cwd": "/home/me/app/", "prompt": "secret plan" });
        assert!(!apply(&mut all, "codex", &e("UserPromptSubmit"), 100));
        assert!(apply(&mut all, "codex", &e("PermissionRequest"), 110));
        assert!(!apply(&mut all, "codex", &e("PermissionRequest"), 111), "told once");
        let f = feed(&all, 171);
        assert_eq!((f.items[0].title.as_str(), f.items[0].trailing.as_str()), ("app", "1m"));
        assert!(f.items[0].sub.starts_with("Codex · waits"));
        assert!(!format!("{f:?}{all:?}").contains("secret"));
        apply(&mut all, "codex", &e("Stop"), 200);
        assert_eq!(feed(&all, 200).items[0].accent, "green");
        assert!(feed(&all, 200 + FORGET).items.is_empty());
        apply(&mut all, "codex", &e("SessionEnd"), 210);
        assert!(all.is_empty());
    }
}
