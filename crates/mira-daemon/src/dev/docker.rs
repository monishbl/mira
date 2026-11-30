//! Docker / Podman containers through the engine API on its unix socket
//! (reqwest's unix-socket transport; no extra crates). Event-driven: one
//! long-lived `/events` request; the list is re-read only when something
//! happens. Without a socket the feed says so and nothing runs.

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct DockerCfg {
    /// Socket path; empty = find it (DOCKER_HOST, /var/run/docker.sock,
    /// rootless Docker, Podman).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub socket: String,
    /// Container names to show (empty = all).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only: Vec<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    /// "running", "exited", "paused", "created", "restarting"…
    pub state: String,
    /// "Up 3 hours", "Exited (1) 2 minutes ago"…
    pub status: String,
}

/// Where the engine socket is, if anywhere.
pub fn find_socket(cfg: &DockerCfg) -> Option<PathBuf> {
    if !cfg.socket.trim().is_empty() {
        return Some(PathBuf::from(
            cfg.socket.trim().trim_start_matches("unix://"),
        ));
    }
    let mut c: Vec<PathBuf> = Vec::new();
    if let Ok(h) = std::env::var("DOCKER_HOST")
        && let Some(p) = h.strip_prefix("unix://")
    {
        c.push(p.into());
    }
    c.push("/var/run/docker.sock".into());
    if let Some(rt) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        c.push(rt.join("docker.sock"));
        c.push(rt.join("podman/podman.sock"));
    }
    c.push("/run/podman/podman.sock".into());
    c.into_iter().find(|p| p.exists())
}

pub struct Engine {
    http: reqwest::Client,
    /// Same socket, no timeout (for the event stream).
    stream: reqwest::Client,
}

const BASE: &str = "http://docker";

impl Engine {
    #[cfg(unix)]
    pub fn new(socket: &std::path::Path) -> Result<Self> {
        let p = socket.to_path_buf();
        Ok(Self {
            http: reqwest::Client::builder()
                .unix_socket(p.clone())
                .timeout(Duration::from_secs(20))
                .build()?,
            stream: reqwest::Client::builder().unix_socket(p).build()?,
        })
    }

    #[cfg(not(unix))]
    pub fn new(_socket: &std::path::Path) -> Result<Self> {
        bail!("Docker over a unix socket isn't supported on this OS")
    }

    pub async fn list(&self) -> Result<Vec<Container>> {
        let v: Value = self
            .http
            .get(format!("{BASE}/containers/json?all=1"))
            .send()
            .await
            .context("Docker isn't answering")?
            .error_for_status()?
            .json()
            .await?;
        Ok(parse_list(&v))
    }

    /// start / stop / restart / pause / unpause.
    pub async fn op(&self, id: &str, op: &str) -> Result<()> {
        if !["start", "stop", "restart", "pause", "unpause"].contains(&op) {
            bail!("unknown container operation `{op}`");
        }
        let res = self
            .http
            .post(format!("{BASE}/containers/{}/{op}", enc(id)))
            .send()
            .await
            .context("Docker isn't answering")?;
        // 304 = already in that state.
        if res.status().is_success() || res.status().as_u16() == 304 {
            return Ok(());
        }
        let code = res.status();
        let msg = res
            .json::<Value>()
            .await
            .ok()
            .and_then(|v| v["message"].as_str().map(String::from))
            .unwrap_or_default();
        Err(anyhow!("Docker said {code}: {msg}"))
    }

    pub async fn logs(&self, id: &str, lines: usize) -> Result<Vec<String>> {
        let bytes = self
            .http
            .get(format!(
                "{BASE}/containers/{}/logs?stdout=1&stderr=1&tail={lines}",
                enc(id)
            ))
            .send()
            .await
            .context("Docker isn't answering")?
            .error_for_status()?
            .bytes()
            .await?;
        Ok(split_logs(&bytes))
    }

    /// Opens the container event stream; resolves with each chunk.
    pub async fn events(&self) -> Result<reqwest::Response> {
        let filters = enc(r#"{"type":["container"]}"#);
        Ok(self
            .stream
            .get(format!("{BASE}/events?filters={filters}"))
            .send()
            .await?
            .error_for_status()?)
    }
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn parse_list(v: &Value) -> Vec<Container> {
    let mut out: Vec<Container> = v
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| Container {
                    id: c["Id"].as_str().unwrap_or("").chars().take(12).collect(),
                    name: c["Names"][0]
                        .as_str()
                        .unwrap_or("")
                        .trim_start_matches('/')
                        .to_string(),
                    image: c["Image"].as_str().unwrap_or("").to_string(),
                    state: c["State"].as_str().unwrap_or("").to_lowercase(),
                    status: c["Status"].as_str().unwrap_or("").to_string(),
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| (a.state != "running", &a.name).cmp(&(b.state != "running", &b.name)));
    out
}

/// Log output is either raw (TTY containers) or multiplexed: 8-byte headers
/// `[stream, 0, 0, 0, len (u32 BE)]` before each piece.
pub fn split_logs(b: &[u8]) -> Vec<String> {
    let muxed = b.len() >= 8 && b[0] <= 2 && b[1..4] == [0, 0, 0];
    let mut raw = Vec::with_capacity(b.len());
    if muxed {
        let mut i = 0;
        while i + 8 <= b.len() {
            let n = u32::from_be_bytes([b[i + 4], b[i + 5], b[i + 6], b[i + 7]]) as usize;
            let end = (i + 8 + n).min(b.len());
            raw.extend_from_slice(&b[i + 8..end]);
            i = end;
        }
    } else {
        raw.extend_from_slice(b);
    }
    raw.split(|c| *c == b'\n')
        .map(super::tasks::clean_line)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .skip_while(|l| l.is_empty())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

/// `(name, "running" | "exited")` from one event JSON object, if it's a
/// start or stop.
pub fn event_change(v: &Value) -> Option<(String, String)> {
    let action = v["Action"].as_str().or(v["status"].as_str())?;
    let state = match action {
        "start" | "unpause" | "restart" => "running",
        "die" | "stop" | "kill" | "pause" => "exited",
        _ => return None,
    };
    let name = v["Actor"]["Attributes"]["name"].as_str()?;
    Some((name.to_string(), state.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_engine_answers() {
        let v = json!([
            {"Id": "0123456789abcdef", "Names": ["/web"], "Image": "nginx", "State": "exited", "Status": "Exited (0) 1 hour ago"},
            {"Id": "fedcba9876543210", "Names": ["/db"], "Image": "postgres", "State": "running", "Status": "Up 2 hours"}
        ]);
        let l = parse_list(&v);
        assert_eq!(l[0].name, "db");
        assert_eq!(l[0].id, "fedcba987654");
        assert_eq!(l[1].state, "exited");

        let mut mux = vec![1, 0, 0, 0, 0, 0, 0, 6];
        mux.extend(b"hello\n");
        mux.extend([2, 0, 0, 0, 0, 0, 0, 14]);
        mux.extend(b"\x1b[31merr\x1b[0m!\n");
        assert_eq!(split_logs(&mux), ["hello", "err!"]);
        assert_eq!(split_logs(b"a\nb\n\n"), ["a", "b"]);

        let e =
            json!({"Type": "container", "Action": "die", "Actor": {"Attributes": {"name": "web"}}});
        assert_eq!(event_change(&e), Some(("web".into(), "exited".into())));
        assert_eq!(event_change(&json!({"Action": "exec_start"})), None);
        assert_eq!(enc("a b/c"), "a%20b%2Fc");
    }

    /// A fake engine on a unix socket: list, start, logs and events.
    #[cfg(unix)]
    #[tokio::test]
    async fn talks_to_an_engine_over_a_unix_socket() {
        use axum::routing::{get, post};
        let sock = std::env::temp_dir().join(format!("mira-docker-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock);
        let app = axum::Router::new()
            .route(
                "/containers/json",
                get(|| async {
                    axum::Json(json!([{"Id": "abc", "Names": ["/test"], "Image": "alpine", "State": "running", "Status": "Up"}]))
                }),
            )
            .route(
                "/containers/{id}/{op}",
                post(|axum::extract::Path((id, op)): axum::extract::Path<(String, String)>| async move {
                    if id == "test" && op == "start" {
                        axum::http::StatusCode::NO_CONTENT
                    } else {
                        axum::http::StatusCode::NOT_FOUND
                    }
                }),
            )
            .route(
                "/containers/{id}/logs",
                get(|| async {
                    let mut b = vec![1u8, 0, 0, 0, 0, 0, 0, 3];
                    b.extend(b"hi\n");
                    b
                }),
            )
            .route(
                "/events",
                get(|| async { r#"{"Action":"start","Actor":{"Attributes":{"name":"test"}}}"#.to_string() + "\n" }),
            );
        let l = tokio::net::UnixListener::bind(&sock).unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let e = Engine::new(&sock).unwrap();
        assert_eq!(e.list().await.unwrap()[0].name, "test");
        e.op("test", "start").await.unwrap();
        assert!(e.op("nope", "start").await.is_err());
        assert!(e.op("test", "rm").await.is_err());
        assert_eq!(e.logs("test", 10).await.unwrap(), ["hi"]);
        let mut ev = e.events().await.unwrap();
        let chunk = ev.chunk().await.unwrap().unwrap();
        let v: Value = serde_json::from_slice(chunk.trim_ascii()).unwrap();
        assert_eq!(event_change(&v), Some(("test".into(), "running".into())));
        let _ = std::fs::remove_file(&sock);
    }
}
