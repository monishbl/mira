//! `mirad statusline`: Claude Code's status line, showing what this
//! session waits for on the phone.
//!
//! Claude Code runs it about every second (`refreshInterval: 1`) and on its
//! own events, so like `mirad hook` it runs before tokio, clap and logging
//! and asks the daemon over plain loopback HTTP: one GET of
//! `/api/claude-status`, which answers with the finished line. With the
//! daemon down or slow it prints a quiet marker instead; it always exits 0
//! (a failing status line would only show an error there).
//!
//! The line itself is made by [`text`] in the daemon, which knows the ask.

use crate::asks::Live;
use std::io::Write;
use std::net::SocketAddr;
use std::time::Duration;

/// The whole exchange with the daemon: it answers from memory in well
/// under a millisecond; anything slower means it's busy or hung, and the
/// status line must not hold up the terminal.
const WAIT: Duration = Duration::from_millis(50);

const AMBER: &str = "\x1b[33m";
const GREEN: &str = "\x1b[32m";
const DIM: &str = "\x1b[2m";
const RESET: &str = "\x1b[0m";

/// `input`: the JSON Claude Code wrote on stdin (session_id, cwd, …).
pub fn run(admin: SocketAddr, input: &[u8]) {
    let v: serde_json::Value = serde_json::from_slice(input).unwrap_or_default();
    let s = |k: &str| v[k].as_str().unwrap_or_default();
    let cwd = match s("cwd") {
        "" => v["workspace"]["current_dir"].as_str().unwrap_or_default(),
        c => c,
    };
    // The profile picks the route ("terminal mode"), as for the hook.
    let profile = crate::asks::profile_of(s("transcript_path"));
    let mut path = format!("/api/claude-status?session={}&cwd={}&profile={}", enc(s("session_id")), enc(cwd), enc(&profile));
    // The terminal this session runs in (we inherit Claude Code's
    // environment): the line says whether "both" can type into it. Sent
    // even when empty: "none of them" is an answer too.
    path.push_str(&format!("&term={}", enc(&crate::termdrive::env_json().to_string())));
    let line = crate::hook::request(admin, "GET", &path, b"", WAIT)
        .and_then(|b| String::from_utf8(b).ok())
        .filter(|l| is_line(l))
        .unwrap_or_else(|| format!("{DIM}📱 Mira · off{RESET}"));
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", line.trim_end());
    let _ = out.flush();
}

/// Our line, not something else answering 200: a daemon from before
/// `/api/claude-status` serves the admin panel's HTML for unknown paths.
fn is_line(l: &str) -> bool {
    let l = l.trim_end();
    l.len() < 1024 && !l.contains('\n') && l.contains("📱 Mira")
}

/// Percent-encodes a query value (only unreserved characters stay).
fn enc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// How the phone is linked, for the idle marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    None,
    Usb,
    WiFi,
    Remote,
    /// Connected, path not known.
    Phone,
}

fn mmss(s: u64) -> String {
    format!("{}:{:02}", s / 60, s % 60)
}

fn short(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= n {
        return s;
    }
    let mut t: String = s.chars().take(n.saturating_sub(1)).collect();
    t.push('…');
    t
}

/// How "both" works in a session's terminal, for the idle line (see
/// [`text`]): "both (kitty)" where Mira types the phone's answers into
/// Claude Code's own box (questions show in both places at once), else
/// "phone 10 s → terminal" (the phone's glance first, then Claude Code's
/// box). `found`: the terminal, if the status line or a hook told.
pub fn both_label(found: Option<&crate::termdrive::Found>) -> String {
    match found.and_then(|f| f.target.as_ref()) {
        Some(t) => format!("both ({})", t.kind()),
        None => format!("phone {} s → terminal", crate::asks::GLANCE.as_secs()),
    }
}

/// The status line for this session: amber while the phone has the
/// question, green for a moment after it answered, else a dim marker
/// (`terminal`: this profile's questions stay in the terminal; `both`:
/// the route is "both", and how, from [`both_label`]; empty otherwise).
pub fn text(live: Option<&Live>, link: Link, terminal: bool, both: &str) -> String {
    match live {
        // The terminal shows the same question, so there's no clock to
        // tell: say that either place answers it.
        Some(Live::Waiting { both: true, drive, .. }) if !drive.is_empty() => {
            format!("{AMBER}📱 Mira · in the terminal and on your phone ({drive}){RESET}")
        }
        Some(Live::Waiting { both: true, .. }) => format!("{AMBER}📱 Mira · in the terminal and on your phone{RESET}"),
        Some(Live::Waiting { ask, step, left, armed, .. }) => {
            let a = &ask.ask;
            // Untouched, the card only has its glance: say what follows.
            let left = if *armed { format!("{} left", mmss(*left)) } else { format!("{} left, then the terminal", mmss(*left)) };
            let parts: Vec<String> = match a.kind.as_str() {
                "plan" => vec!["plan approval".into(), left],
                "question" => {
                    let n = a.questions.len();
                    let (at, answers) = step.as_ref().map_or((0, &[][..]), |s| (s.step as usize, &s.answers[..]));
                    let mut p = vec!["on your phone".to_string()];
                    p.push(if at >= n { "review".into() } else { format!("Q{}/{n}", at + 1) });
                    p.push(left);
                    for (q, ans) in answers {
                        let h = a.questions.iter().find(|x| x.question == *q).map(|x| x.header.as_str()).unwrap_or("");
                        let h = if h.is_empty() { short(q, 20) } else { short(h, 20) };
                        p.push(format!("{h}: {} ✓", short(ans, 24)));
                    }
                    p
                }
                _ => {
                    let what = match a.tool.as_str() {
                        "Bash" | "PowerShell" => short(&a.preview, 40),
                        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => {
                            short(ask.file.rsplit(['/', '\\']).next().unwrap_or_default(), 40)
                        }
                        _ => short(&a.title, 40),
                    };
                    let what = if what.is_empty() { short(&a.title, 40) } else { what };
                    vec![format!("Allow {}: {what}?", a.tool), left]
                }
            };
            format!("{AMBER}📱 Mira · {}{RESET}", parts.join(" · "))
        }
        Some(Live::Answered(how)) => format!("{GREEN}📱 Mira · answered on phone: {}{RESET}", short(how, 60)),
        None if terminal => format!("{DIM}📱 Mira · terminal mode{RESET}"),
        None => {
            let tail = match link {
                Link::None => " · no phone",
                Link::Usb => " · USB",
                Link::WiFi => " · Wi-Fi",
                Link::Remote => " · remote",
                Link::Phone => "",
            };
            let both = if both.is_empty() { String::new() } else { format!(" · {both}") };
            format!("{DIM}📱 Mira{tail}{both}{RESET}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mira_proto::{AgentAsk, AgentAskMore, AgentQuestion, AgentStep};

    fn plain(s: String) -> String {
        s.replace(AMBER, "").replace(GREEN, "").replace(DIM, "").replace(RESET, "")
    }

    fn waiting(kind: &str, tool: &str, step: Option<AgentStep>, left: u64) -> Live {
        waiting_as(kind, tool, step, left, true)
    }

    fn waiting_as(kind: &str, tool: &str, step: Option<AgentStep>, left: u64, armed: bool) -> Live {
        let q = |t: &str, h: &str| AgentQuestion { question: t.into(), header: h.into(), ..Default::default() };
        Live::Waiting {
            ask: Box::new(AgentAskMore {
                ask: AgentAsk {
                    kind: kind.into(),
                    tool: tool.into(),
                    title: "Run the tests".into(),
                    preview: "cargo test".into(),
                    questions: vec![q("Which music?", "Music"), q("Which lights?", "Lights"), q("Which scene?", "")],
                    ..Default::default()
                },
                file: "~/p/src/main.rs".into(),
                ..Default::default()
            }),
            step,
            left,
            armed,
            both: false,
            drive: String::new(),
        }
    }

    #[test]
    fn one_line_per_state() {
        let t = |l: Option<&Live>, k| plain(text(l, k, false, ""));
        let step = |at, answers: &[(&str, &str)]| {
            Some(AgentStep {
                step: at,
                answers: answers.iter().map(|(q, a)| (q.to_string(), a.to_string())).collect(),
                ..Default::default()
            })
        };
        let q = waiting("question", "AskUserQuestion", step(1, &[("Which music?", "Spotify")]), 102);
        assert_eq!(t(Some(&q), Link::Usb), "📱 Mira · on your phone · Q2/3 · 1:42 left · Music: Spotify ✓");
        let q = waiting("question", "AskUserQuestion", step(3, &[("Which music?", "A"), ("Which scene?", "Dusk")]), 40);
        assert_eq!(t(Some(&q), Link::Usb), "📱 Mira · on your phone · review · 0:40 left · Music: A ✓ · Which scene?: Dusk ✓");
        let p = waiting("permission", "Bash", None, 91);
        assert_eq!(t(Some(&p), Link::Usb), "📱 Mira · Allow Bash: cargo test? · 1:31 left");
        let e = waiting("permission", "Edit", None, 5);
        assert_eq!(t(Some(&e), Link::Usb), "📱 Mira · Allow Edit: main.rs? · 0:05 left");
        let w = waiting("permission", "WebFetch", None, 5);
        assert_eq!(t(Some(&w), Link::Usb), "📱 Mira · Allow WebFetch: Run the tests? · 0:05 left");
        let plan = waiting("plan", "ExitPlanMode", None, 58);
        assert_eq!(t(Some(&plan), Link::Usb), "📱 Mira · plan approval · 0:58 left");
        assert_eq!(t(Some(&Live::Answered("Allowed".into())), Link::Usb), "📱 Mira · answered on phone: Allowed");
        assert_eq!(t(None, Link::Usb), "📱 Mira · USB");
        assert_eq!(t(None, Link::WiFi), "📱 Mira · Wi-Fi");
        assert_eq!(t(None, Link::None), "📱 Mira · no phone");
        assert_eq!(t(None, Link::Phone), "📱 Mira");
        // Colour: amber while waiting, green once answered, dim otherwise.
        assert!(text(Some(&plan), Link::Usb, false, "").starts_with(AMBER));
        assert!(text(Some(&Live::Answered("x".into())), Link::Usb, false, "").starts_with(GREEN));
        assert!(text(None, Link::Usb, false, "").starts_with(DIM) && text(None, Link::Usb, false, "").ends_with(RESET));
    }

    /// The glance counts down to the terminal; "terminal" mode says so
    /// while nothing waits.
    #[test]
    fn glance_and_terminal_mode() {
        let g = waiting_as("question", "AskUserQuestion", Some(AgentStep::default()), 8, false);
        assert_eq!(plain(text(Some(&g), Link::Usb, false, "")), "📱 Mira · on your phone · Q1/3 · 0:08 left, then the terminal");
        let p = waiting_as("permission", "Bash", None, 9, false);
        assert_eq!(plain(text(Some(&p), Link::Usb, false, "")), "📱 Mira · Allow Bash: cargo test? · 0:09 left, then the terminal");
        assert_eq!(plain(text(None, Link::Usb, true, "")), "📱 Mira · terminal mode");
        assert!(text(None, Link::None, true, "").starts_with(DIM));
        // An ask still on the phone (a route changed meanwhile) shows as such.
        assert!(plain(text(Some(&p), Link::Usb, true, "")).starts_with("📱 Mira · Allow Bash"));
        assert!(is_line(&text(None, Link::Usb, true, "")));
    }

    /// A "both" ask (the MCP tool): the terminal shows the form too.
    #[test]
    fn both_says_either_place() {
        let mut q = waiting("question", "AskUserQuestion", Some(AgentStep::default()), 1700);
        if let Live::Waiting { both, .. } = &mut q {
            *both = true;
        }
        assert_eq!(plain(text(Some(&q), Link::Usb, false, "")), "📱 Mira · in the terminal and on your phone");
        // A mirror card names the terminal its answer is typed into.
        if let Live::Waiting { drive, .. } = &mut q {
            *drive = "kitty".into();
        }
        assert_eq!(plain(text(Some(&q), Link::Usb, false, "")), "📱 Mira · in the terminal and on your phone (kitty)");
        // Idle, "both" says how it asks in this session.
        assert_eq!(plain(text(None, Link::Phone, false, "both (kitty)")), "📱 Mira · both (kitty)");
        assert_eq!(plain(text(None, Link::Usb, false, "phone 10 s → terminal")), "📱 Mira · USB · phone 10 s → terminal");
        let kitty = crate::termdrive::detect(&serde_json::json!({ "KITTY_WINDOW_ID": "3", "KITTY_LISTEN_ON": "unix:@k" }), |_| Some("/usr/bin/kitten".into()));
        assert_eq!(both_label(Some(&kitty)), "both (kitty)");
        let off = crate::termdrive::detect(&serde_json::json!({ "KITTY_WINDOW_ID": "3" }), |_| Some("/usr/bin/kitten".into()));
        assert_eq!(both_label(Some(&off)), "phone 10 s → terminal");
        assert_eq!(both_label(None), "phone 10 s → terminal");
        assert!(text(Some(&q), Link::Usb, false, "").starts_with(AMBER));
        assert!(is_line(&text(Some(&q), Link::Usb, false, "")));
    }

    #[test]
    fn long_commands_are_cut() {
        let mut p = waiting("permission", "Bash", None, 1);
        if let Live::Waiting { ask, .. } = &mut p {
            ask.ask.preview = "cargo test --workspace\n  && cargo clippy --all-targets -- -D warnings".into();
        }
        let l = plain(text(Some(&p), Link::Usb, false, ""));
        assert_eq!(l, "📱 Mira · Allow Bash: cargo test --workspace && cargo clippy …? · 0:01 left");
    }

    #[test]
    fn only_our_line_is_printed() {
        assert!(is_line(&text(None, Link::Usb, false, "")));
        assert!(is_line("\x1b[33m📱 Mira · plan approval · 0:58 left\x1b[0m\n"));
        assert!(!is_line("<!doctype html>\n<html lang=\"en\">…📱 Mira"));
        assert!(!is_line(""));
    }

    #[test]
    fn query_values_are_encoded() {
        assert_eq!(enc("ab-12_3.~"), "ab-12_3.~");
        assert_eq!(enc("/home/u/my proj&x"), "%2Fhome%2Fu%2Fmy%20proj%26x");
    }

    /// The daemon down: a quiet marker, at once.
    #[test]
    fn daemon_down_is_quiet_and_quick() {
        // A port nobody listens on.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        drop(l);
        let t0 = std::time::Instant::now();
        assert_eq!(crate::hook::request(addr, "GET", "/api/claude-status", b"", WAIT), None);
        assert!(t0.elapsed() < Duration::from_millis(60));
    }
}
