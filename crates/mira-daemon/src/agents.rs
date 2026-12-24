//! Other coding agents (Codex, OpenCode, Gemini CLI, Copilot CLI): what each
//! session is doing, as the "agents" list on the phone, and their questions
//! and permission prompts, answered on the phone or the PC. Claude Code has
//! its own, fuller integration (ai.rs, asks.rs).
//!
//! `mirad agent <name>` is the hook: it passes the event on stdin to the
//! daemon. For most events it prints nothing. When the agent asks the user
//! through its own question tool, or (Codex, OpenCode) is about to ask for
//! permission, the ask goes on the same cards as Claude Code's, and the
//! answer is printed the way that agent takes it. No answer prints nothing,
//! and the agent asks in its own box as always.
//!
//! What each one allows (checked against Codex 0.178, OpenCode 1.19, Gemini
//! CLI 0.74 and Copilot CLI 1.0):
//! - OpenCode shows its box and Mira's card at the same time: its plugin
//!   (opencode-plugin.js) replies through OpenCode's own API, which closes
//!   the box. An answer in the box closes the card.
//! - Codex, Gemini and Copilot hold their question back while a hook runs,
//!   so the card has its glance first (as with Claude Code). Their hooks
//!   can't fill in an answer: it goes back as the reason the tool didn't
//!   run, which the model reads.
//! - Permission prompts: Codex has a hook for exactly the moment it asks.
//!   Gemini's and Copilot's fire for every call, asked about or not, and an
//!   "allow" there would skip the user's own rules: those only get a notice.
//!
//! Only the project's folder name and the state are kept.

use crate::asks::{Asks, Delivery, Hold, Waited, Window};
use crate::hub::Hub;
use mira_proto::{AgentAnswer, AgentAskMore, AgentScope, Feed, FeedItem};
use serde_json::{Value, json};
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
pub const NAMES: [&str; 4] = ["codex", "opencode", "gemini", "copilot"];

static SESSIONS: LazyLock<Mutex<HashMap<String, Session>>> = LazyLock::new(Default::default);
/// A session that said nothing for this long is gone (closed terminals
/// don't always say goodbye).
const FORGET: u64 = 6 * 3600;

/// The name people know it by.
pub fn label(agent: &str) -> String {
    match agent {
        "claude" => "Claude Code".into(),
        "codex" => "Codex".into(),
        "opencode" => "OpenCode".into(),
        "gemini" => "Gemini".into(),
        "copilot" => "Copilot".into(),
        "claude-desktop" => "Claude".into(),
        "cursor" => "Cursor".into(),
        "vscode" => "VS Code".into(),
        "windsurf" => "Windsurf".into(),
        "lmstudio" => "LM Studio".into(),
        a => {
            let mut c = a.chars().take(24);
            c.next().map_or("An app".into(), |f| f.to_uppercase().chain(c).map(|c| if c == '-' { ' ' } else { c }).collect())
        }
    }
}

/// The project's folder name.
pub fn project(v: &Value) -> String {
    v["cwd"].as_str().and_then(|c| c.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next()).unwrap_or("").to_string()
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
        "UserPromptSubmit" | "PreToolUse" | "PostToolUse" | "PostToolUseFailure" | "PermissionDenied" => State::Working,
        _ => return false,
    };
    let project = project(v);
    let was = all.insert(key, Session { agent: agent.to_string(), project, state, at: now }).map(|s| s.state);
    all.retain(|_, s| now.saturating_sub(s.at) < FORGET);
    state == State::Asks && was != Some(State::Asks)
}

fn feed(all: &HashMap<String, Session>, now: u64) -> Feed {
    let mut list: Vec<(&String, &Session)> = all.iter().filter(|(_, s)| now.saturating_sub(s.at) < FORGET).collect();
    list.sort_by_key(|(_, s)| (s.state != State::Asks, s.state != State::Working, std::cmp::Reverse(s.at)));
    let working = list.iter().filter(|(_, s)| s.state == State::Working).count();
    Feed {
        title: "Coding agents".into(),
        status: if list.is_empty() { "no sessions".into() } else { format!("{working} working") },
        items: list
            .iter()
            .map(|(key, s)| {
                let (sub, accent) = match s.state {
                    State::Working => ("working", "blue"),
                    State::Asks => ("waits for your answer", "orange"),
                    State::Done => ("ready", "green"),
                };
                let mins = now.saturating_sub(s.at) / 60;
                FeedItem {
                    title: if s.project.is_empty() { label(&s.agent) } else { s.project.clone() },
                    sub: format!("{} · {sub}", label(&s.agent)),
                    trailing: if mins == 0 { "now".into() } else if mins < 60 { format!("{mins}m") } else { format!("{}h", mins / 60) },
                    accent: accent.into(),
                    // Phones open the session itself (crate::steer).
                    tap: key.strip_prefix("opencode:").map(|id| format!("ai:{id}")),
                    ..Default::default()
                }
            })
            .collect(),
    }
}

/// An agent's event in Claude Code's words, which is what [`Asks`] and the
/// session list go by. `Null` for one Mira has no use for.
pub fn normal(agent: &str, v: &Value) -> Value {
    let s = |a: &str, b: &str| v[a].as_str().or(v[b].as_str()).unwrap_or_default().to_string();
    let ev = |name: &str, tool: &str, input: Value, id: String| {
        json!({
            "session_id": s("session_id", "sessionId"), "cwd": v["cwd"], "hook_event_name": name,
            "tool_name": tool, "tool_input": input, "tool_use_id": id,
        })
    };
    let plain = |name: &str| ev(name, "", Value::Null, String::new());
    // A question tool's call: its questions the way AskUserQuestion has them.
    let asked = |name: &str, qs: Option<Value>, id: String| qs.map_or_else(|| plain("PostToolUse"), |q| ev(name, "AskUserQuestion", q, id));
    match agent {
        "codex" => {
            let name = s("hook_event_name", "");
            match (name.as_str(), v["tool_name"].as_str()) {
                ("PreToolUse" | "PostToolUse", Some("request_user_input")) => asked(&name, codex_questions(&v["tool_input"]), s("tool_use_id", "")),
                // Mira's own question tool isn't something to ask about.
                ("PermissionRequest", Some(t)) if t.starts_with("mcp__mira__") => Value::Null,
                ("PreToolUse" | "PostToolUse" | "PermissionRequest", Some(t)) => ev(&name, t, v["tool_input"].clone(), s("tool_use_id", "")),
                _ => plain(&name),
            }
        }
        "gemini" => match (v["hook_event_name"].as_str().unwrap_or_default(), v["tool_name"].as_str()) {
            // No call id; one question box at a time, so its name will do.
            ("BeforeTool", Some("ask_user")) => asked("PreToolUse", Some(gemini_questions(&v["tool_input"])), "ask_user".into()),
            ("AfterTool", Some("ask_user")) => asked("PostToolUse", Some(gemini_questions(&v["tool_input"])), "ask_user".into()),
            ("BeforeAgent", _) => plain("UserPromptSubmit"),
            ("AfterTool" | "BeforeTool", _) => plain("PostToolUse"),
            ("AfterAgent", _) => plain("Stop"),
            ("Notification", _) if v["notification_type"] == "ToolPermission" && v["details"]["type"] != "ask_user" => {
                let d = &v["details"];
                let what = d["command"].as_str().or(d["filePath"].as_str()).or(d["title"].as_str()).unwrap_or("a tool");
                ev("Mention", "", json!({ "text": format!("Allow: {what}") }), String::new())
            }
            (n @ ("SessionStart" | "SessionEnd"), _) => plain(n),
            _ => Value::Null,
        },
        // Copilot's own events don't name themselves: told by their fields.
        "copilot" => {
            let id = s("toolCallId", "");
            if v["notification_type"] == "permission_prompt" {
                return ev("Mention", "", json!({ "text": v["message"].as_str().unwrap_or("Permission needed") }), String::new());
            }
            if !v["notification_type"].is_null() || !v["hookName"].is_null() {
                return Value::Null;
            }
            let form = || crate::forms::questions(v["toolArgs"]["message"].as_str().unwrap_or_default(), &v["toolArgs"]["requestedSchema"]);
            match (v["toolName"].as_str(), v["toolResult"].is_null()) {
                (Some("ask_user"), true) => asked("PreToolUse", form(), id),
                (Some("ask_user"), false) => asked("PostToolUse", form(), id),
                (Some(_), _) => plain("PostToolUse"),
                _ if v["prompt"].is_string() => plain("UserPromptSubmit"),
                _ if v["stopReason"].is_string() => plain("Stop"),
                _ => Value::Null,
            }
        }
        "opencode" => {
            let p = &v["properties"];
            let sess = p["sessionID"].as_str().unwrap_or_default();
            let mut e = match v["type"].as_str().unwrap_or_default() {
                "question.asked" => ev("PreToolUse", "AskUserQuestion", opencode_questions(p), p["id"].as_str().unwrap_or_default().into()),
                "question.replied" => ev("PostToolUse", "AskUserQuestion", Value::Null, p["requestID"].as_str().unwrap_or_default().into()),
                "question.rejected" => ev("PostToolUseFailure", "AskUserQuestion", Value::Null, p["requestID"].as_str().unwrap_or_default().into()),
                "permission.asked" => ev("PermissionRequest", "permission", p.clone(), p["id"].as_str().unwrap_or_default().into()),
                "permission.replied" => {
                    let n = if p["reply"] == "reject" { "PermissionDenied" } else { "PostToolUse" };
                    ev(n, "permission", Value::Null, p["requestID"].as_str().unwrap_or_default().into())
                }
                "session.status" if p["status"]["type"] == "busy" => plain("PreToolUse"),
                "session.idle" => plain("Stop"),
                "session.deleted" => plain("SessionEnd"),
                _ => return Value::Null,
            };
            e["session_id"] = json!(sess);
            e["child"] = json!(v["child"] == true);
            e
        }
        _ => Value::Null,
    }
}

fn codex_questions(input: &Value) -> Option<Value> {
    // A secret (a password) stays in Codex's own box.
    (!input["questions"].as_array()?.iter().any(|q| q["isSecret"] == true)).then(|| input.clone())
}

fn gemini_questions(input: &Value) -> Value {
    let mut out = input.clone();
    for q in out["questions"].as_array_mut().into_iter().flatten() {
        if q["type"] == "yesno" {
            q["options"] = json!([{ "label": "Yes", "description": "" }, { "label": "No", "description": "" }]);
        } else if q["type"] == "text" {
            q["options"] = json!([]);
        }
    }
    out
}

fn opencode_questions(p: &Value) -> Value {
    let mut qs = p["questions"].clone();
    for q in qs.as_array_mut().into_iter().flatten() {
        q["multiSelect"] = q["multiple"].clone();
    }
    json!({ "questions": qs })
}

/// How an ask ended, before it's put in the agent's words.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Per question; `rest`: the questions left without an answer.
    Answers { answers: Vec<(String, String)>, rest: Vec<String> },
    Skip(String),
    Allow,
    Always,
    Deny(String),
    /// Nothing decided: the agent's own box asks.
    Native,
}

/// Puts the ask on the card and waits. `both`: the agent's own box shows
/// meanwhile (OpenCode, a Claude Code form can't); else the card has its
/// glance first. `v` is the event in Claude Code's words.
pub async fn decide(asks: &Arc<Asks>, v: &Value, ask: AgentAskMore, delivery: Delivery, both: bool, pid: Option<u32>) -> Outcome {
    let id = v["tool_use_id"].as_str().unwrap_or_default().to_string();
    let input = v["tool_input"].clone();
    let question = ask.ask.kind == "question";
    let (ticket, rx) = match delivery {
        Delivery::Terminal => return Outcome::Native,
        _ if both => asks.open_mirror(ask, input, pid, &id, ""),
        Delivery::Phone(w) => asks.open_hold(ask, input, pid, Hold::Window(w)),
        Delivery::Both => asks.open_hold(ask, input, pid, Hold::Window(Window::Glance)),
    };
    match asks.wait_on(&ticket, rx).await {
        Waited::Answer(a) => match a {
            AgentAnswer::Answers(answers) if question && !answers.is_empty() => {
                let rest = crate::asks::unanswered(v, &answers);
                Outcome::Answers { answers, rest }
            }
            AgentAnswer::Deny if question => Outcome::Skip(String::new()),
            AgentAnswer::DenyWith(m) if question => Outcome::Skip(m.trim().into()),
            AgentAnswer::Allow if !question => Outcome::Allow,
            AgentAnswer::AlwaysAllow | AgentAnswer::AlwaysAllowAt(_) if !question => Outcome::Always,
            AgentAnswer::Deny => Outcome::Deny(String::new()),
            AgentAnswer::DenyWith(m) => Outcome::Deny(m.trim().into()),
            _ => Outcome::Native,
        },
        // The box on the PC has it from here; the card says so until then.
        Waited::Timeout(a) if a.is_empty() && !both && delivery == Delivery::Both && !id.is_empty() && asks.has_phone() => {
            asks.hand_to_terminal(ticket, &id);
            Outcome::Native
        }
        Waited::Timeout(answers) if question && !answers.is_empty() && !both => {
            let rest = crate::asks::unanswered(v, &answers);
            // The rest, asked again, is for the PC (the phone had its turn).
            // Nobody asks a form's rest again: its own dialog asks it all.
            if v["form"] != true {
                let _ = asks.hand_back(v, &answers);
            }
            Outcome::Answers { answers, rest }
        }
        Waited::Timeout(_) | Waited::Gone => Outcome::Native,
    }
}

const SKIPPED: &str = "The user skipped this question (in Mira).";
const DENIED: &str = "The user denied this (in Mira).";

fn with_words(base: &str, words: &str) -> String {
    if words.is_empty() { base.into() } else { format!("{base} They say: {words}") }
}

/// The answer as the reason a question tool didn't run. The model reads
/// it, so it says plainly that this is the answer, not a failure.
fn told(tool: &str, answers: &[(String, String)], rest: &[String]) -> String {
    let said: Vec<String> = answers.iter().map(|(q, a)| format!("\"{q}\" = \"{a}\"")).collect();
    let mut t = format!(
        "Not an error: the user already answered through Mira, so the question box wasn't needed. Their final answers: {}. Continue with these; don't ask them again.",
        said.join("; ")
    );
    if !rest.is_empty() {
        let open: Vec<String> = rest.iter().map(|q| format!("\"{q}\"")).collect();
        t.push_str(&format!(" Still unanswered: {}. Call {tool} again with only those (same wording and options).", open.join(", ")));
    }
    t
}

/// What the hook prints for `outcome`, `Null` for nothing. `v`: the agent's
/// own event.
pub fn reply(agent: &str, v: &Value, outcome: &Outcome) -> Value {
    let question_tool = if agent == "codex" { "request_user_input" } else { "ask_user" };
    if agent == "opencode" {
        return match outcome {
            Outcome::Answers { answers, .. } => {
                // One list of labels per question, in the order asked.
                let list: Vec<Vec<String>> = v["properties"]["questions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|q| {
                        let a = answers.iter().find(|(t, _)| q["question"] == t.as_str()).map_or("", |(_, a)| a.as_str());
                        if q["multiple"] != true {
                            return if a.is_empty() { vec![] } else { vec![a.to_string()] };
                        }
                        let labels: Vec<String> =
                            q["options"].as_array().into_iter().flatten().filter_map(|o| o["label"].as_str().map(str::to_string)).collect();
                        let (mut got, typed) = crate::forms::split_labels(a, &labels);
                        got.extend(Some(typed).filter(|t| !t.is_empty()));
                        got
                    })
                    .collect();
                json!({ "answers": list })
            }
            Outcome::Skip(_) => json!({ "reject": true }),
            Outcome::Allow => json!({ "reply": "once" }),
            Outcome::Always => json!({ "reply": "always" }),
            Outcome::Deny(m) if m.is_empty() => json!({ "reply": "reject" }),
            Outcome::Deny(m) => json!({ "reply": "reject", "message": with_words(DENIED, m) }),
            Outcome::Native => Value::Null,
        };
    }
    let reason = match outcome {
        Outcome::Answers { answers, rest } => told(question_tool, answers, rest),
        Outcome::Skip(m) => with_words(SKIPPED, m),
        // Only Codex has these (see the top of this file).
        Outcome::Allow | Outcome::Always if agent == "codex" => {
            return json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": { "behavior": "allow" } } });
        }
        Outcome::Deny(m) if agent == "codex" => {
            return json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest",
                "decision": { "behavior": "deny", "message": with_words(DENIED, m) } } });
        }
        _ => return Value::Null,
    };
    match agent {
        "codex" => json!({ "hookSpecificOutput": {
            "hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": reason } }),
        "gemini" => json!({ "decision": "deny", "reason": reason }),
        "copilot" => json!({ "permissionDecision": "deny", "permissionDecisionReason": reason }),
        _ => Value::Null,
    }
}

/// The card for an event in Claude Code's words, named after its agent.
pub fn card(agent: &str, n: &Value, now: u64) -> Option<AgentAskMore> {
    let mut c = crate::asks::ask_of(n, now)?;
    let who = label(agent);
    c.ask.agent = agent.into();
    if c.ask.kind == "question" {
        c.ask.title = match c.ask.questions.len() {
            1 => format!("{who} has a question"),
            k => format!("{who} has {k} questions"),
        };
        return Some(c);
    }
    // Neither can take a rule back ("always" only as OpenCode offers it).
    (c.scopes, c.ask.can_always) = (Vec::new(), false);
    let input = &n["tool_input"];
    if agent == "codex" && c.ask.tool == "apply_patch" {
        c.ask.title = "Edit files".into();
        c.ask.preview = input["command"].as_str().unwrap_or_default().chars().take(4000).collect();
    }
    if agent == "opencode" {
        let what = input["permission"].as_str().unwrap_or("a tool");
        let list = |k: &str| {
            input[k].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("\n")
        };
        let m = &input["metadata"];
        c.ask.tool = what.into();
        c.ask.title = match what {
            "bash" => "Run a command".into(),
            "edit" => format!("Edit {}", m["filepath"].as_str().unwrap_or("a file").rsplit(['/', '\\']).next().unwrap_or("a file")),
            "webfetch" => "Fetch a web page".into(),
            "external_directory" => "Work outside the project folder".into(),
            w => format!("Use {w}"),
        };
        let preview = m["command"].as_str().or(m["diff"].as_str()).or(m["url"].as_str()).map_or_else(|| list("patterns"), str::to_string);
        c.ask.preview = preview.chars().take(4000).collect();
        if what == "bash" {
            let (risk, l, why) = crate::asks::risk_of(&c.ask.preview);
            (c.risk, c.risk_label, c.why) = (risk.into(), l, why);
        }
        let always = list("always");
        if !always.is_empty() {
            c.scopes = vec![AgentScope { index: 0, label: always.replace('\n', ", "), detail: "Until OpenCode is closed".into() }];
            c.ask.can_always = true;
        }
    }
    Some(c)
}

/// `POST /api/agent-event/<agent>`: what the hook prints (`{}`: nothing).
pub async fn event(hub: &Arc<Hub>, agent: &str, v: &Value, pid: Option<u32>) -> Value {
    if v["type"] == "mira.result" {
        hub.steer.opencode_result(&v["properties"]);
        return json!({});
    }
    let n = normal(agent, v);
    if n.is_null() {
        return json!({});
    }
    let now = crate::unix_now();
    // Codex and OpenCode's plugin send the last words along.
    hub.steer.event(hub, agent, &n, pid, v["last_assistant_message"].as_str());
    let asks = &hub.asks;
    asks.on_event(&n);
    let mention = n["hook_event_name"] == "Mention";
    let card = if mention { None } else { card(agent, &n, now) };
    let started = {
        let mut state = n.clone();
        if mention || card.is_some() {
            state["hook_event_name"] = json!("PermissionRequest");
        }
        let mut all = SESSIONS.lock().unwrap();
        let started = apply(&mut all, agent, &state, now);
        hub.set_feed("agents", feed(&all, now));
        started
    };
    let on_pc = format!("{} is asking on the PC", label(agent));
    if mention {
        if started {
            let mut a = AgentAskMore::default();
            a.ask.title = n["tool_input"]["text"].as_str().unwrap_or_default().chars().take(160).collect();
            a.ask.project = project(&n);
            asks.notice(&a, "", &on_pc);
        }
        return json!({});
    }
    let Some(card) = card else { return json!({}) };
    if asks.take_terminal_bound(&n) {
        asks.notice(&card, "", &on_pc);
        return json!({});
    }
    let route = hub.config.borrow().integrations.ai_questions.route_for(agent);
    let delivery = crate::asks::delivery(route, &card.ask.kind);
    if delivery == Delivery::Terminal {
        asks.notice(&card, "", &on_pc);
        return json!({});
    }
    if !asks.has_phone() {
        return json!({});
    }
    let out = decide(asks, &n, card, delivery, agent == "opencode", pid).await;
    match reply(agent, v, &out) {
        Value::Null => json!({}),
        r => r,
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

    /// Events as the real programs sent them (see the top of this file).
    fn q() -> Value {
        json!([{ "question": "Which color?", "header": "Color", "options": [{ "label": "Red", "description": "warm" }, { "label": "Blue", "description": "cold" }] }])
    }
    fn events() -> [(&'static str, Value); 4] {
        let mut cq = q();
        cq[0]["id"] = json!("color");
        let mut gq = q();
        gq[0]["type"] = json!("choice");
        [
            ("codex", json!({ "session_id": "s", "cwd": "/w/app", "hook_event_name": "PreToolUse", "tool_name": "request_user_input", "tool_input": { "questions": cq }, "tool_use_id": "c1" })),
            ("gemini", json!({ "session_id": "s", "cwd": "/w/app", "hook_event_name": "BeforeTool", "tool_name": "ask_user", "tool_input": { "questions": gq } })),
            ("copilot", json!({ "sessionId": "s", "cwd": "/w/app", "toolCallId": "c1", "toolName": "ask_user", "toolArgs": { "message": "Which color?", "requestedSchema": { "properties": { "color": { "type": "string", "title": "Color", "enum": ["Red", "Blue"] } }, "required": ["color"] } } })),
            ("opencode", json!({ "type": "question.asked", "cwd": "/w/app", "properties": { "id": "q1", "sessionID": "s", "questions": q() } })),
        ]
    }
    fn asks(phone: bool) -> (Arc<Asks>, Option<crate::asks::PhoneLink>) {
        let a = Arc::new(Asks::with_times(Duration::from_millis(400), Duration::from_secs(5)).with_glance(Duration::from_millis(120)));
        let link = phone.then(|| {
            let mut l = crate::asks::PhoneLink::new(a.clone());
            l.set(true);
            l
        });
        (a, link)
    }

    #[test]
    fn every_agents_question_makes_the_same_card() {
        for (agent, v) in events() {
            let c = card(agent, &normal(agent, &v), 1).unwrap_or_else(|| panic!("{agent}"));
            assert_eq!((c.ask.agent.as_str(), c.ask.kind.as_str(), c.ask.project.as_str()), (agent, "question", "app"));
            assert_eq!(c.ask.title, format!("{} has a question", label(agent)));
            let q = &c.ask.questions[0];
            assert_eq!((q.question.as_str(), q.header.as_str(), q.options[1].label.as_str()), ("Which color?", "Color", "Blue"), "{agent}");
        }
        // A secret stays in Codex's box; yes/no gets its two buttons.
        let mut v = events()[0].1.clone();
        v["tool_input"]["questions"][0]["isSecret"] = json!(true);
        assert!(card("codex", &normal("codex", &v), 1).is_none());
        let v = json!({ "session_id": "s", "hook_event_name": "BeforeTool", "tool_name": "ask_user", "tool_input": { "questions": [{ "question": "Deploy?", "header": "D", "type": "yesno" }] } });
        assert_eq!(card("gemini", &normal("gemini", &v), 1).unwrap().ask.questions[0].options.len(), 2);
    }

    #[tokio::test]
    async fn the_phones_answer_goes_back_in_each_agents_words() {
        for (agent, v) in events() {
            let (a, _p) = asks(true);
            let n = normal(agent, &v);
            let (a2, both) = (a.clone(), agent == "opencode");
            let c = card(agent, &n, 1).unwrap();
            let t = tokio::spawn(async move { decide(&a2, &n, c, Delivery::Both, both, None).await });
            tokio::time::sleep(Duration::from_millis(30)).await;
            let id = a.list.borrow().asks[0].ask.id.clone();
            assert!(a.answer(&id, AgentAnswer::Answers(vec![("Which color?".into(), "Blue".into())])));
            let r = reply(agent, &v, &t.await.unwrap());
            let reason = match agent {
                "opencode" => {
                    assert_eq!(r, json!({ "answers": [["Blue"]] }));
                    continue;
                }
                "codex" => {
                    assert_eq!(r["hookSpecificOutput"]["permissionDecision"], "deny");
                    &r["hookSpecificOutput"]["permissionDecisionReason"]
                }
                "gemini" => &r["reason"],
                _ => &r["permissionDecisionReason"],
            };
            assert!(reason.as_str().unwrap().contains("\"Which color?\" = \"Blue\""), "{agent}: {r}");
        }
    }

    #[tokio::test]
    async fn untouched_or_answered_on_the_pc_the_agents_own_box_decides() {
        for (agent, v) in events() {
            let (a, _p) = asks(true);
            let n = normal(agent, &v);
            let (a2, n2, both) = (a.clone(), n.clone(), agent == "opencode");
            let c = card(agent, &n, 1).unwrap();
            let t = tokio::spawn(async move { decide(&a2, &n2, c, Delivery::Both, both, None).await });
            tokio::time::sleep(Duration::from_millis(if both { 30 } else { 250 })).await;
            if !both {
                assert!(t.is_finished(), "{agent}: the box shows after the glance");
                assert_eq!(a.list.borrow().in_terminal.len(), 1, "{agent}: the card says where it went");
            }
            // The PC's box was answered.
            let done = match agent {
                "codex" => json!({ "session_id": "s", "hook_event_name": "PostToolUse", "tool_name": "request_user_input", "tool_input": v["tool_input"], "tool_use_id": "c1" }),
                "gemini" => json!({ "session_id": "s", "hook_event_name": "AfterTool", "tool_name": "ask_user", "tool_input": v["tool_input"] }),
                "copilot" => { let mut d = v.clone(); d["toolResult"] = json!({ "resultType": "success" }); d }
                _ => json!({ "type": "question.replied", "properties": { "sessionID": "s", "requestID": "q1", "answers": [["Red"]] } }),
            };
            a.on_event(&normal(agent, &done));
            assert!(a.list.borrow().asks.is_empty(), "{agent}: the card folds");
            assert_eq!(a.list.borrow().ended[0].result, "Answered", "{agent}");
            assert_eq!(reply(agent, &v, &t.await.unwrap()), Value::Null, "{agent}: nothing is made up");
        }
    }

    #[test]
    fn permissions_only_where_the_agent_really_asks() {
        let codex = json!({ "session_id": "s", "cwd": "/w/app", "hook_event_name": "PermissionRequest", "tool_name": "Bash", "tool_input": { "command": "rm -rf build", "description": "Clean up" } });
        let c = card("codex", &normal("codex", &codex), 1).unwrap();
        assert_eq!((c.ask.title.as_str(), c.ask.preview.as_str(), c.risk.as_str(), c.ask.can_always), ("Clean up", "rm -rf build", "danger", false));
        let r = reply("codex", &codex, &Outcome::Deny("use trash".into()));
        assert_eq!(r["hookSpecificOutput"]["decision"], json!({ "behavior": "deny", "message": "The user denied this (in Mira). They say: use trash" }));
        // Fields Codex refuses must never be sent.
        assert_eq!(reply("codex", &codex, &Outcome::Always)["hookSpecificOutput"]["decision"], json!({ "behavior": "allow" }));

        let oc = json!({ "type": "permission.asked", "cwd": "/w/app", "properties": { "id": "p1", "sessionID": "s", "permission": "bash", "patterns": ["touch x"], "metadata": { "command": "touch x" }, "always": ["touch *"] } });
        let c = card("opencode", &normal("opencode", &oc), 1).unwrap();
        assert_eq!((c.ask.preview.as_str(), c.scopes[0].label.as_str()), ("touch x", "touch *"));
        assert_eq!(reply("opencode", &oc, &Outcome::Always), json!({ "reply": "always" }));

        // Gemini and Copilot: a mention, and never an allow.
        let g = json!({ "session_id": "s", "hook_event_name": "Notification", "notification_type": "ToolPermission", "details": { "type": "exec", "command": "touch x" } });
        let cp = json!({ "sessionId": "s", "notification_type": "permission_prompt", "message": "Run command: touch x" });
        for (agent, v) in [("gemini", g), ("copilot", cp)] {
            let n = normal(agent, &v);
            assert_eq!(n["hook_event_name"], "Mention", "{agent}");
            assert!(card(agent, &n, 1).is_none());
            assert_eq!(reply(agent, &v, &Outcome::Allow), Value::Null);
        }
        let pre = json!({ "hookName": "permissionRequest", "sessionId": "s", "toolName": "bash", "toolInput": {} });
        assert!(normal("copilot", &pre).is_null());
    }

    #[tokio::test]
    async fn a_permission_answered_in_opencode_folds_the_card_as_allowed() {
        let (a, _p) = asks(true);
        let v = json!({ "type": "permission.asked", "properties": { "id": "p1", "sessionID": "s", "permission": "bash", "metadata": { "command": "touch x" } } });
        let n = normal("opencode", &v);
        let c = card("opencode", &n, 1).unwrap();
        let a2 = a.clone();
        let t = tokio::spawn(async move { decide(&a2, &n, c, Delivery::Both, true, None).await });
        tokio::time::sleep(Duration::from_millis(30)).await;
        a.on_event(&normal("opencode", &json!({ "type": "permission.replied", "properties": { "sessionID": "s", "requestID": "p1", "reply": "once" } })));
        assert_eq!(a.list.borrow().ended[0].result, "Allowed");
        assert_eq!(t.await.unwrap(), Outcome::Native);
    }
}
