//! `mirad mcp`: Mira's MCP server (stdio, MCP 2025-11-25), so Claude Code
//! can ask a question in the terminal and on the phone at once.
//!
//! A hook can't do that: Claude Code shows its own dialog only after the
//! PreToolUse hook returns, so while the phone waits the terminal is
//! blocked. An MCP tool can: on `tools/call ask` this server sends Claude
//! Code an `elicitation/create` (form mode), which it shows in the terminal
//! right away, and at the same time puts the card on the phone through the
//! daemon. The first answer wins; when it's the phone's, the form is
//! withdrawn with `notifications/cancelled` (Claude Code closes it).
//!
//! Deprecated: 1.15–1.16 had the PreToolUse hook deny AskUserQuestion in
//! "both" mode and send Claude here. Now "both" always uses Claude Code's
//! own AskUserQuestion (see [`crate::asks::decide`]), the installer no
//! longer registers this server and its Update unregisters it. It still
//! answers, so a session started with an old registration keeps working;
//! its instructions and description send Claude back to AskUserQuestion.
//! All routes work here (see [`Flow`]).
//!
//! Like `mirad hook` it runs without tokio, clap or logging (Claude Code
//! starts one per session): std threads, and plain HTTP to the daemon on
//! loopback. The daemon half is [`stream`], behind `/api/claude-mcp-ask`.
//!
//! Claude Code's form takes only flat primitive fields (string, number,
//! integer, boolean, plain string enum): `oneOf`, `anyOf` and arrays turn
//! into text boxes or are refused. So to look like Claude Code's own box,
//! each question gets a form of its own, one after the other: the question
//! as its message, a single choice as one string enum of the labels (their
//! descriptions in the field's description), a multi-select one boolean
//! per option, titled with just the label, and an optional "Type
//! something" field (see [`form_of`]).

use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Newest first; an older client gets its own version back.
const PROTOCOLS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];

// Mira no longer points Claude here: AskUserQuestion itself shows on
// the phone (through Mira's hook). This only keeps a server registered by
// 1.15–1.16 from steering Claude away from it until Update removes it.
const INSTRUCTIONS: &str = "Use AskUserQuestion to ask the user questions: Mira already shows them on the \
user's phone. This server's `ask` tool is deprecated and only kept for older setups.";

// Every other app: Mira's tool is the way to reach the user.
const INSTRUCTIONS_ASK: &str = "Use this server's `ask` tool whenever you need the user to decide something, pick an option or \
fill in a detail before you go on, unless you have a question tool of your own. It shows the question on the user's PC and phone \
and returns their answer.";
const CHAT_INSTEAD: &str = "Mira can't show this question: this client doesn't support MCP elicitation (forms) and \
no phone is connected. Ask the user in chat instead.";

/// What an ask waits for: the client's answer to the form, a line from
/// the daemon about the phone's card, or the client cancelling the call.
#[derive(Debug)]
pub enum Ev {
    /// The client's response to our `elicitation/create` (the whole message).
    Form(Value),
    /// One event line from the daemon (see [`stream`]).
    Phone(Value),
    /// The daemon's stream ended (it went away, or the card is done).
    PhoneEnd,
    /// `notifications/cancelled` for the tool call.
    Cancel,
}

/// The daemon's answer to opening an ask (its first line).
pub struct Opened {
    /// The card's id ("" without a card).
    pub id: String,
    /// The route for the session's profile ("both", "phone_first"…).
    pub route: String,
    /// A card is on the phone; its events follow as [`Ev::Phone`].
    pub card: bool,
    /// Stops the event stream (drops the connection).
    pub close: Option<Box<dyn FnOnce() + Send>>,
}

/// The daemon as the MCP server sees it (a fake in tests).
pub trait Daemon: Send + Sync {
    /// Registers the ask (`body`: questions, cwd, profile…); the card's
    /// events go to `tx`. None: the daemon isn't there.
    fn open(&self, body: &Value, tx: Sender<Ev>) -> Option<Opened>;
    /// Ends card `id`: `how` "terminal" (answered or declined there) or
    /// "gone" (the call was cancelled).
    fn end(&self, id: &str, how: &str, result: &str);
}

/// Where this server runs: the Claude Code profile, folder and process.
#[derive(Clone, Debug, Default)]
pub struct Ctx {
    pub profile: String,
    pub cwd: String,
    pub pid: Option<u32>,
}

/// One question as AskUserQuestion has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Q {
    pub question: String,
    pub header: String,
    pub options: Vec<(String, String)>,
    pub multi: bool,
}

pub fn questions(args: &Value) -> Vec<Q> {
    args["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|q| Q {
            question: q["question"].as_str().unwrap_or_default().into(),
            header: q["header"].as_str().unwrap_or_default().into(),
            options: q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|o| {
                    (o["label"].as_str().unwrap_or_default().into(), o["description"].as_str().unwrap_or_default().into())
                })
                .collect(),
            multi: q["multiSelect"].as_bool().unwrap_or(false),
        })
        .filter(|q| !q.question.trim().is_empty())
        .collect()
}

/// The tool, with AskUserQuestion's input.
pub fn tool() -> Value {
    json!({
        "name": "ask",
        "title": "Ask the user (old Mira form; use AskUserQuestion)",
        "description": "Deprecated: use AskUserQuestion, which Mira already shows on the user's phone. Kept only for \
            older setups. Takes exactly AskUserQuestion's input, shows it as a form in the terminal and on the phone, \
            and returns the chosen option label(s) per question, or the user's own words.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "questions": {
                    "type": "array",
                    "description": "Questions to ask the user (1-4).",
                    "minItems": 1,
                    "maxItems": 4,
                    "items": {
                        "type": "object",
                        "properties": {
                            "question": { "type": "string", "description": "The complete question, ending with a question mark." },
                            "header": { "type": "string", "description": "Very short label shown as a chip (max 12 chars)." },
                            "options": {
                                "type": "array",
                                "description": "The choices (2-4). The user can always type their own answer instead.",
                                "minItems": 2,
                                "maxItems": 4,
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "label": { "type": "string", "description": "The choice, 1-5 words." },
                                        "description": { "type": "string", "description": "What this choice means." }
                                    },
                                    "required": ["label", "description"]
                                }
                            },
                            "multiSelect": { "type": "boolean", "description": "Allow picking several options.", "default": false }
                        },
                        "required": ["question", "header", "options", "multiSelect"]
                    }
                }
            },
            "required": ["questions"]
        }
    })
}

/// The same tool for every other app, where it's no second way to ask.
pub fn tool_for_all() -> Value {
    let mut t = tool();
    t["title"] = json!("Ask the user");
    t["description"] = json!(
        "Ask the user 1-4 multiple-choice questions and wait for the answer. They see it on their PC and their phone and can also type \
         their own answer. Use it when you need a decision, a preference or a missing detail; don't use it for things you can find out yourself."
    );
    // It changes nothing, so apps needn't ask before it may ask.
    t["annotations"] = json!({ "readOnlyHint": true, "destructiveHint": false, "openWorldHint": false });
    t
}

/// The `elicitation/create` params for question `i` of `qs` (one form per
/// question, as Claude Code's box shows one question per tab).
pub fn form_of(qs: &[Q], i: usize) -> Value {
    let q = &qs[i];
    let mut props = serde_json::Map::new();
    // A description that only repeats its label says nothing.
    let desc = |l: &str, d: &str| Some(d.trim().to_string()).filter(|d| !d.is_empty() && !d.eq_ignore_ascii_case(l.trim()));
    if q.multi {
        for (j, (label, d)) in q.options.iter().enumerate() {
            let mut f = json!({ "type": "boolean", "title": label, "default": false });
            if let Some(d) = desc(label, d) {
                f["description"] = json!(d);
            }
            props.insert(format!("o{}", j + 1), f);
        }
    } else {
        // Every option's description under the one field, as the box
        // lists them under their labels. On one line: Claude Code's form
        // shows a newline as a stray glyph.
        let lines: Vec<String> = q.options.iter().map(|(l, d)| desc(l, d).map_or(l.clone(), |d| format!("{l}: {d}"))).collect();
        let title = if q.header.trim().is_empty() { "Answer".to_string() } else { q.header.trim().to_string() };
        props.insert(
            "choice".into(),
            json!({ "type": "string", "title": title, "description": lines.join(" · "),
                    "enum": q.options.iter().map(|(l, _)| l.clone()).collect::<Vec<_>>() }),
        );
    }
    // Not required, and no choice required either: typed words alone are
    // an answer, as "Type something." is in the box.
    props.insert("other".into(), json!({ "type": "string", "title": "Type something", "description": "Your own answer (optional)" }));
    let message = if qs.len() > 1 { format!("{} ({}/{})", q.question, i + 1, qs.len()) } else { q.question.clone() };
    json!({
        "mode": "form",
        "message": message,
        "requestedSchema": { "type": "object", "properties": props },
    })
}

/// The answer to question `i` in its accepted form's `content`.
pub fn answer_of(qs: &[Q], i: usize, content: &Value) -> (String, String) {
    let q = &qs[i];
    let other = content["other"].as_str().unwrap_or_default().trim().to_string();
    let answer = if q.multi {
        let mut picked: Vec<String> = q
            .options
            .iter()
            .enumerate()
            .filter(|(j, _)| content[format!("o{}", j + 1)] == true)
            .map(|(_, (l, _))| l.clone())
            .collect();
        if !other.is_empty() {
            picked.push(other);
        }
        if picked.is_empty() { "(nothing selected)".to_string() } else { picked.join(", ") }
    } else {
        // Typed words replace the choice, as in the box.
        match (content["choice"].as_str().unwrap_or_default(), other.as_str()) {
            ("", "") => "(no answer)".to_string(),
            (_, o) if !o.is_empty() => o.to_string(),
            (v, _) => v.to_string(),
        }
    };
    (q.question.clone(), answer)
}

/// The tool's result text, worded like AskUserQuestion's so Claude reads it
/// the same, plus where it was answered. No `structuredContent`: Claude
/// Code would give Claude that instead of the text.
pub fn answered(qs: &[Q], answers: &[(String, String)], source: &str) -> Value {
    let parts: Vec<String> = qs
        .iter()
        .map(|q| {
            let a = answers.iter().find(|(t, _)| *t == q.question).map_or("(no answer)", |(_, a)| a.as_str());
            format!("\"{}\"=\"{a}\"", q.question)
        })
        .collect();
    text(&format!(
        "User has answered your questions: {}. You can now continue with the user's answers in mind. ({source})",
        parts.join(", ")
    ))
}

fn text(t: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": t }] })
}

fn error_text(t: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": t }], "isError": true })
}

/// How the phone answered, as the daemon sends it (`[[question, answer]…]`).
fn pairs(v: &Value) -> Vec<(String, String)> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| Some((p[0].as_str()?.to_string(), p[1].as_str()?.to_string())))
        .filter(|(_, a)| !a.trim().is_empty())
        .collect()
}

/// The app that started this server, from its `clientInfo`: (id, name) as
/// the card shows it. Claude Code is "claude".
pub fn client_of(info: &Value) -> (String, String) {
    let name = info["name"].as_str().unwrap_or_default();
    let l = name.to_lowercase();
    let known = [
        ("claude-code", "claude"),
        ("codex", "codex"),
        ("claude-ai", "claude-desktop"),
        ("claude", "claude-desktop"),
        ("cursor", "cursor"),
        ("visual studio code", "vscode"),
        ("vscode", "vscode"),
        ("windsurf", "windsurf"),
        ("lmstudio", "lmstudio"),
        ("lm studio", "lmstudio"),
        ("gemini", "gemini"),
        ("copilot", "copilot"),
        ("opencode", "opencode"),
    ];
    if let Some((_, id)) = known.iter().find(|(k, _)| l.starts_with(k)) {
        return (id.to_string(), crate::agents::label(id));
    }
    let shown: String = info["title"].as_str().filter(|t| !t.trim().is_empty()).unwrap_or(name).trim().chars().take(24).collect();
    let id: String = l.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).take(24).collect();
    if shown.is_empty() { ("app".into(), "An app".into()) } else { (id, shown) }
}

struct Server<W: Write + Send> {
    /// See [`client_of`].
    client: Mutex<(String, String)>,
    out: Mutex<W>,
    caps: Mutex<Value>,
    /// Our open elicitations by request id (JSON text) → their ask.
    forms: Mutex<HashMap<String, Sender<Ev>>>,
    /// Tool calls in progress by request id (JSON text) → their ask.
    calls: Mutex<HashMap<String, Sender<Ev>>>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
    next: AtomicU64,
    daemon: Box<dyn Daemon>,
    ctx: Ctx,
    log: Option<Mutex<std::fs::File>>,
}

impl<W: Write + Send> Server<W> {
    fn log(&self, dir: &str, v: &Value) {
        if let Some(f) = &self.log {
            let line = json!({ "t": crate::unix_now(), "pid": std::process::id(), "dir": dir, "msg": v });
            let _ = writeln!(f.lock().unwrap(), "{line}");
        }
    }

    fn send(&self, v: &Value) {
        self.log("OUT", v);
        let mut out = self.out.lock().unwrap();
        let _ = writeln!(out, "{v}");
        let _ = out.flush();
    }

    fn respond(&self, id: &Value, result: Value) {
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    fn respond_error(&self, id: &Value, code: i64, message: &str) {
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }));
    }

    fn claude_code(&self) -> bool {
        self.client.lock().unwrap().0 == "claude"
    }

    /// Spec 2025-11-25: `elicitation: {}` means form mode; with keys, it
    /// needs `form`.
    fn can_form(&self) -> bool {
        match &self.caps.lock().unwrap()["elicitation"] {
            Value::Object(o) => o.is_empty() || o.contains_key("form"),
            _ => false,
        }
    }

    /// Tells the client that call is still waiting for the user (`p`: its
    /// progress token and how often it was told).
    fn progress(&self, p: &(Value, AtomicU64)) {
        if !p.0.is_null() {
            let n = p.1.fetch_add(1, Ordering::Relaxed) + 1;
            self.send(&json!({ "jsonrpc": "2.0", "method": "notifications/progress",
                "params": { "progressToken": p.0, "progress": n, "message": "Waiting for the user's answer" } }));
        }
    }

    /// Sends the form for question `i`; its answer comes to `tx`.
    fn elicit(&self, qs: &[Q], i: usize, tx: &Sender<Ev>) -> String {
        let id = format!("mira-{}", self.next.fetch_add(1, Ordering::Relaxed));
        self.forms.lock().unwrap().insert(json!(id).to_string(), tx.clone());
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": "elicitation/create", "params": form_of(qs, i) }));
        id
    }

    /// Withdraws form `id` (Claude Code closes it); a late answer to it is
    /// dropped.
    fn withdraw(&self, id: &str, reason: &str) {
        if self.forms.lock().unwrap().remove(&json!(id).to_string()).is_some() {
            self.send(&json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": id, "reason": reason } }));
        }
    }

    fn handle(self: &Arc<Self>, m: Value)
    where
        W: 'static,
    {
        let id = m.get("id").cloned();
        let method = m["method"].as_str().map(str::to_string);
        match (method, id) {
            (Some(method), Some(id)) => self.request(&method, id, &m["params"]),
            (Some(method), None) => {
                if method == "notifications/cancelled"
                    && let Some(tx) = self.calls.lock().unwrap().get(&m["params"]["requestId"].to_string())
                {
                    let _ = tx.send(Ev::Cancel);
                }
            }
            // A response to one of our requests (a form).
            (None, Some(id)) => {
                if let Some(tx) = self.forms.lock().unwrap().remove(&id.to_string()) {
                    let _ = tx.send(Ev::Form(m));
                }
            }
            (None, None) => {}
        }
    }

    fn request(self: &Arc<Self>, method: &str, id: Value, params: &Value)
    where
        W: 'static,
    {
        match method {
            "initialize" => {
                *self.caps.lock().unwrap() = params["capabilities"].clone();
                *self.client.lock().unwrap() = client_of(&params["clientInfo"]);
                let asked = params["protocolVersion"].as_str().unwrap_or_default();
                let version = PROTOCOLS.iter().find(|p| **p == asked).unwrap_or(&PROTOCOLS[0]);
                self.respond(
                    &id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": { "tools": { "listChanged": false } },
                        "serverInfo": { "name": "mira", "title": "Mira", "version": env!("CARGO_PKG_VERSION") },
                        "instructions": if self.claude_code() { INSTRUCTIONS } else { INSTRUCTIONS_ASK },
                    }),
                );
            }
            "ping" => self.respond(&id, json!({})),
            "tools/list" => self.respond(&id, json!({ "tools": [if self.claude_code() { tool() } else { tool_for_all() }] })),
            "tools/call" if params["name"] == "ask" => {
                let qs = questions(&params["arguments"]);
                if qs.is_empty() {
                    return self.respond(&id, error_text("questions[] is required: 1-4 questions, each with a question, a header and options."));
                }
                let (tx, rx) = channel();
                let key = id.to_string();
                self.calls.lock().unwrap().insert(key.clone(), tx.clone());
                let me = self.clone();
                let raw = params["arguments"]["questions"].clone();
                let tool_use_id = params["_meta"]["claudecode/toolUseId"].as_str().unwrap_or_default().to_string();
                let token = params["_meta"]["progressToken"].clone();
                let t = std::thread::spawn(move || {
                    let result = Flow::new(&me, &qs, tx, token).run(&raw, &tool_use_id, rx);
                    me.calls.lock().unwrap().remove(&key);
                    // Cancelled: per the spec, no response.
                    if let Some(r) = result {
                        me.respond(&id, r);
                    }
                });
                self.threads.lock().unwrap().push(t);
            }
            "tools/call" => self.respond_error(&id, -32602, &format!("Unknown tool: {}", params["name"])),
            // Includes `server/discover` (a newer client's probe): -32601
            // makes Claude Code fall back to `initialize`.
            _ => self.respond_error(&id, -32601, &format!("Method not found: {method}")),
        }
    }
}

/// One `ask` call, from the daemon's route and the client's capabilities
/// to its result:
/// - "terminal", or no phone: the form only (no form either: an error that
///   says to ask in chat);
/// - "both": the form and the card at once, the first answer wins; Esc in
///   the form leaves the phone (if there is one) to answer;
/// - "phone_first" / "phone": the card first (its glance or two minutes per
///   question, as for the hook); untouched or timed out, the form shows
///   what the phone didn't answer.
struct Flow<'a, W: Write + Send> {
    srv: &'a Server<W>,
    /// See [`Server::progress`].
    progress: (Value, AtomicU64),
    qs: &'a [Q],
    tx: Sender<Ev>,
    /// The open form's id and question.
    form: Option<(String, usize)>,
    /// The questions still to come in the terminal, after the open one.
    queue: Vec<usize>,
    /// What the terminal's forms answered so far.
    from_term: Vec<(String, String)>,
    /// The form was dismissed (Esc, or the client couldn't show it).
    dismissed: bool,
    card: String,
    phone_live: bool,
    /// What the phone answered before its time ran out.
    from_phone: Vec<(String, String)>,
}

impl<'a, W: Write + Send> Flow<'a, W> {
    fn new(srv: &'a Server<W>, qs: &'a [Q], tx: Sender<Ev>, token: Value) -> Self {
        Self {
            srv,
            progress: (token, AtomicU64::new(0)),
            qs,
            tx,
            form: None,
            queue: Vec::new(),
            from_term: Vec::new(),
            dismissed: false,
            card: String::new(),
            phone_live: false,
            from_phone: Vec::new(),
        }
    }

    /// Asks `which` in the terminal, one form after the other.
    fn open_forms(&mut self, mut which: Vec<usize>) {
        if which.is_empty() {
            return;
        }
        let first = which.remove(0);
        self.queue = which;
        let id = self.srv.elicit(self.qs, first, &self.tx);
        self.form = Some((id, first));
    }

    /// Everything answered so far, the phone's first.
    fn so_far(&self) -> Vec<(String, String)> {
        let mut all = self.from_phone.clone();
        all.extend(self.from_term.iter().filter(|(q, _)| !all.iter().any(|(t, _)| t == q)).cloned().collect::<Vec<_>>());
        all
    }

    /// Where the answers so far came from, for the result.
    fn source(&self) -> &'static str {
        match (self.from_phone.is_empty(), self.from_term.is_empty()) {
            (false, false) => "answered on the phone and in the terminal",
            (true, false) => "answered in the terminal",
            // The PC's question page or the phone.
            _ if !self.srv.can_form() && !self.srv.claude_code() => "answered in Mira",
            _ => "answered on the phone",
        }
    }

    /// The questions nobody has answered.
    fn rest(&self) -> Vec<usize> {
        let all = self.so_far();
        (0..self.qs.len()).filter(|&i| !all.iter().any(|(q, _)| *q == self.qs[i].question)).collect()
    }

    /// The phone is out (handed off, timed out, gone): the form, if it
    /// isn't up already, else the result without it.
    fn phone_out(&mut self) -> Option<Value> {
        self.phone_live = false;
        if self.form.is_some() {
            return None;
        }
        let rest = self.rest();
        if rest.is_empty() {
            return Some(answered(self.qs, &self.so_far(), self.source()));
        }
        if !self.dismissed && self.srv.can_form() {
            self.open_forms(rest);
            return None;
        }
        Some(self.unanswered())
    }

    /// Nobody answered (all or the rest): what was answered is kept.
    fn unanswered(&self) -> Value {
        if self.so_far().is_empty() {
            if self.dismissed {
                text("The user dismissed the question without answering. Ask in chat if you still need an answer, or continue with your best judgement.")
            } else {
                text("The user didn't answer in time. Ask in chat if you still need an answer, or continue with your best judgement.")
            }
        } else {
            let open: Vec<String> = self.rest().iter().map(|&i| format!("\"{}\"", self.qs[i].question)).collect();
            let mut r = answered(self.qs, &self.so_far(), self.source());
            r["content"][0]["text"] = json!(format!(
                "{} These are still unanswered: {}; ask in chat if you need them.",
                r["content"][0]["text"].as_str().unwrap_or_default(),
                open.join(", ")
            ));
            r
        }
    }

    fn end_card(&self, how: &str, result: &str) {
        if self.phone_live {
            self.srv.daemon.end(&self.card, how, result);
        }
    }

    fn run(mut self, raw: &Value, tool_use_id: &str, rx: Receiver<Ev>) -> Option<Value> {
        let can_form = self.srv.can_form();
        let ctx = &self.srv.ctx;
        let body = json!({
            "questions": raw, "cwd": ctx.cwd, "profile": ctx.profile, "pid": ctx.pid,
            "tool_use_id": tool_use_id, "form": can_form,
            "agent": self.srv.client.lock().unwrap().0, "agent_name": self.srv.client.lock().unwrap().1,
        });
        let opened = self.srv.daemon.open(&body, self.tx.clone());
        // No daemon: the terminal alone, as with no phone.
        let (route, close) = match opened {
            Some(o) => {
                (self.card, self.phone_live) = (o.id, o.card);
                (o.route, o.close)
            }
            None => (String::new(), None),
        };
        let r = self.wait(&route, can_form, rx);
        if let Some(close) = close {
            close();
        }
        r
    }

    fn wait(&mut self, route: &str, can_form: bool, rx: Receiver<Ev>) -> Option<Value> {
        if !self.phone_live || route == "both" {
            if can_form {
                self.open_forms((0..self.qs.len()).collect());
            } else if !self.phone_live {
                return Some(error_text(CHAT_INSTEAD));
            }
        }
        // `self.tx` is held here, so this only ends with a decision.
        loop {
            let ev = match rx.recv_timeout(PROGRESS) {
                Ok(ev) => ev,
                // Some apps give a tool a minute unless it says it's alive.
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    self.srv.progress(&self.progress);
                    continue;
                }
                Err(_) => break,
            };
            match ev {
                Ev::Cancel => {
                    if let Some((id, _)) = self.form.take() {
                        self.srv.withdraw(&id, "The tool call was cancelled");
                    }
                    self.end_card("gone", "");
                    return None;
                }
                Ev::Form(m) => {
                    let Some((id, i)) = self.form.take() else { continue };
                    if m["id"] != json!(id) {
                        self.form = Some((id, i));
                        continue;
                    }
                    // An error (the client couldn't show it) counts as Esc.
                    match m["result"]["action"].as_str().unwrap_or_default() {
                        "accept" => {
                            self.from_term.push(answer_of(self.qs, i, &m["result"]["content"]));
                            // The next question's form, as the box's next tab.
                            if !self.queue.is_empty() {
                                let next = std::mem::take(&mut self.queue);
                                self.open_forms(next);
                                continue;
                            }
                            self.end_card("terminal", "Answered");
                            return Some(answered(self.qs, &self.so_far(), self.source()));
                        }
                        "decline" => {
                            self.end_card("terminal", "Declined");
                            return Some(text("The user declined to answer (in the terminal). Don't ask again; continue without these answers or ask in chat."));
                        }
                        _ => {
                            self.dismissed = true;
                            if !self.phone_live {
                                return Some(self.unanswered());
                            }
                        }
                    }
                }
                Ev::Phone(e) => {
                    let event = e["event"].as_str().unwrap_or_default();
                    if event != "answer" && event != "skip" && !self.phone_live {
                        continue;
                    }
                    match event {
                        "answer" => {
                            self.phone_live = false;
                            if let Some((id, _)) = self.form.take() {
                                self.srv.withdraw(&id, "Answered on the phone");
                            }
                            self.queue.clear();
                            // The phone's answers win; the terminal's count
                            // for what the phone left out.
                            self.from_phone.extend(pairs(&e["answers"]));
                            return Some(answered(self.qs, &self.so_far(), self.source()));
                        }
                        "skip" => {
                            self.phone_live = false;
                            if let Some((id, _)) = self.form.take() {
                                self.srv.withdraw(&id, "Skipped on the phone");
                            }
                            return Some(text(e["text"].as_str().unwrap_or("The user skipped this question (in Mira).")));
                        }
                        "timeout" => {
                            self.from_phone = pairs(&e["answers"]);
                            if let Some(r) = self.phone_out() {
                                return Some(r);
                            }
                        }
                        // "handoff" (Open on PC), "gone" (the card was
                        // cleared): the terminal's turn.
                        _ => {
                            if let Some(r) = self.phone_out() {
                                return Some(r);
                            }
                        }
                    }
                }
                Ev::PhoneEnd => {
                    if self.phone_live
                        && let Some(r) = self.phone_out()
                    {
                        return Some(r);
                    }
                }
            }
        }
        None
    }
}

/// Runs the server until the client closes stdin; open asks are cancelled
/// then (their cards end) before it returns.
pub fn serve<R: BufRead, W: Write + Send + 'static>(input: R, out: W, daemon: Box<dyn Daemon>, ctx: Ctx) {
    let log = std::env::var_os("MIRA_MCP_LOG")
        .and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok())
        .map(Mutex::new);
    let srv = Arc::new(Server {
        client: Mutex::new(("claude".into(), "Claude Code".into())),
        out: Mutex::new(out),
        caps: Mutex::new(Value::Null),
        forms: Mutex::new(HashMap::new()),
        calls: Mutex::new(HashMap::new()),
        threads: Mutex::new(Vec::new()),
        next: AtomicU64::new(1),
        daemon,
        ctx,
        log,
    });
    for line in input.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            srv.send(&json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } }));
            continue;
        };
        srv.log("IN", &msg);
        match msg {
            Value::Array(batch) => batch.into_iter().for_each(|m| srv.handle(m)),
            m => srv.handle(m),
        }
    }
    for tx in srv.calls.lock().unwrap().values() {
        let _ = tx.send(Ev::Cancel);
    }
    let threads = std::mem::take(&mut *srv.threads.lock().unwrap());
    for t in threads {
        let _ = t.join();
    }
}

/// The Claude Code profile this server runs in: CLAUDE_CONFIG_DIR's name
/// ("~/.claude-sol" is "sol"), unset is "default".
pub fn profile_from_env(dir: Option<&str>) -> String {
    match dir.map(|d| d.trim_end_matches(['/', '\\'])).filter(|d| !d.is_empty()) {
        None => "default".into(),
        Some(d) => match crate::asks::profile_of(&format!("{d}/projects/x")) {
            p if p.is_empty() => "default".into(),
            p => p,
        },
    }
}

/// `mirad mcp`.
pub fn run(admin: SocketAddr) {
    let ctx = Ctx {
        profile: profile_from_env(std::env::var("CLAUDE_CONFIG_DIR").ok().as_deref()),
        cwd: std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default(),
        // Our parent is Claude Code: its terminal is what "Open on PC"
        // brings forward.
        #[cfg(unix)]
        pid: Some(std::os::unix::process::parent_id()),
        #[cfg(not(unix))]
        pid: None,
    };
    serve(std::io::stdin().lock(), std::io::stdout(), Box::new(Http { addr: admin }), ctx);
}

/// The daemon over loopback HTTP: `/api/claude-mcp-ask` streams the card's
/// events as JSON lines (chunked), `/api/claude-mcp-ask/end` ends it.
pub struct Http {
    pub addr: SocketAddr,
}

/// How long the daemon may take to answer the open (it answers at once).
const OPEN_WAIT: Duration = Duration::from_secs(5);
/// Silence on the stream longer than this means the daemon is gone (it
/// sends a keep-alive line every [`KEEPALIVE`]).
const STREAM_WAIT: Duration = Duration::from_secs(30);
/// How often a waiting call says it's alive.
const PROGRESS: Duration = Duration::from_secs(15);
/// How often the daemon writes a blank line, so a dropped connection is
/// noticed on both ends.
pub const KEEPALIVE: Duration = Duration::from_secs(5);

impl Daemon for Http {
    fn open(&self, body: &Value, tx: Sender<Ev>) -> Option<Opened> {
        let token = crate::auth::read()?;
        let nonce = crate::auth::nonce();
        let mut s = TcpStream::connect_timeout(&self.addr, Duration::from_secs(1)).ok()?;
        let _ = s.set_nodelay(true);
        s.set_write_timeout(Some(OPEN_WAIT)).ok()?;
        s.set_read_timeout(Some(OPEN_WAIT)).ok()?;
        let body = body.to_string();
        let head = format!(
            "POST /api/claude-mcp-ask HTTP/1.1\r\nHost: {}\r\n{}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.addr,
            crate::auth::headers(&token, &nonce),
            body.len()
        );
        s.write_all(format!("{head}{body}").as_bytes()).ok()?;
        let closer = s.try_clone().ok()?;
        let mut lines = Lines::new(BufReader::new(s), &crate::auth::proof(&token, &nonce))?;
        let first: Value = loop {
            let l = lines.next()?;
            if !l.trim().is_empty() {
                break serde_json::from_str(&l).ok()?;
            }
        };
        let card = first["card"] == true;
        let id = first["id"].as_str().unwrap_or_default().to_string();
        if card {
            lines.r.get_ref().set_read_timeout(Some(STREAM_WAIT)).ok()?;
            std::thread::spawn(move || {
                while let Some(l) = lines.next() {
                    if let Ok(v) = serde_json::from_str::<Value>(&l)
                        && tx.send(Ev::Phone(v)).is_err()
                    {
                        return;
                    }
                }
                let _ = tx.send(Ev::PhoneEnd);
            });
        }
        Some(Opened {
            id,
            route: first["route"].as_str().unwrap_or_default().to_string(),
            card,
            close: Some(Box::new(move || {
                let _ = closer.shutdown(Shutdown::Both);
            })),
        })
    }

    fn end(&self, id: &str, how: &str, result: &str) {
        if id.is_empty() {
            return;
        }
        let body = json!({ "id": id, "how": how, "result": result }).to_string();
        crate::hook::request(self.addr, "POST", "/api/claude-mcp-ask/end", body.as_bytes(), Duration::from_secs(2));
    }
}

/// The lines of an HTTP response body as they arrive (chunked or not).
struct Lines<R: BufRead> {
    r: R,
    chunked: bool,
    buf: Vec<u8>,
    done: bool,
}

impl<R: BufRead> Lines<R> {
    /// Reads the head: None unless it's a 2xx carrying `proof` (the
    /// running mirad's answer to our nonce, see [`crate::auth`]).
    fn new(mut r: R, proof: &str) -> Option<Self> {
        let mut proven = false;
        let mut status = String::new();
        r.read_line(&mut status).ok()?;
        let code = status.split(' ').nth(1).and_then(|c| c.parse::<u16>().ok())?;
        if !(200..300).contains(&code) {
            return None;
        }
        let mut chunked = false;
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).ok()? == 0 {
                return None;
            }
            let h = h.trim_end();
            if h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':')
                && k.trim().eq_ignore_ascii_case(crate::auth::PROOF)
            {
                proven = crate::auth::same(v.trim(), proof);
            }
            if let Some((k, v)) = h.split_once(':')
                && k.trim().eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            }
        }
        proven.then_some(Self { r, chunked, buf: Vec::new(), done: false })
    }

    /// The next whole line (without its end); None at the end or on an
    /// error (a timeout too).
    fn next(&mut self) -> Option<String> {
        loop {
            if let Some(i) = self.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=i).collect();
                return Some(String::from_utf8_lossy(&line).trim_end().to_string());
            }
            if self.done {
                return None;
            }
            if self.chunked {
                let mut size = String::new();
                if self.r.read_line(&mut size).ok()? == 0 {
                    self.done = true;
                    continue;
                }
                let n = usize::from_str_radix(size.trim().split(';').next()?.trim(), 16).ok()?;
                if n == 0 {
                    self.done = true;
                    continue;
                }
                let mut chunk = vec![0; n + 2]; // and its CRLF
                self.r.read_exact(&mut chunk).ok()?;
                self.buf.extend_from_slice(&chunk[..n]);
            } else {
                let mut b = [0u8; 4096];
                match self.r.read(&mut b).ok()? {
                    0 => self.done = true,
                    n => self.buf.extend_from_slice(&b[..n]),
                }
            }
        }
    }
}

// ---------------------------------------------------------------- daemon side

/// The daemon's half of `/api/claude-mcp-ask`: the lines to stream back.
/// The first says whether there's a card (`{"id","route","card"}`); with
/// one, a blank keep-alive every [`KEEPALIVE`] and then one event:
/// `answer` / `skip` (the phone answered or skipped), `timeout` (with the
/// answers so far), `handoff` (Open on PC), `gone` (cleared). The card
/// lives as long as the stream: a dropped connection (the server or its
/// call went away) ends it.
pub fn stream(
    asks: Arc<crate::asks::Asks>,
    route: crate::asks::Route,
    ask: mira_proto::AgentAskMore,
    input: Value,
    pid: Option<u32>,
    profile: &str,
    desk: Option<crate::asks::Desk>,
) -> tokio::sync::mpsc::Receiver<String> {
    use crate::asks::{Waited, mcp_hold};
    use mira_proto::AgentAnswer;
    let (tx, rx) = tokio::sync::mpsc::channel::<String>(4);
    let first = move |id: &str, card: bool| format!("{}\n", json!({ "id": id, "route": route.as_str(), "card": card }));
    let hold = match desk {
        Some(_) => Some(crate::asks::Hold::Both),
        None => mcp_hold(route).filter(|_| asks.has_phone()),
    };
    let Some(hold) = hold else {
        if route == crate::asks::Route::Terminal && asks.has_phone() {
            let who = if ask.ask.agent == "claude" { "Claude".into() } else { crate::agents::label(&ask.ask.agent) };
            asks.notice(&ask, profile, &format!("{who} is asking {}", if ask.ask.agent == "claude" { "in the terminal" } else { "on the PC" }));
        }
        let _ = tx.try_send(first("", false));
        return rx;
    };
    tokio::spawn(async move {
        let (ticket, orx) = match desk {
            Some(d) => asks.open_desk(ask, input, pid, d),
            None => asks.open_hold(ask, input, pid, hold),
        };
        if tx.send(first(&ticket.id, true)).await.is_err() {
            return;
        }
        let waited = asks.wait_on(&ticket, orx);
        let mut waited = std::pin::pin!(waited);
        let got = loop {
            tokio::select! {
                w = &mut waited => break w,
                () = tokio::time::sleep(KEEPALIVE) => {
                    if tx.send("\n".into()).await.is_err() {
                        return;
                    }
                }
                () = tx.closed() => return,
            }
        };
        let skipped = "The user skipped this question (in Mira).";
        let ev = match got {
            Waited::Answer(AgentAnswer::Answers(a)) => json!({ "event": "answer", "answers": a }),
            Waited::Answer(AgentAnswer::Deny) => json!({ "event": "skip", "text": skipped }),
            Waited::Answer(AgentAnswer::DenyWith(m)) => json!({
                "event": "skip",
                "text": format!("The user skipped this question (in Mira) and says: {}", m.trim()),
            }),
            Waited::Answer(AgentAnswer::OpenOnPc) => json!({ "event": "handoff" }),
            Waited::Answer(_) | Waited::Gone => json!({ "event": "gone" }),
            Waited::Timeout(a) => json!({ "event": "timeout", "answers": a }),
        };
        let _ = tx.send(format!("{ev}\n")).await;
        // `ticket` drops here: the card is done.
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::RecvTimeoutError;

    fn theme_and_integrations() -> Value {
        json!({ "questions": [
            { "question": "Which theme should Mira use?", "header": "Theme", "multiSelect": false,
              "options": [{ "label": "Widget", "description": "Apple widget style" }, { "label": "Pebble", "description": "Rounded pebble style" }] },
            { "question": "Which integrations first?", "header": "Integr.", "multiSelect": true,
              "options": [{ "label": "Discord", "description": "voice/mute" }, { "label": "OBS", "description": "scenes" }, { "label": "Cider", "description": "music" }] },
        ] })
    }

    /// What the fake daemon did, and the ask's channel for phone events.
    #[derive(Default)]
    struct Seen {
        opened: Vec<Value>,
        ended: Vec<(String, String, String)>,
        closed: usize,
        tx: Option<Sender<Ev>>,
    }

    struct Fake {
        route: String,
        card: bool,
        seen: Arc<Mutex<Seen>>,
    }

    impl Daemon for Fake {
        fn open(&self, body: &Value, tx: Sender<Ev>) -> Option<Opened> {
            let mut s = self.seen.lock().unwrap();
            s.opened.push(body.clone());
            s.tx = Some(tx);
            let seen = self.seen.clone();
            Some(Opened {
                id: if self.card { "a7".into() } else { String::new() },
                route: self.route.clone(),
                card: self.card,
                close: Some(Box::new(move || seen.lock().unwrap().closed += 1)),
            })
        }
        fn end(&self, id: &str, how: &str, result: &str) {
            self.seen.lock().unwrap().ended.push((id.into(), how.into(), result.into()));
        }
    }

    /// A fake client on the other end of two pipes.
    struct Client {
        to: std::io::PipeWriter,
        from: Receiver<Value>,
        seen: Arc<Mutex<Seen>>,
        server: Option<std::thread::JoinHandle<()>>,
    }

    impl Client {
        fn start(caps: Value, route: &str, card: bool) -> Client {
            Client::start_as("claude-code", caps, route, card)
        }

        fn start_as(app: &str, caps: Value, route: &str, card: bool) -> Client {
            let (srv_in, to) = std::io::pipe().unwrap();
            let (from_srv, srv_out) = std::io::pipe().unwrap();
            let seen = Arc::new(Mutex::new(Seen::default()));
            let daemon = Box::new(Fake { route: route.into(), card, seen: seen.clone() });
            let ctx = Ctx { profile: "sol".into(), cwd: "/home/u/mira".into(), pid: Some(42) };
            let server = std::thread::spawn(move || serve(BufReader::new(srv_in), srv_out, daemon, ctx));
            let (ftx, from) = channel();
            std::thread::spawn(move || {
                for l in BufReader::new(from_srv).lines() {
                    let Ok(l) = l else { return };
                    if ftx.send(serde_json::from_str(&l).unwrap()).is_err() {
                        return;
                    }
                }
            });
            let mut c = Client { to, from, seen, server: Some(server) };
            c.send(json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                "protocolVersion": "2025-11-25", "capabilities": caps, "clientInfo": { "name": app, "version": "0" } } }));
            let init = c.recv();
            assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
            c.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
            c
        }

        fn send(&mut self, v: Value) {
            writeln!(self.to, "{v}").unwrap();
        }

        fn recv(&self) -> Value {
            self.from.recv_timeout(Duration::from_secs(5)).expect("a message from the server")
        }

        fn quiet(&self) -> bool {
            matches!(self.from.recv_timeout(Duration::from_millis(150)), Err(RecvTimeoutError::Timeout))
        }

        fn call(&mut self) {
            self.send(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
                "name": "ask", "arguments": theme_and_integrations(), "_meta": { "claudecode/toolUseId": "toolu_1" } } }));
        }

        /// The phone's side: an event line from the daemon.
        fn phone(&self, ev: Value) {
            // The ask registers with the daemon on its own thread.
            for _ in 0..100 {
                if let Some(tx) = self.seen.lock().unwrap().tx.clone() {
                    tx.send(Ev::Phone(ev)).unwrap();
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("the ask never opened");
        }

        fn result_text(v: &Value) -> String {
            assert_eq!(v["id"], 2, "{v}");
            assert!(v["result"].get("structuredContent").is_none(), "Claude would see that instead of the text");
            v["result"]["content"][0]["text"].as_str().unwrap().to_string()
        }

        fn ended(&self) -> Vec<(String, String, String)> {
            self.seen.lock().unwrap().ended.clone()
        }
    }

    impl Drop for Client {
        fn drop(&mut self) {
            // Closing stdin ends the server; it must not hang.
            let (_, to) = std::io::pipe().unwrap();
            drop(std::mem::replace(&mut self.to, to));
            if let Some(s) = self.server.take() {
                s.join().unwrap();
            }
        }
    }

    fn form_caps() -> Value {
        json!({ "roots": { "listChanged": true }, "elicitation": { "form": {}, "url": {} } })
    }

    #[test]
    fn initialize_lists_the_tool_and_sends_discover_back() {
        let mut c = Client::start(form_caps(), "both", true);
        c.send(json!({ "jsonrpc": "2.0", "id": "server-discover-probe-1", "method": "server/discover", "params": {} }));
        let d = c.recv();
        assert_eq!((d["id"].as_str(), d["error"]["code"].as_i64()), (Some("server-discover-probe-1"), Some(-32601)));
        c.send(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }));
        let t = &c.recv()["result"]["tools"];
        assert_eq!(t.as_array().unwrap().len(), 1);
        assert_eq!(t[0]["name"], "ask");
        let title = t[0]["title"].as_str().unwrap();
        assert!(title.contains("use AskUserQuestion"), "{title}");
        let desc = t[0]["description"].as_str().unwrap();
        assert!(desc.starts_with("Deprecated: use AskUserQuestion") && !desc.contains("instead of AskUserQuestion"), "{desc}");
        assert_eq!(t[0]["inputSchema"]["properties"]["questions"]["items"]["required"], json!(["question", "header", "options", "multiSelect"]));
        c.send(json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" }));
        assert_eq!(c.recv()["result"], json!({}));
        // An older client gets its own protocol.
        let mut old = Client::start(json!({}), "both", true);
        old.send(json!({ "jsonrpc": "2.0", "id": 9, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "claude-code" } } }));
        let r = old.recv();
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
        // AskUserQuestion is Claude's tool; nothing points here any more.
        let i = r["result"]["instructions"].as_str().unwrap();
        assert!(i.contains("Use AskUserQuestion") && !i.contains("mcp__mira__ask") && !i.contains("hook"), "{i}");
        assert_eq!(r["result"]["serverInfo"]["name"], "mira");
    }

    #[test]
    fn the_form_is_flat() {
        let mut c = Client::start(form_caps(), "both", true);
        c.call();
        let e = c.recv();
        assert_eq!(e["method"], "elicitation/create");
        let s = &e["params"]["requestedSchema"];
        assert_eq!(e["params"]["mode"], "form");
        // One question per form: its words are the message, no header.
        assert_eq!(e["params"]["message"], "Which theme should Mira use? (1/2)");
        // Only primitives: no oneOf/anyOf/arrays.
        for (k, p) in s["properties"].as_object().unwrap() {
            let t = p["type"].as_str().unwrap();
            assert!(t == "string" || t == "boolean", "{k}: {p}");
            assert!(p.get("oneOf").is_none() && p.get("anyOf").is_none() && p.get("items").is_none(), "{k}");
        }
        assert_eq!(
            s["properties"]["choice"],
            json!({ "type": "string", "title": "Theme", "enum": ["Widget", "Pebble"], "description": "Widget: Apple widget style · Pebble: Rounded pebble style" })
        );
        assert_eq!(s["properties"]["other"]["title"], "Type something");
        assert_eq!(s["properties"].as_object().unwrap().len(), 2);
        assert!(s.get("required").is_none(), "typed words alone are an answer");
        // The daemon got the ask as AskUserQuestion has it, with where it runs.
        let o = c.seen.lock().unwrap().opened[0].clone();
        assert_eq!(o["questions"], theme_and_integrations()["questions"]);
        assert_eq!((o["profile"].as_str(), o["cwd"].as_str(), o["pid"].as_u64()), (Some("sol"), Some("/home/u/mira"), Some(42)));
        assert_eq!((o["tool_use_id"].as_str(), o["form"].as_bool()), (Some("toolu_1"), Some(true)));
        // A multi-select: one boolean per option, titled with the label.
        let qs = questions(&theme_and_integrations());
        let f = form_of(&qs, 1);
        assert_eq!(f["message"], "Which integrations first? (2/2)");
        let p = &f["requestedSchema"]["properties"];
        assert_eq!(p["o1"], json!({ "type": "boolean", "title": "Discord", "description": "voice/mute", "default": false }));
        assert_eq!(p["o3"]["title"], "Cider");
        assert_eq!(p["other"]["title"], "Type something");
        // A lone question: just its words.
        assert_eq!(form_of(&qs[..1], 0)["message"], "Which theme should Mira use?");
        // Descriptions that repeat the label are left out.
        let same = questions(&json!({ "questions": [{ "question": "Q?", "header": "H", "multiSelect": true,
            "options": [{ "label": "Apple", "description": "apple" }, { "label": "Kiwi", "description": "green" }] }] }));
        let p = &form_of(&same, 0)["requestedSchema"]["properties"];
        assert!(p["o1"].get("description").is_none());
        assert_eq!(p["o2"]["description"], "green");
        let one = questions(&json!({ "questions": [{ "question": "Q?", "header": "", "multiSelect": false,
            "options": [{ "label": "Red", "description": "Red" }, { "label": "Blue", "description": "" }] }] }));
        let c = &form_of(&one, 0)["requestedSchema"]["properties"]["choice"];
        assert_eq!((c["title"].as_str(), c["description"].as_str()), (Some("Answer"), Some("Red · Blue")));
    }

    #[test]
    fn the_phone_first_withdraws_the_form() {
        let mut c = Client::start(form_caps(), "both", true);
        c.call();
        let e = c.recv();
        c.phone(json!({ "event": "answer", "answers": [["Which theme should Mira use?", "Widget"], ["Which integrations first?", "Discord, OBS"]] }));
        let cancel = c.recv();
        assert_eq!(cancel["method"], "notifications/cancelled");
        assert_eq!(cancel["params"]["requestId"], e["id"]);
        let t = Client::result_text(&c.recv());
        assert_eq!(
            t,
            "User has answered your questions: \"Which theme should Mira use?\"=\"Widget\", \"Which integrations first?\"=\"Discord, OBS\". \
             You can now continue with the user's answers in mind. (answered on the phone)"
        );
        // A late answer to the withdrawn form changes nothing.
        c.send(json!({ "jsonrpc": "2.0", "id": e["id"], "result": { "action": "accept", "content": { "choice": "Pebble" } } }));
        assert!(c.quiet());
        assert!(c.ended().is_empty(), "the phone ended its own card");
        assert_eq!(c.seen.lock().unwrap().closed, 1);
    }

    /// The terminal answers question by question; the last form's answer
    /// ends the card.
    #[test]
    fn the_terminal_first_tells_the_daemon() {
        let mut c = Client::start(form_caps(), "both", true);
        c.call();
        let e = c.recv();
        c.send(json!({ "jsonrpc": "2.0", "id": e["id"], "result": { "action": "accept", "content": { "choice": "Pebble" } } }));
        let e2 = c.recv();
        assert_eq!(e2["method"], "elicitation/create");
        assert_eq!(e2["params"]["message"], "Which integrations first? (2/2)");
        assert!(c.ended().is_empty(), "the card stays while questions remain");
        c.send(json!({ "jsonrpc": "2.0", "id": e2["id"], "result": { "action": "accept",
            "content": { "o2": true, "o3": true, "other": "Spotify" } } }));
        let t = Client::result_text(&c.recv());
        assert!(t.contains("\"Which theme should Mira use?\"=\"Pebble\", \"Which integrations first?\"=\"OBS, Cider, Spotify\""), "{t}");
        assert!(t.ends_with("(answered in the terminal)"), "{t}");
        assert_eq!(c.ended(), [("a7".into(), "terminal".into(), "Answered".into())]);
        // Nothing withdrawn: the form is closed already.
        assert!(c.quiet());
    }

    /// The phone answers while the terminal is halfway: the phone's answers
    /// win, the second form is withdrawn.
    #[test]
    fn the_phone_answers_halfway_through_the_forms() {
        let mut c = Client::start(form_caps(), "both", true);
        c.call();
        let e = c.recv();
        c.send(json!({ "jsonrpc": "2.0", "id": e["id"], "result": { "action": "accept", "content": { "choice": "Pebble" } } }));
        let e2 = c.recv();
        c.phone(json!({ "event": "answer", "answers": [["Which integrations first?", "OBS"]] }));
        assert_eq!(c.recv()["params"]["requestId"], e2["id"]);
        let t = Client::result_text(&c.recv());
        assert!(t.contains("=\"Pebble\", \"Which integrations first?\"=\"OBS\"") && t.ends_with("(answered on the phone and in the terminal)"), "{t}");
    }

    #[test]
    fn esc_leaves_it_to_the_phone() {
        let mut c = Client::start(form_caps(), "both", true);
        c.call();
        let e = c.recv();
        c.send(json!({ "jsonrpc": "2.0", "id": e["id"], "result": { "action": "cancel" } }));
        assert!(c.quiet(), "still waiting for the phone");
        c.phone(json!({ "event": "answer", "answers": [["Which theme should Mira use?", "Pebble"]] }));
        let t = Client::result_text(&c.recv());
        assert!(t.contains("=\"Pebble\", \"Which integrations first?\"=\"(no answer)\"") && t.ends_with("(answered on the phone)"), "{t}");
        assert!(c.ended().is_empty());
        // Esc with no phone: dismissed.
        let mut c = Client::start(form_caps(), "both", false);
        c.call();
        let e = c.recv();
        c.send(json!({ "jsonrpc": "2.0", "id": e["id"], "result": { "action": "cancel" } }));
        assert!(Client::result_text(&c.recv()).starts_with("The user dismissed the question"));
        // An error from the client counts as Esc too.
        let mut c = Client::start(form_caps(), "both", false);
        c.call();
        let e = c.recv();
        c.send(json!({ "jsonrpc": "2.0", "id": e["id"], "error": { "code": -32603, "message": "no UI" } }));
        assert!(Client::result_text(&c.recv()).starts_with("The user dismissed"));
    }

    #[test]
    fn other_apps_get_the_tool_as_their_own() {
        let mut c = Client::start_as("codex-mcp-client", json!({}), "both", true);
        c.send(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }));
        let t = c.recv()["result"]["tools"][0].clone();
        assert_eq!(t["title"], "Ask the user");
        assert!(!t.to_string().contains("AskUserQuestion"), "that tool is Claude Code's: {t}");
        c.call();
        assert!(c.quiet());
        c.phone(json!({ "event": "answer", "answers": [["Which theme should Mira use?", "Widget"]] }));
        assert!(Client::result_text(&c.recv()).ends_with("(answered in Mira)"));
        let id = |n: &str| client_of(&json!({ "name": n })).0;
        assert_eq!([id("claude-code"), id("claude-ai"), id("Visual Studio Code"), id("My App!"), id("")], ["claude", "claude-desktop", "vscode", "my-app-", "app"]);
    }

    #[test]
    fn decline_ends_the_card() {
        let mut c = Client::start(form_caps(), "both", true);
        c.call();
        let e = c.recv();
        c.send(json!({ "jsonrpc": "2.0", "id": e["id"], "result": { "action": "decline" } }));
        assert!(Client::result_text(&c.recv()).starts_with("The user declined to answer"));
        assert_eq!(c.ended(), [("a7".into(), "terminal".into(), "Declined".into())]);
    }

    #[test]
    fn no_form_and_no_phone_says_ask_in_chat() {
        let mut c = Client::start(json!({ "roots": {} }), "both", false);
        c.call();
        let r = c.recv();
        assert_eq!(r["result"]["isError"], true);
        assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("Ask the user in chat instead"));
        // A form but the "terminal" route with no form: the same.
        let mut c = Client::start(json!({}), "terminal", false);
        c.call();
        assert_eq!(c.recv()["result"]["isError"], true);
        // No form but a phone: the phone alone.
        let mut c = Client::start(json!({}), "both", true);
        c.call();
        assert!(c.quiet(), "no elicitation for a client without the capability");
        c.phone(json!({ "event": "answer", "answers": [["Which theme should Mira use?", "Widget"]] }));
        assert!(Client::result_text(&c.recv()).ends_with("(answered on the phone)"));
        // `elicitation: {}` is form mode (2025-11-25).
        let mut c = Client::start(json!({ "elicitation": {} }), "terminal", false);
        c.call();
        assert_eq!(c.recv()["method"], "elicitation/create");
    }

    /// Phone first: the card alone; when its time runs out, the form asks
    /// only what the phone didn't answer, and the answers merge.
    #[test]
    fn phone_first_then_the_rest_in_the_terminal() {
        let mut c = Client::start(form_caps(), "phone_first", true);
        c.call();
        assert!(c.quiet(), "no form while the phone has it");
        c.phone(json!({ "event": "timeout", "answers": [["Which theme should Mira use?", "Widget"]] }));
        let e = c.recv();
        assert_eq!(e["method"], "elicitation/create");
        assert_eq!(e["params"]["message"], "Which integrations first? (2/2)", "only the rest");
        c.send(json!({ "jsonrpc": "2.0", "id": e["id"], "result": { "action": "accept", "content": { "o1": true } } }));
        let t = Client::result_text(&c.recv());
        assert!(t.contains("=\"Widget\", \"Which integrations first?\"=\"Discord\"") && t.ends_with("(answered on the phone and in the terminal)"), "{t}");
        assert!(c.ended().is_empty(), "the card timed out by itself");
        // Untouched (nothing answered) or Open on PC: the whole form.
        for ev in [json!({ "event": "timeout", "answers": [] }), json!({ "event": "handoff" })] {
            let mut c = Client::start(form_caps(), "phone", true);
            c.call();
            c.phone(ev);
            let e = c.recv();
            assert_eq!(e["params"]["message"], "Which theme should Mira use? (1/2)");
        }
        // "terminal": the form only (the daemon only sends a notice).
        let mut c = Client::start(form_caps(), "terminal", false);
        c.call();
        assert_eq!(c.recv()["method"], "elicitation/create");
    }

    #[test]
    fn a_skip_on_the_phone_and_a_cancelled_call() {
        let mut c = Client::start(form_caps(), "both", true);
        c.call();
        let e = c.recv();
        c.phone(json!({ "event": "skip", "text": "The user skipped this question on their phone and says: later" }));
        assert_eq!(c.recv()["params"]["requestId"], e["id"]);
        assert!(Client::result_text(&c.recv()).ends_with("says: later"));
        // The client cancels the call: the form is withdrawn, the card
        // ends, and there is no result.
        let mut c = Client::start(form_caps(), "both", true);
        c.call();
        let e = c.recv();
        c.send(json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 2, "reason": "user" } }));
        assert_eq!(c.recv()["params"]["requestId"], e["id"]);
        assert!(c.quiet(), "no response to a cancelled call");
        assert_eq!(c.ended(), [("a7".into(), "gone".into(), String::new())]);
    }

    #[test]
    fn answers_from_booleans_and_the_enum() {
        let qs = questions(&theme_and_integrations());
        let a = |i: usize, c: Value| answer_of(&qs, i, &c).1;
        assert_eq!(a(0, json!({ "choice": "Widget" })), "Widget");
        assert_eq!(a(1, json!({ "o1": true, "o2": false, "o3": true })), "Discord, Cider");
        // Typed words replace a single choice and add to a multi one.
        assert_eq!(a(0, json!({ "choice": "Pebble", "other": " dark " })), "dark");
        assert_eq!(a(0, json!({ "other": "Neither" })), "Neither");
        assert_eq!(a(1, json!({ "o2": true, "other": "Spotify" })), "OBS, Spotify");
        assert_eq!((a(0, json!({})), a(1, json!({}))), ("(no answer)".into(), "(nothing selected)".into()));
        assert_eq!(answer_of(&qs, 1, &json!({})).0, "Which integrations first?");
    }

    #[test]
    fn the_profile_comes_from_claude_config_dir() {
        assert_eq!(profile_from_env(None), "default");
        assert_eq!(profile_from_env(Some("")), "default");
        assert_eq!(profile_from_env(Some("/home/u/.claude")), "default");
        assert_eq!(profile_from_env(Some("/home/u/.claude-sol/")), "sol");
        assert_eq!(profile_from_env(Some("C:\\Users\\u\\.claude-mov")), "mov");
    }

    /// The real client against the daemon's stream over loopback: the
    /// first line, keep-alives, the phone's answer, and the card ending
    /// when the connection drops.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_stream_over_http() {
        use crate::asks::{Asks, PhoneLink, Route};
        let asks = Arc::new(Asks::default());
        let _phone = PhoneLink::new(asks.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let app = {
            let asks = asks.clone();
            let r = axum::Router::new().route(
                "/api/claude-mcp-ask",
                axum::routing::post(move |axum::Json(v): axum::Json<Value>| {
                    let asks = asks.clone();
                    async move {
                        let hook = json!({ "session_id": "s1", "cwd": v["cwd"], "hook_event_name": "PreToolUse",
                            "tool_name": "AskUserQuestion", "tool_input": { "questions": v["questions"] } });
                        let ask = crate::asks::ask_of(&hook, 1).unwrap();
                        let rx = stream(asks, Route::Both, ask, v["questions"].clone(), None, "sol", None);
                        let s = futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|l| (Ok::<_, std::io::Error>(l), rx)) });
                        axum::body::Body::from_stream(s)
                    }
                }),
            );
            crate::admin::protect(r, addr, Arc::new(crate::auth::TEST_TOKEN.into()))
        };
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let body = json!({ "questions": theme_and_integrations()["questions"], "cwd": "/p" });

        let (tx, rx) = channel();
        let b = body.clone();
        let o = tokio::task::spawn_blocking(move || Http { addr }.open(&b, tx)).await.unwrap().unwrap();
        assert!(o.card && o.id.starts_with('a') && o.route == "both");
        let q = asks.list.borrow().clone();
        assert_eq!(q.asks.len(), 1);
        asks.answer(&o.id, mira_proto::AgentAnswer::Answers(vec![("Which theme should Mira use?".into(), "Pebble".into())]));
        let ev = tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(5)).unwrap()).await.unwrap();
        let Ev::Phone(ev) = ev else { panic!("{ev:?}") };
        assert_eq!(ev["event"], "answer");
        assert_eq!(ev["answers"], json!([["Which theme should Mira use?", "Pebble"]]));

        // Closing the connection ends the card (noticed at the next
        // keep-alive at the latest).
        let (tx, _rx) = channel();
        let b = body.clone();
        let o = tokio::task::spawn_blocking(move || Http { addr }.open(&b, tx)).await.unwrap().unwrap();
        assert_eq!(asks.list.borrow().asks.len(), 1);
        (o.close.unwrap())();
        let mut list = asks.list.subscribe();
        tokio::time::timeout(KEEPALIVE * 3, list.wait_for(|l| l.asks.is_empty())).await.unwrap().unwrap();

        // No phone: no card, just the first line.
        drop(_phone);
        let (tx, _rx) = channel();
        let o = tokio::task::spawn_blocking(move || Http { addr }.open(&body, tx)).await.unwrap().unwrap();
        assert!(!o.card && o.id.is_empty());
    }
}
