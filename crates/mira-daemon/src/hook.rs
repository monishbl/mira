//! `mirad hook`: the Claude Code hook client.
//!
//! Claude Code runs it for every tool call, so it has to start and finish
//! fast. It runs before the tokio runtime, clap and logging are set up, and
//! talks plain HTTP/1.1 over a std `TcpStream` to the admin port on
//! loopback: building a reqwest client alone (OpenSSL, CA store) cost ~8 ms
//! of the old ~12 ms per call, for a request that never uses TLS.
//!
//! Semantics are unchanged: any problem (daemon not running, bad input,
//! timeout, non-2xx answer) prints nothing, which leaves the decision to the
//! terminal. It never answers "allow" on its own.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

/// What to do with the hook event on stdin.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Decision hook: wait for the phone's answer and print it.
    Ask,
    /// Observer hook (session status for the AI widget): fire and forget,
    /// print nothing. Replaces the `curl … /api/claude-hook` command.
    Observe,
    /// `mirad statusline`: Claude Code's status line (see [`crate::statusline`]).
    StatusLine,
    /// `mirad mcp`: the MCP server (see [`crate::mcp`]). Long-running, but
    /// one per Claude Code session, so it skips tokio and clap the same way.
    Mcp,
    /// `mirad agent <name>`: another coding agent's hook (see
    /// [`crate::agents`]). Prints only an answer the user gave.
    Agent(&'static str),
    /// `mirad agent opencode --listen <folder>` (see [`crate::steer`]).
    Listen(&'static str),
}

/// The `hook`, `statusline` and `mcp` subcommands, found without clap:
/// `mirad [--admin ADDR] hook [--observe]`, `mirad [--admin ADDR]
/// statusline` or `mirad [--admin ADDR] mcp`. `None` when this isn't one
/// (or has something we don't parse here), so the normal startup and clap
/// handle it.
pub fn fast_args(args: &[String]) -> Option<(SocketAddr, Mode)> {
    let mut admin: SocketAddr = ([127, 0, 0, 1], 7700).into();
    let mut it = args.iter().skip(1);
    let mut hook = false;
    let mut mode = Mode::Ask;
    while let Some(a) = it.next() {
        match a.as_str() {
            "--admin" => admin = it.next()?.parse().ok()?,
            s if s.starts_with("--admin=") => admin = s["--admin=".len()..].parse().ok()?,
            "hook" if !hook => hook = true,
            "--observe" if hook && mode == Mode::Ask => mode = Mode::Observe,
            "statusline" if !hook => (hook, mode) = (true, Mode::StatusLine),
            // Unknown names go through clap, which explains itself.
            "agent" if !hook => {
                let name = crate::agents::NAMES.iter().find(|n| Some(**n) == it.clone().next().map(String::as_str))?;
                it.next();
                (hook, mode) = (true, Mode::Agent(name));
            }
            // The folder is the last argument; kept for the life of the process.
            "--listen" if matches!(mode, Mode::Agent("opencode")) => mode = Mode::Listen(it.next()?.clone().leak()),
            "mcp" if !hook => (hook, mode) = (true, Mode::Mcp),
            _ => return None,
        }
    }
    hook.then_some((admin, mode))
}

pub fn run(admin: SocketAddr, mode: Mode) {
    if mode == Mode::Mcp {
        return crate::mcp::run(admin);
    }
    if let Mode::Listen(dir) = mode {
        return crate::steer::listen_cli(admin, dir);
    }
    let mut input = Vec::new();
    if std::io::stdin().read_to_end(&mut input).is_err() {
        return;
    }
    let (path, body, wait) = match mode {
        // Sent as is, like curl did: the daemon parses it.
        Mode::Observe => ("/api/claude-hook", input, OBSERVE_WAIT),
        Mode::StatusLine => return crate::statusline::run(admin, &input),
        Mode::Mcp | Mode::Listen(_) => return,
        Mode::Agent(name) => {
            let Ok(event) = serde_json::from_slice::<serde_json::Value>(&input) else { return };
            let body = serde_json::json!({ "event": event, "pid": mira_platform::focus::parent_pid() });
            // OpenCode's own box is open meanwhile, so nothing is held up.
            let wait = if name == "opencode" { crate::asks::BOTH_CAP + Duration::from_secs(5) } else { ask_wait() };
            let answer = request(admin, "POST", &format!("/api/agent-event/{name}"), &serde_json::to_vec(&body).unwrap_or_default(), wait);
            // Anything that isn't a decision ("{}", an error, an older
            // mirad's "ok") prints nothing: every agent takes that as "ask
            // yourself".
            if let Some(a) = answer.filter(|a| is_decision(a)) {
                let mut out = std::io::stdout().lock();
                let _ = out.write_all(&a);
                let _ = out.flush();
            }
            return;
        }
        Mode::Ask => {
            let Ok(mut v) = serde_json::from_slice::<serde_json::Value>(&input) else {
                return;
            };
            // Our parent is Claude Code (or a shell it started): its terminal
            // is what "Open on PC" brings forward.
            if let Some(p) = mira_platform::focus::parent_pid() {
                v["mira_pid"] = p.into();
            }
            // And the terminal it runs in (Claude Code's environment, which
            // we inherit, though without its tty): in "both" mode the
            // phone's answer can be typed into Claude Code's own box there.
            v["mira_term"] = crate::termdrive::env_json();
            let Ok(body) = serde_json::to_vec(&v) else { return };
            ("/api/claude-ask", body, ask_wait())
        }
    };
    if let Some(answer) = request(admin, "POST", path, &body, wait)
        && mode == Mode::Ask
    {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(&answer);
        let _ = out.flush();
    }
}

/// How long the observer may take (curl had `-m 2`).
const OBSERVE_WAIT: Duration = Duration::from_secs(2);

/// A little longer than the daemon waits, and shorter than Claude Code's
/// timeout for the hook.
pub fn ask_wait() -> Duration {
    crate::asks::WAIT + Duration::from_secs(5)
}

/// Sends a request (a JSON body for POST) and returns the body of a 2xx
/// answer. `None` on any failure or when the whole exchange takes longer
/// than `wait`.
pub fn request(addr: SocketAddr, method: &str, path: &str, body: &[u8], wait: Duration) -> Option<Vec<u8>> {
    let deadline = Instant::now() + wait;
    let left = || deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero());
    if nobody_listens(addr) {
        return None;
    }
    // No token: mirad isn't set up for this user; Claude Code asks itself.
    let token = crate::auth::read()?;
    let nonce = crate::auth::nonce();
    let mut s = TcpStream::connect_timeout(&addr, left()?).ok()?;
    let _ = s.set_nodelay(true);
    s.set_write_timeout(left()).ok()?;
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\n{}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        crate::auth::headers(&token, &nonce),
        body.len()
    );
    // One write: header and body in the same segment.
    let mut req = head.into_bytes();
    req.extend_from_slice(body);
    s.write_all(&req).ok()?;
    let mut resp = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        s.set_read_timeout(left()).ok()?;
        match s.read(&mut buf) {
            Ok(0) => return parse_response(&resp, true).flatten().filter(|_| from_mirad(&resp, &token, &nonce)),
            Ok(n) => resp.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None, // timed out or reset: no answer
        }
        // Done as soon as the whole answer is in (no wait for the close).
        if let Some(r) = parse_response(&resp, false) {
            // Only the real mirad's answer counts (not a program squatting
            // the port while it's down).
            return r.filter(|_| from_mirad(&resp, &token, &nonce));
        }
        if resp.len() > 16 << 20 {
            return None;
        }
    }
}

/// Is this one of the replies [`crate::agents::reply`] makes?
fn is_decision(body: &[u8]) -> bool {
    const KEYS: [&str; 6] = ["hookSpecificOutput", "decision", "permissionDecision", "answers", "reply", "reject"];
    serde_json::from_slice::<serde_json::Value>(body).is_ok_and(|v| KEYS.iter().any(|k| v.get(k).is_some()))
}

/// Does this response carry the running mirad's proof for `nonce`?
fn from_mirad(resp: &[u8], token: &str, nonce: &str) -> bool {
    let end = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(resp.len());
    std::str::from_utf8(&resp[..end]).is_ok_and(|h| crate::auth::proven(h, token, nonce))
}

/// Whether nothing on this PC listens on `addr`'s port. Windows answers a
/// connect to a closed loopback port only after retrying for ~2 s (2.0–2.5 s
/// measured on Windows 11), which would hold up every Claude Code tool call
/// while Mira isn't running; its listener table tells at once. Elsewhere
/// the refusal is immediate, so this is always false.
#[cfg(windows)]
fn nobody_listens(addr: SocketAddr) -> bool {
    use windows::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
    };
    /// The local ports (network byte order in the low 16 bits) of the
    /// listening sockets of one address family; `None` if it can't be read.
    fn ports<R: Copy>(af: u32, port: fn(&R) -> u32) -> Option<Vec<u16>> {
        let mut size = 0u32;
        let mut buf: Vec<u32> = Vec::new();
        for _ in 0..4 {
            let p = (!buf.is_empty()).then(|| buf.as_mut_ptr().cast());
            // SAFETY: `size` bytes of `buf` (or none) are writable.
            match unsafe { GetExtendedTcpTable(p, &mut size, false, af, TCP_TABLE_OWNER_PID_LISTENER, 0) } {
                0 if !buf.is_empty() => {
                    let n = buf[0] as usize;
                    // dwNumEntries, then the rows (4-byte aligned).
                    if 4 + n * size_of::<R>() > buf.len() * 4 {
                        return None;
                    }
                    // SAFETY: the table the call filled in, bounds checked above.
                    let rows = unsafe { std::slice::from_raw_parts(buf.as_ptr().add(1).cast::<R>(), n) };
                    return Some(rows.iter().map(|r| u16::from_be(port(r) as u16)).collect());
                }
                122 => buf = vec![0; (size as usize).div_ceil(4) + 16], // ERROR_INSUFFICIENT_BUFFER
                _ => return None,
            }
        }
        None
    }
    if !addr.ip().is_loopback() {
        return false;
    }
    // A dual-stack listener shows up only in the IPv6 table: ask both.
    let v4 = ports::<MIB_TCPROW_OWNER_PID>(2, |r| r.dwLocalPort);
    let v6 = ports::<MIB_TCP6ROW_OWNER_PID>(23, |r| r.dwLocalPort);
    match (v4, v6) {
        (Some(a), Some(b)) => !a.iter().chain(&b).any(|&p| p == addr.port()),
        _ => false, // unknown: just try
    }
}
#[cfg(not(windows))]
fn nobody_listens(_: SocketAddr) -> bool {
    false
}

/// `None`: not complete yet. `Some(None)`: complete, but no answer (not a
/// 2xx, malformed). `Some(Some(body))`: the answer. `eof`: the server
/// closed, so a body without a length ends here (and a short one is cut off).
fn parse_response(resp: &[u8], eof: bool) -> Option<Option<Vec<u8>>> {
    let Some(end) = resp.windows(4).position(|w| w == b"\r\n\r\n") else {
        return eof.then_some(None);
    };
    let Ok(head) = std::str::from_utf8(&resp[..end]) else { return Some(None) };
    let rest = &resp[end + 4..];
    let mut lines = head.split("\r\n");
    let status = lines.next().and_then(|l| l.split(' ').nth(1)).and_then(|c| c.parse::<u16>().ok());
    if !status.is_some_and(|c| (200..300).contains(&c)) {
        return Some(None);
    }
    let mut len = None;
    let mut chunked = false;
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { return Some(None) };
        let v = v.trim();
        if k.eq_ignore_ascii_case("content-length") {
            let Ok(n) = v.parse::<usize>() else { return Some(None) };
            len = Some(n);
        } else if k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked") {
            chunked = true;
        }
    }
    let done = if chunked {
        dechunk(rest)
    } else if let Some(n) = len {
        (rest.len() >= n).then(|| rest[..n].to_vec())
    } else if eof {
        Some(rest.to_vec())
    } else {
        None
    };
    match done {
        Some(b) => Some(Some(b)),
        None => eof.then_some(None),
    }
}

fn dechunk(mut b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let eol = b.windows(2).position(|w| w == b"\r\n")?;
        let size = std::str::from_utf8(&b[..eol]).ok()?;
        let size = usize::from_str_radix(size.split(';').next()?.trim(), 16).ok()?;
        b = &b[eol + 2..];
        if size == 0 {
            return Some(out);
        }
        if b.len() < size + 2 {
            return None;
        }
        out.extend_from_slice(&b[..size]);
        b = &b[size + 2..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn finds_hook_calls_only() {
        let def: SocketAddr = "127.0.0.1:7700".parse().unwrap();
        assert_eq!(fast_args(&args(&["mirad", "hook"])), Some((def, Mode::Ask)));
        assert_eq!(fast_args(&args(&["mirad", "hook", "--observe"])), Some((def, Mode::Observe)));
        let a: SocketAddr = "127.0.0.1:17700".parse().unwrap();
        assert_eq!(fast_args(&args(&["mirad", "--admin", "127.0.0.1:17700", "hook"])), Some((a, Mode::Ask)));
        assert_eq!(fast_args(&args(&["mirad", "--admin=127.0.0.1:17700", "hook", "--observe"])), Some((a, Mode::Observe)));
        assert_eq!(fast_args(&args(&["mirad"])), None);
        assert_eq!(fast_args(&args(&["mirad", "--no-tray"])), None);
        assert_eq!(fast_args(&args(&["mirad", "autostart", "on"])), None);
        assert_eq!(fast_args(&args(&["mirad", "hook", "--help"])), None);
        assert_eq!(fast_args(&args(&["mirad", "--observe", "hook"])), None);
        assert_eq!(fast_args(&args(&["mirad", "statusline"])), Some((def, Mode::StatusLine)));
        assert_eq!(fast_args(&args(&["mirad", "--admin=127.0.0.1:17700", "statusline"])), Some((a, Mode::StatusLine)));
        assert_eq!(fast_args(&args(&["mirad", "statusline", "--observe"])), None);
        assert_eq!(fast_args(&args(&["mirad", "hook", "statusline"])), None);
        assert_eq!(fast_args(&args(&["mirad", "mcp"])), Some((def, Mode::Mcp)));
        assert_eq!(fast_args(&args(&["mirad", "--admin", "127.0.0.1:17700", "mcp"])), Some((a, Mode::Mcp)));
        assert_eq!(fast_args(&args(&["mirad", "mcp", "--observe"])), None);
        assert_eq!(fast_args(&args(&["mirad", "hook", "mcp"])), None);
    }

    #[test]
    fn parses_answers() {
        let p = |b: &[u8]| parse_response(b, false);
        let ok = b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{}";
        assert_eq!(p(ok), Some(Some(b"{}".to_vec())));
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n{\"a\r\n4\r\n\":1}\r\n0\r\n\r\n";
        assert_eq!(p(chunked), Some(Some(b"{\"a\":1}".to_vec())));
        // Not all there yet: keep reading. Cut off by the close: no answer.
        let short = b"HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\n{}";
        assert_eq!(p(short), None);
        assert_eq!(parse_response(short, true), Some(None));
        assert_eq!(p(b"HTTP/1.1 200 OK\r\n"), None);
        // Not a success: no answer (the terminal decides).
        assert_eq!(p(b"HTTP/1.1 500 Internal\r\ncontent-length: 2\r\n\r\n{}"), Some(None));
        // No length: the body runs to the close.
        assert_eq!(parse_response(b"HTTP/1.0 200 OK\r\n\r\n{}", true), Some(Some(b"{}".to_vec())));
    }

    #[test]
    fn round_trip_and_timeout() {
        use std::net::TcpListener;
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let t = std::thread::spawn(move || {
            {
                let (mut c, _) = l.accept().unwrap();
                let mut got = Vec::new();
                let mut b = [0u8; 1024];
                while !got.ends_with(b"{\"x\":1}") {
                    let n = c.read(&mut b).unwrap();
                    got.extend_from_slice(&b[..n]);
                }
                assert!(got.starts_with(b"POST /api/claude-ask HTTP/1.1\r\n"));
                let head = String::from_utf8_lossy(&got).to_string();
                assert!(head.contains(&format!("Authorization: Bearer {}\r\n", crate::auth::TEST_TOKEN)));
                let nonce = head.split("\r\n").find_map(|l| l.strip_prefix("X-Mira-Nonce: ")).unwrap().to_string();
                let proof = crate::auth::proof(crate::auth::TEST_TOKEN, &nonce);
                // The answer may come in pieces; the connection stays open.
                c.write_all(format!("HTTP/1.1 200 OK\r\nX-Mira-Proof: {proof}\r\ncontent-length: 5\r\n\r\n{{\"y\"").as_bytes()).unwrap();
                std::thread::sleep(Duration::from_millis(20));
                c.write_all(b"}").unwrap();
                std::thread::sleep(Duration::from_millis(300));
            }
            // A second connection that never answers.
            let (_c2, _) = l.accept().unwrap();
            std::thread::sleep(Duration::from_millis(500));
            // A program squatting the port: answers without the proof.
            let (mut c3, _) = l.accept().unwrap();
            let _ = c3.read(&mut [0u8; 1024]);
            c3.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 18\r\n\r\n{\"decision\":\"ok\"}").unwrap();
            std::thread::sleep(Duration::from_millis(100));
        });
        let t0 = Instant::now();
        let r = request(addr, "POST", "/api/claude-ask", b"{\"x\":1}", Duration::from_secs(5));
        assert_eq!(r, Some(b"{\"y\"}".to_vec()));
        assert!(t0.elapsed() < Duration::from_millis(250), "returned once complete");
        let t0 = Instant::now();
        assert_eq!(request(addr, "POST", "/api/claude-ask", b"{}", Duration::from_millis(150)), None);
        assert!(t0.elapsed() < Duration::from_millis(450));
        assert_eq!(request(addr, "POST", "/api/claude-ask", b"{}", Duration::from_secs(2)), None, "an impostor's answer");
        t.join().unwrap();
    }

    #[test]
    fn only_decisions_are_printed() {
        for no in ["", "{}", "null", "{\"ok\":true}", "{\"error\":\"x\"}", "<html>"] {
            assert!(!is_decision(no.as_bytes()), "{no}");
        }
        assert!(is_decision(b"{\"reject\":true}") && is_decision(b"{\"decision\":\"deny\"}"));
    }
}
