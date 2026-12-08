//! Automations (G5): when a trigger fires, run the rule's actions in order.
//!
//! Everything is event-driven: rules wake on hub events, focus/OBS changes,
//! and [`happen`] calls from integrations (dev tasks, containers, CI,
//! webhooks, named [`signal`]s). The only timers are the minute check for
//! time-of-day rules and, while an "app launched/closed" rule is on, a
//! light process scan every 3 s (Linux).

use crate::config::{Action, Rule, Trigger};
use crate::hub::{Hub, HubEvent};
use chrono::{Datelike, Local, Timelike};
use mira_proto::PcNotification;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::{info, warn};

/// What happened, in a form triggers can match.
#[derive(Debug, Clone)]
pub enum Happening {
    Focused(String),
    Unfocused(String),
    PhoneConnected,
    PhoneDisconnected,
    Minute {
        hh: u32,
        mm: u32,
        weekday: u8,
    },
    /// `secret` as sent; `lan` = from another machine.
    Webhook {
        name: String,
        secret: Option<String>,
        lan: bool,
        body: String,
    },
    Notification(PcNotification),
    Recording(bool),
    Streaming(bool),
    Mqtt(String, String),
    Launched(String),
    Closed(String),
    /// A named event from an integration ("meeting:started"…).
    Signal(String),
    Task {
        id: String,
        label: String,
        state: String,
    },
    Container {
        name: String,
        state: String,
    },
    Ci {
        repo: String,
        state: String,
    },
    /// A phone reported its battery: `prev` the level before (None: first
    /// report), `level` now.
    PhoneBattery {
        prev: Option<i32>,
        level: i32,
        charging: bool,
    },
}

impl Happening {
    /// One line for the run log.
    pub fn describe(&self) -> String {
        match self {
            Self::Focused(a) => format!("{a} focused"),
            Self::Unfocused(a) => format!("{a} lost focus"),
            Self::PhoneConnected => "phone connected".into(),
            Self::PhoneDisconnected => "phone disconnected".into(),
            Self::Minute { hh, mm, .. } => format!("{hh:02}:{mm:02}"),
            Self::Webhook { name, lan, .. } => {
                format!("webhook {name}{}", if *lan { " (LAN)" } else { "" })
            }
            Self::Notification(n) => format!("notification from {}", n.app),
            Self::Recording(on) => {
                format!("OBS recording {}", if *on { "started" } else { "stopped" })
            }
            Self::Streaming(on) => {
                format!("OBS stream {}", if *on { "started" } else { "stopped" })
            }
            Self::Mqtt(t, _) => format!("MQTT {t}"),
            Self::Launched(a) => format!("{a} launched"),
            Self::Closed(a) => format!("{a} closed"),
            Self::Signal(s) => s.clone(),
            Self::Task { label, state, .. } => format!("task {label}: {state}"),
            Self::Container { name, state } => format!("container {name}: {state}"),
            Self::Ci { repo, state } => format!("CI {repo}: {state}"),
            Self::PhoneBattery { level, charging, .. } => {
                format!("phone battery {level}%{}", if *charging { " (charging)" } else { "" })
            }
        }
    }

    /// Text for `{{payload}}` in actions.
    fn payload(&self) -> String {
        match self {
            Self::Webhook { body, .. } => body.clone(),
            Self::Mqtt(_, p) => p.clone(),
            Self::Notification(n) => format!("{}: {}", n.title, n.body),
            other => other.describe(),
        }
    }
}

fn has(hay: &str, needle: &str) -> bool {
    hay.to_lowercase().contains(&needle.trim().to_lowercase())
}

/// Shortest secret that lets a webhook fire from the LAN. Shorter ones
/// still work from this PC (admin port).
pub const MIN_LAN_SECRET: usize = 16;

/// Constant-time string comparison (webhook secrets).
pub fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

pub fn matches(t: &Trigger, h: &Happening) -> bool {
    match (t, h) {
        (Trigger::AppFocused { app }, Happening::Focused(a)) => {
            !app.trim().is_empty() && has(a, app)
        }
        (Trigger::AppUnfocused { app }, Happening::Unfocused(a)) => {
            !app.trim().is_empty() && has(a, app)
        }
        (Trigger::PhoneConnected, Happening::PhoneConnected) => true,
        (Trigger::PhoneDisconnected, Happening::PhoneDisconnected) => true,
        (Trigger::Time { at, days }, Happening::Minute { hh, mm, weekday }) => {
            let ok_day = days.is_empty() || days.contains(weekday);
            let parsed = at.split_once(':').and_then(|(h, m)| {
                Some((h.trim().parse::<u32>().ok()?, m.trim().parse::<u32>().ok()?))
            });
            ok_day && parsed == Some((*hh, *mm))
        }
        (
            Trigger::Webhook { name, secret },
            Happening::Webhook {
                name: n,
                secret: got,
                lan,
                ..
            },
        ) => {
            name == n
                && match secret.as_deref().filter(|s| !s.is_empty()) {
                    // A short secret is too easy to guess: this PC only.
                    Some(want) if *lan && want.chars().count() < MIN_LAN_SECRET => false,
                    Some(want) => got.as_deref().is_some_and(|g| ct_eq(g, want)),
                    // No secret: only from this PC.
                    None => !lan,
                }
        }
        (Trigger::Notification { app, contains }, Happening::Notification(n)) => {
            app.as_deref().is_none_or(|a| has(&n.app, a))
                && contains
                    .as_deref()
                    .is_none_or(|c| has(&format!("{} {}", n.title, n.body), c))
        }
        (Trigger::ObsRecording { on }, Happening::Recording(r)) => on == r,
        (Trigger::ObsStreaming { on }, Happening::Streaming(s)) => on == s,
        (Trigger::Mqtt { topic, payload }, Happening::Mqtt(t, p)) => {
            crate::feeds::mqtt::topic_matches(topic, t)
                && payload.as_deref().is_none_or(|want| want == p)
        }
        (Trigger::AppLaunched { app }, Happening::Launched(a)) => {
            !app.trim().is_empty() && has(a, app)
        }
        (Trigger::AppClosed { app }, Happening::Closed(a)) => !app.trim().is_empty() && has(a, app),
        (Trigger::MeetingStarted, Happening::Signal(s)) => s == "meeting:started",
        (Trigger::MeetingEnded, Happening::Signal(s)) => s == "meeting:ended",
        (Trigger::DiscordVoice { joined }, Happening::Signal(s)) => {
            s == if *joined {
                "discord:voice_joined"
            } else {
                "discord:voice_left"
            }
        }
        (Trigger::Signal { name }, Happening::Signal(s)) => !name.is_empty() && name == s,
        (Trigger::PhoneCharging { on }, Happening::Signal(s)) => s == if *on { "phone:charging" } else { "phone:unplugged" },
        (Trigger::PhoneBattery { below, above }, Happening::PhoneBattery { prev, level, charging }) => {
            let fell = below.is_some_and(|b| !charging && *level <= b as i32 && prev.is_none_or(|p| p > b as i32));
            let rose = above.is_some_and(|a| *level >= a as i32 && prev.is_none_or(|p| p < a as i32));
            fell || rose
        }
        (
            Trigger::Task { task, state },
            Happening::Task {
                id,
                label,
                state: st,
            },
        ) => {
            !task.trim().is_empty()
                && (task == id || has(label, task))
                && (state.is_empty() || state == st)
        }
        (Trigger::Container { container, state }, Happening::Container { name, state: st }) => {
            (container.trim().is_empty() || has(name, container))
                && (state.is_empty() || state == st)
        }
        (Trigger::Ci { repo, state }, Happening::Ci { repo: r, state: st }) => {
            (repo.trim().is_empty() || repo.trim().eq_ignore_ascii_case(r))
                && (state.is_empty() || state == st)
        }
        _ => false,
    }
}

// ---- happenings from other modules --------------------------------------------------

static TX: OnceLock<mpsc::UnboundedSender<Happening>> = OnceLock::new();

/// Reports something rules may react to (no-op before [`spawn`]).
pub fn happen(h: Happening) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(h);
    }
}

/// A named event for `signal` / meeting / Discord triggers. Integrations
/// call this, e.g. `signal("meeting:started")`, `signal("discord:voice_joined")`.
pub fn signal(name: &str) {
    happen(Happening::Signal(name.to_string()));
}

// ---- run log ----------------------------------------------------------------------

#[derive(Serialize, Clone, Debug)]
pub struct RuleRun {
    /// Unix seconds.
    pub at: u64,
    pub rule: String,
    pub name: String,
    pub trigger: String,
    pub ok: bool,
    pub error: Option<String>,
    pub ms: u64,
    pub test: bool,
}

static LOG: LazyLock<Mutex<VecDeque<RuleRun>>> = LazyLock::new(Default::default);

/// Recent runs, newest first.
pub fn log() -> Vec<RuleRun> {
    LOG.lock().unwrap().iter().rev().cloned().collect()
}

fn record(run: RuleRun) {
    let mut l = LOG.lock().unwrap();
    l.push_back(run);
    while l.len() > 100 {
        l.pop_front();
    }
}

/// `{{rule}}`, `{{trigger}}`, `{{payload}}`, `{{time}}` in message-like
/// fields (never in typed text, keys or URLs).
fn fill(a: &Action, vars: &[(&str, &str)]) -> Action {
    let sub = |s: &str| {
        let mut s = s.to_string();
        for (k, v) in vars {
            s = s.replace(&format!("{{{{{k}}}}}"), v);
        }
        s
    };
    match a {
        Action::Http {
            method,
            url,
            headers,
            body,
        } => Action::Http {
            method: method.clone(),
            url: url.clone(),
            headers: headers.clone(),
            body: body.as_deref().map(sub),
        },
        Action::Toast { text } => Action::Toast { text: sub(text) },
        Action::Mqtt {
            topic,
            payload,
            retain,
        } => Action::Mqtt {
            topic: topic.clone(),
            payload: sub(payload),
            retain: *retain,
        },
        Action::Multi { actions } => Action::Multi {
            actions: actions.iter().map(|a| fill(a, vars)).collect(),
        },
        other => other.clone(),
    }
}

/// Runs a rule's actions in order, stopping at the first failure, and logs it.
async fn execute(hub: Arc<Hub>, r: Rule, trigger: String, payload: String, test: bool) -> RuleRun {
    let started = std::time::Instant::now();
    let time = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let vars = [
        ("rule", r.name.as_str()),
        ("trigger", trigger.as_str()),
        ("payload", payload.as_str()),
        ("time", time.as_str()),
    ];
    let mut error = None;
    for (i, a) in r.actions.iter().enumerate() {
        if let Err(e) = hub.run(fill(a, &vars)).await {
            warn!(rule = %r.name, "rule action failed: {e:#}");
            error = Some(format!("step {}: {e:#}", i + 1));
            break;
        }
    }
    let run = RuleRun {
        at: crate::unix_now(),
        rule: r.id.clone(),
        name: r.name.clone(),
        trigger,
        ok: error.is_none(),
        error,
        ms: started.elapsed().as_millis() as u64,
        test,
    };
    record(run.clone());
    run
}

/// The admin panel's Test button: runs the actions now (also logged).
pub async fn test(hub: Arc<Hub>, r: Rule) -> RuleRun {
    execute(hub, r, "Test".into(), "test".into(), true).await
}

/// How many enabled rules a happening would fire.
pub fn count_matching(hub: &Hub, h: &Happening) -> usize {
    hub.config
        .borrow()
        .rules
        .iter()
        .filter(|r| r.enabled && matches(&r.trigger, h))
        .count()
}

fn fire(hub: &Arc<Hub>, h: &Happening) {
    let rules: Vec<Rule> = hub.config.borrow().rules.clone();
    for r in rules
        .into_iter()
        .filter(|r| r.enabled && matches(&r.trigger, h))
    {
        info!(rule = %r.name, "rule triggered");
        tokio::spawn(execute(hub.clone(), r, h.describe(), h.payload(), false));
    }
}

pub fn spawn(hub: Arc<Hub>) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let _ = TX.set(tx);
    spawn_app_watch(hub.clone());
    tokio::spawn(async move {
        let mut events = hub.events.subscribe();
        let mut focus = hub.focus.clone();
        let mut last_app: Option<String> =
            focus.borrow_and_update().as_ref().map(|f| f.app.clone());
        let mut notes = hub.notify_tx.subscribe();
        let mut obs = hub.obs.state.subscribe();
        let (mut rec, mut live) = {
            let s = obs.borrow_and_update();
            (s.recording, s.streaming)
        };
        let mut last_minute = None;
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                Ok(e) = events.recv() => match e {
                    HubEvent::PhoneConnected(_) => fire(&hub, &Happening::PhoneConnected),
                    HubEvent::PhoneDisconnected(_) => fire(&hub, &Happening::PhoneDisconnected),
                    // Webhooks arrive through `happen` (with their secret).
                    HubEvent::Hook(_) => {}
                    HubEvent::Mqtt(t, p) => fire(&hub, &Happening::Mqtt(t, p)),
                    HubEvent::ShowPage(_) => {}
                },
                Some(h) = rx.recv() => fire(&hub, &h),
                Ok(()) = focus.changed() => {
                    let app = focus.borrow_and_update().as_ref().map(|f| f.app.clone());
                    if app != last_app {
                        if let Some(old) = last_app.take() {
                            fire(&hub, &Happening::Unfocused(old));
                        }
                        if let Some(new) = &app {
                            fire(&hub, &Happening::Focused(new.clone()));
                        }
                        last_app = app;
                    }
                }
                Ok(n) = notes.recv() => fire(&hub, &Happening::Notification(n)),
                Ok(()) = obs.changed() => {
                    let (r, s) = {
                        let s = obs.borrow_and_update();
                        (s.recording, s.streaming)
                    };
                    if r != rec { rec = r; fire(&hub, &Happening::Recording(r)); }
                    if s != live { live = s; fire(&hub, &Happening::Streaming(s)); }
                }
                _ = tick.tick() => {
                    let now = Local::now();
                    let key = (now.hour(), now.minute());
                    if last_minute != Some(key) {
                        let first = last_minute.is_none();
                        last_minute = Some(key);
                        if !first {
                            let weekday = now.weekday().number_from_monday() as u8;
                            fire(&hub, &Happening::Minute { hh: key.0, mm: key.1, weekday });
                        }
                    }
                }
            }
        }
    });
}

// ---- apps launched / closed -----------------------------------------------------------

fn wants_apps(hub: &Hub) -> bool {
    hub.config.borrow().rules.iter().any(|r| {
        r.enabled
            && matches!(
                r.trigger,
                Trigger::AppLaunched { .. } | Trigger::AppClosed { .. }
            )
    })
}

/// Running process names (lowercase) and how many of each.
#[derive(Default)]
struct Procs {
    /// pid → name, so `/proc/<pid>/comm` is read once per process.
    #[cfg(target_os = "linux")]
    names: std::collections::HashMap<u32, String>,
}

impl Procs {
    #[cfg(target_os = "linux")]
    fn scan(&mut self) -> std::collections::HashMap<String, usize> {
        let mut seen = std::collections::HashSet::new();
        if let Ok(rd) = std::fs::read_dir("/proc") {
            for e in rd.flatten() {
                let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
                    continue;
                };
                seen.insert(pid);
                if !self.names.contains_key(&pid)
                    && let Ok(c) = std::fs::read_to_string(format!("/proc/{pid}/comm"))
                {
                    self.names.insert(pid, c.trim().to_lowercase());
                }
            }
        }
        self.names.retain(|p, _| seen.contains(p));
        let mut counts = std::collections::HashMap::new();
        for n in self.names.values() {
            *counts.entry(n.clone()).or_insert(0) += 1;
        }
        counts
    }

    /// Windows: one process snapshot (names come with it). macOS: none yet.
    #[cfg(not(target_os = "linux"))]
    fn scan(&mut self) -> std::collections::HashMap<String, usize> {
        let mut counts = std::collections::HashMap::new();
        for n in mira_platform::focus::process_names() {
            *counts.entry(n).or_insert(0) += 1;
        }
        counts
    }
}

/// Apps that appeared / disappeared between two scans.
fn app_changes(
    before: &std::collections::HashMap<String, usize>,
    after: &std::collections::HashMap<String, usize>,
) -> (Vec<String>, Vec<String>) {
    let mut up: Vec<String> = after
        .keys()
        .filter(|k| !before.contains_key(*k))
        .cloned()
        .collect();
    let mut down: Vec<String> = before
        .keys()
        .filter(|k| !after.contains_key(*k))
        .cloned()
        .collect();
    up.sort();
    down.sort();
    (up, down)
}

/// Scans processes only while an enabled rule needs it.
fn spawn_app_watch(hub: Arc<Hub>) {
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        let mut procs = Procs::default();
        let mut last: Option<std::collections::HashMap<String, usize>> = None;
        loop {
            if !wants_apps(&hub) {
                procs = Procs::default();
                last = None;
                let _ = cfg_rx.changed().await;
                continue;
            }
            let (p, now) = tokio::task::spawn_blocking(move || {
                let n = procs.scan();
                (procs, n)
            })
            .await
            .unwrap_or_default();
            procs = p;
            if let Some(before) = &last {
                let (up, down) = app_changes(before, &now);
                for a in up {
                    happen(Happening::Launched(a));
                }
                for a in down {
                    happen(Happening::Closed(a));
                }
            }
            last = Some(now);
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                Ok(()) = cfg_rx.changed() => {}
            }
        }
    });
}

// ---- incoming webhooks --------------------------------------------------------------

/// What a `POST /hooks/<name>` on the device port is to rules: always
/// "from the LAN", even over loopback. A web page in this PC's browser can
/// POST here (this port has no Host check and takes any body type), so
/// only rules with a secret fire; local programs without one use the admin
/// port's /hooks/. The secret comes only from the `X-Mira-Secret` header:
/// URLs end up in logs and shell history.
fn device_port_hook(name: String, headers: &axum::http::HeaderMap, body: &[u8]) -> Happening {
    let secret = headers
        .get("x-mira-secret")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    Happening::Webhook {
        name,
        secret,
        lan: true,
        body: String::from_utf8_lossy(&body[..body.len().min(64 * 1024)]).to_string(),
    }
}

/// Wrong guesses one address may make per minute on the device port's
/// /hooks/ before it gets 429.
const HOOK_FAILS_PER_MINUTE: usize = 10;
/// Addresses whose wrong guesses are remembered (oldest dropped first).
const HOOK_FAIL_ADDRS: usize = 1024;

/// Recent wrong webhook guesses per address.
#[derive(Default)]
struct HookFails(std::collections::HashMap<std::net::IpAddr, Vec<std::time::Instant>>);

impl HookFails {
    /// Too many wrong guesses from `ip` in the last minute?
    fn blocked(&mut self, ip: std::net::IpAddr, now: std::time::Instant) -> bool {
        self.0.retain(|_, v| {
            v.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
            !v.is_empty()
        });
        self.0.get(&ip).is_some_and(|v| v.len() >= HOOK_FAILS_PER_MINUTE)
    }

    fn failed(&mut self, ip: std::net::IpAddr, now: std::time::Instant) {
        if self.0.len() >= HOOK_FAIL_ADDRS && !self.0.contains_key(&ip) {
            let oldest = self.0.iter().min_by_key(|(_, v)| v.last().copied()).map(|(k, _)| *k);
            if let Some(k) = oldest {
                self.0.remove(&k);
            }
        }
        self.0.entry(ip).or_default().push(now);
    }
}

static HOOK_FAILS: std::sync::LazyLock<Mutex<HookFails>> = std::sync::LazyLock::new(Default::default);

/// `POST /hooks/<name>` on the device port (LAN). Only fires rules whose
/// webhook trigger has a secret (16+ characters) that this request carries
/// in the `X-Mira-Secret` header; anything else is refused, and an address
/// that keeps guessing wrong gets 429 for a minute.
pub async fn lan_hook(
    axum::extract::State(st): axum::extract::State<Arc<crate::AppState>>,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    axum::extract::Path(name): axum::extract::Path<String>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let now = std::time::Instant::now();
    if HOOK_FAILS.lock().unwrap().blocked(remote.ip(), now) {
        return (
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "too many wrong webhook secrets; wait a minute\n",
        )
            .into_response();
    }
    let h = device_port_hook(name, &headers, &body);
    let n = count_matching(&st.hub, &h);
    if n == 0 {
        HOOK_FAILS.lock().unwrap().failed(remote.ip(), now);
        return (
            axum::http::StatusCode::FORBIDDEN,
            "no rule takes this webhook\n",
        )
            .into_response();
    }
    happen(h);
    axum::Json(serde_json::json!({ "ok": true, "rules": n })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_matching() {
        let t = Trigger::AppFocused { app: "OBS".into() };
        assert!(matches(
            &t,
            &Happening::Focused("com.obsproject.studio".into())
        ));
        assert!(!matches(&t, &Happening::Unfocused("obs".into())));
        let t = Trigger::Time {
            at: "09:30".into(),
            days: vec![1, 2, 3, 4, 5],
        };
        assert!(matches(
            &t,
            &Happening::Minute {
                hh: 9,
                mm: 30,
                weekday: 3
            }
        ));
        assert!(!matches(
            &t,
            &Happening::Minute {
                hh: 9,
                mm: 30,
                weekday: 6
            }
        ));
        let t = Trigger::Notification {
            app: Some("slack".into()),
            contains: Some("urgent".into()),
        };
        let n = |app: &str, body: &str| {
            Happening::Notification(PcNotification {
                app: app.into(),
                title: "x".into(),
                body: body.into(),
                time: 0,
            })
        };
        assert!(matches(&t, &n("Slack", "URGENT: prod down")));
        assert!(!matches(&t, &n("Slack", "lunch?")));
        assert!(matches(
            &Trigger::ObsRecording { on: true },
            &Happening::Recording(true)
        ));
    }

    #[test]
    fn device_port_hooks_need_a_secret_even_from_loopback() {
        let open = Trigger::Webhook { name: "deploy".into(), secret: None };
        let locked = Trigger::Webhook { name: "deploy".into(), secret: Some("s3cret-value-long-enough".into()) };
        let h = device_port_hook("deploy".into(), &axum::http::HeaderMap::new(), b"x");
        assert!(!matches(&open, &h), "a browser page can POST to 127.0.0.1:7701");
        assert!(!matches(&locked, &h));
        let mut hdr = axum::http::HeaderMap::new();
        hdr.insert("x-mira-secret", "s3cret-value-long-enough".parse().unwrap());
        assert!(matches(&locked, &device_port_hook("deploy".into(), &hdr, b"")));
    }

    #[test]
    fn short_secrets_are_this_pc_only() {
        let hook = |lan: bool| Happening::Webhook {
            name: "deploy".into(),
            secret: Some("short-secret".into()),
            lan,
            body: String::new(),
        };
        let short = Trigger::Webhook { name: "deploy".into(), secret: Some("short-secret".into()) };
        assert!(matches(&short, &hook(false)));
        assert!(!matches(&short, &hook(true)), "under 16 characters: not from the LAN");
    }

    #[test]
    fn wrong_hook_guesses_are_rate_limited() {
        let mut f = HookFails::default();
        let (a, b): (std::net::IpAddr, std::net::IpAddr) = ("192.168.1.9".parse().unwrap(), "192.168.1.10".parse().unwrap());
        let t0 = std::time::Instant::now();
        for _ in 0..HOOK_FAILS_PER_MINUTE {
            assert!(!f.blocked(a, t0));
            f.failed(a, t0);
        }
        assert!(f.blocked(a, t0));
        assert!(!f.blocked(b, t0), "per address");
        assert!(!f.blocked(a, t0 + Duration::from_secs(61)), "a minute later");
    }

    #[test]
    fn webhook_secrets() {
        let hook = |secret: Option<&str>, lan: bool| Happening::Webhook {
            name: "deploy".into(),
            secret: secret.map(String::from),
            lan,
            body: String::new(),
        };
        let open = Trigger::Webhook {
            name: "deploy".into(),
            secret: None,
        };
        assert!(matches(&open, &hook(None, false)));
        assert!(!matches(&open, &hook(None, true)), "no secret: LAN refused");
        let locked = Trigger::Webhook {
            name: "deploy".into(),
            secret: Some("s3cret-value-long-enough".into()),
        };
        assert!(matches(&locked, &hook(Some("s3cret-value-long-enough"), true)));
        assert!(!matches(&locked, &hook(Some("wrong-value-long-enough!"), true)));
        assert!(
            !matches(&locked, &hook(None, false)),
            "a secret is needed locally too"
        );
        assert!(!matches(
            &Trigger::Webhook {
                name: "other".into(),
                secret: None
            },
            &hook(None, false)
        ));
        // Old configs (no secret field) still load.
        let t: Trigger = serde_json::from_str(r#"{"type":"webhook","name":"x"}"#).unwrap();
        assert_eq!(
            t,
            Trigger::Webhook {
                name: "x".into(),
                secret: None
            }
        );
    }

    #[test]
    fn phone_battery_triggers() {
        let b = |prev: Option<i32>, level, charging| Happening::PhoneBattery { prev, level, charging };
        let low = Trigger::PhoneBattery { below: Some(20), above: None };
        assert!(matches(&low, &b(Some(21), 20, false)));
        assert!(matches(&low, &b(None, 15, false)), "first report already low");
        assert!(!matches(&low, &b(Some(20), 19, false)), "only on the crossing");
        assert!(!matches(&low, &b(Some(21), 20, true)), "not while charging");
        let full = Trigger::PhoneBattery { below: None, above: Some(80) };
        assert!(matches(&full, &b(Some(79), 80, true)));
        assert!(!matches(&full, &b(Some(80), 81, true)));
        assert!(!matches(&Trigger::PhoneBattery { below: None, above: None }, &b(Some(50), 40, false)));
        assert!(matches(&Trigger::PhoneCharging { on: true }, &Happening::Signal("phone:charging".into())));
        assert!(!matches(&Trigger::PhoneCharging { on: true }, &Happening::Signal("phone:unplugged".into())));
        assert!(matches(&Trigger::PhoneCharging { on: false }, &Happening::Signal("phone:unplugged".into())));
    }

    #[test]
    fn new_triggers() {
        let sig = |s: &str| Happening::Signal(s.into());
        assert!(matches(&Trigger::MeetingStarted, &sig("meeting:started")));
        assert!(!matches(&Trigger::MeetingStarted, &sig("meeting:ended")));
        assert!(matches(
            &Trigger::DiscordVoice { joined: false },
            &sig("discord:voice_left")
        ));
        assert!(matches(
            &Trigger::Signal { name: "x:y".into() },
            &sig("x:y")
        ));
        let task = Happening::Task {
            id: "mira/pnpm:dev".into(),
            label: "admin: dev".into(),
            state: "failed".into(),
        };
        assert!(matches(
            &Trigger::Task {
                task: "mira/pnpm:dev".into(),
                state: "failed".into()
            },
            &task
        ));
        assert!(matches(
            &Trigger::Task {
                task: "admin".into(),
                state: String::new()
            },
            &task
        ));
        assert!(!matches(
            &Trigger::Task {
                task: "admin".into(),
                state: "done".into()
            },
            &task
        ));
        assert!(!matches(
            &Trigger::Task {
                task: String::new(),
                state: String::new()
            },
            &task
        ));
        let c = Happening::Container {
            name: "postgres".into(),
            state: "exited".into(),
        };
        assert!(matches(
            &Trigger::Container {
                container: "postgres".into(),
                state: "exited".into()
            },
            &c
        ));
        assert!(matches(
            &Trigger::Container {
                container: String::new(),
                state: String::new()
            },
            &c
        ));
        assert!(!matches(
            &Trigger::Container {
                container: "redis".into(),
                state: String::new()
            },
            &c
        ));
        let ci = Happening::Ci {
            repo: "me/app".into(),
            state: "failure".into(),
        };
        assert!(matches(
            &Trigger::Ci {
                repo: "Me/App".into(),
                state: "failure".into()
            },
            &ci
        ));
        assert!(!matches(
            &Trigger::Ci {
                repo: String::new(),
                state: "success".into()
            },
            &ci
        ));
        assert!(matches(
            &Trigger::AppLaunched {
                app: "firefox".into()
            },
            &Happening::Launched("firefox".into())
        ));
        assert!(!matches(
            &Trigger::AppLaunched { app: "".into() },
            &Happening::Launched("firefox".into())
        ));
        assert!(matches(
            &Trigger::AppClosed {
                app: "steam".into()
            },
            &Happening::Closed("steam".into())
        ));
    }

    #[test]
    fn app_diff_and_templates() {
        let m = |v: &[&str]| {
            v.iter()
                .map(|s| (s.to_string(), 1))
                .collect::<std::collections::HashMap<_, _>>()
        };
        let (up, down) = app_changes(&m(&["bash", "steam"]), &m(&["bash", "firefox"]));
        assert_eq!(up, ["firefox"]);
        assert_eq!(down, ["steam"]);
        let a = Action::Http {
            method: "POST".into(),
            url: "https://x/{{payload}}".into(),
            headers: Default::default(),
            body: Some(r#"{"rule":"{{rule}}","got":"{{payload}}"}"#.into()),
        };
        let Action::Http { url, body, .. } = fill(&a, &[("rule", "R"), ("payload", "P")]) else {
            unreachable!()
        };
        assert_eq!(url, "https://x/{{payload}}", "URLs are never filled in");
        assert_eq!(body.unwrap(), r#"{"rule":"R","got":"P"}"#);
        assert!(ct_eq("abc", "abc") && !ct_eq("abc", "abd") && !ct_eq("abc", "ab"));
    }

    #[test]
    fn run_log_keeps_the_newest() {
        for i in 0..105 {
            record(RuleRun {
                at: i,
                rule: format!("r{i}"),
                name: String::new(),
                trigger: String::new(),
                ok: true,
                error: None,
                ms: 0,
                test: false,
            });
        }
        let l = log();
        assert_eq!(l.len(), 100);
        assert_eq!(l[0].rule, "r104");
    }
}
