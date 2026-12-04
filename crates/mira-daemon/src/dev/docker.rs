//! Docker / Podman containers through the engine API on its unix socket
//! (reqwest's unix-socket transport; no extra crates), or on Windows the
//! Docker Desktop named pipe (a small HTTP/1.1 client). Event-driven: one
//! long-lived `/events` request; the list is re-read only when something
//! happens. Without a socket the feed says so and nothing runs.

#[cfg(not(windows))]
use anyhow::Context;
use anyhow::{Result, anyhow, bail};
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

/// Where the engine's named pipe is (Docker Desktop: `docker_engine`;
/// `DOCKER_HOST=npipe:////./pipe/…` and the config win).
#[cfg(windows)]
pub fn find_socket(cfg: &DockerCfg) -> Option<PathBuf> {
    let norm = |s: &str| {
        let p = s.trim().trim_start_matches("npipe://").replace('/', "\\");
        let name = p.trim_start_matches('\\').trim_start_matches(".\\pipe\\").trim_start_matches("pipe\\").to_string();
        PathBuf::from(format!(r"\\.\pipe\{name}"))
    };
    if !cfg.socket.trim().is_empty() {
        return Some(norm(&cfg.socket));
    }
    let mut c: Vec<PathBuf> = Vec::new();
    if let Ok(h) = std::env::var("DOCKER_HOST")
        && h.starts_with("npipe://")
    {
        c.push(norm(&h));
    }
    c.push(PathBuf::from(r"\\.\pipe\docker_engine"));
    c.push(PathBuf::from(r"\\.\pipe\podman-machine-default"));
    c.into_iter().find(|p| p.exists())
}

/// Where the engine socket is, if anywhere.
#[cfg(not(windows))]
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

#[cfg(not(windows))]
pub struct Engine {
    http: reqwest::Client,
    /// Same socket, no timeout (for the event stream).
    stream: reqwest::Client,
}

/// Windows: HTTP/1.1 over the engine's named pipe, a connection per
/// request (reqwest has no named-pipe transport).
#[cfg(windows)]
pub struct Engine {
    pipe: String,
}

/// The container event stream.
pub enum Events {
    #[cfg(not(windows))]
    Http(reqwest::Response),
    #[cfg(windows)]
    Pipe(http1::Response<tokio::net::windows::named_pipe::NamedPipeClient>),
}

impl Events {
    pub async fn chunk(&mut self) -> Result<Option<bytes::Bytes>> {
        match self {
            #[cfg(not(windows))]
            Events::Http(r) => Ok(r.chunk().await?),
            #[cfg(windows)]
            Events::Pipe(r) => r.chunk().await,
        }
    }
}

#[cfg(windows)]
impl Engine {
    pub fn new(pipe: &std::path::Path) -> Result<Self> {
        Ok(Self { pipe: pipe.display().to_string() })
    }

    async fn open(&self) -> Result<tokio::net::windows::named_pipe::NamedPipeClient> {
        use tokio::net::windows::named_pipe::ClientOptions;
        const ERROR_PIPE_BUSY: i32 = 231;
        for _ in 0..20 {
            match ClientOptions::new().open(&self.pipe) {
                Ok(c) => return Ok(c),
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => tokio::time::sleep(Duration::from_millis(50)).await,
                Err(e) => return Err(anyhow!("Docker isn't answering ({}): {e}", self.pipe)),
            }
        }
        bail!("Docker's pipe stays busy")
    }

    async fn call(&self, method: &str, path: &str) -> Result<(u16, Vec<u8>)> {
        let fut = async {
            let r = http1::request(self.open().await?, method, path).await?;
            let status = r.status;
            Ok::<_, anyhow::Error>((status, r.body().await?))
        };
        tokio::time::timeout(Duration::from_secs(20), fut).await.map_err(|_| anyhow!("Docker isn't answering"))?
    }

    pub async fn list(&self) -> Result<Vec<Container>> {
        let (code, body) = self.call("GET", "/containers/json?all=1").await?;
        if code >= 400 {
            bail!("Docker said {code}");
        }
        Ok(parse_list(&serde_json::from_slice(&body)?))
    }

    pub async fn op(&self, id: &str, op: &str) -> Result<()> {
        if !["start", "stop", "restart", "pause", "unpause"].contains(&op) {
            bail!("unknown container operation `{op}`");
        }
        let (code, body) = self.call("POST", &format!("/containers/{}/{op}", enc(id))).await?;
        if (200..300).contains(&code) || code == 304 {
            return Ok(());
        }
        let msg = serde_json::from_slice::<Value>(&body).ok().and_then(|v| v["message"].as_str().map(String::from)).unwrap_or_default();
        Err(anyhow!("Docker said {code}: {msg}"))
    }

    pub async fn logs(&self, id: &str, lines: usize) -> Result<Vec<String>> {
        let (code, body) = self.call("GET", &format!("/containers/{}/logs?stdout=1&stderr=1&tail={lines}", enc(id))).await?;
        if code >= 400 {
            bail!("Docker said {code}");
        }
        Ok(split_logs(&body))
    }

    pub async fn events(&self) -> Result<Events> {
        let filters = enc(r#"{"type":["container"]}"#);
        let r = http1::request(self.open().await?, "GET", &format!("/events?filters={filters}")).await?;
        if r.status >= 400 {
            bail!("Docker said {}", r.status);
        }
        Ok(Events::Pipe(r))
    }
}

/// Just enough HTTP/1.1 for the engine API over a byte stream: one
/// request per connection, `Content-Length`, chunked or read-to-close
/// bodies, read piece by piece for the event stream.
#[cfg(any(windows, test))]
pub mod http1 {
    use anyhow::{Context, Result, bail};
    use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

    pub struct Response<S> {
        pub status: u16,
        r: BufReader<S>,
        chunked: bool,
        /// Content-Length left (None: until the connection closes).
        left: Option<usize>,
        done: bool,
    }

    pub async fn request<S: AsyncRead + AsyncWrite + Unpin>(mut s: S, method: &str, path: &str) -> Result<Response<S>> {
        let req = format!("{method} {path} HTTP/1.1\r\nHost: docker\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
        s.write_all(req.as_bytes()).await?;
        s.flush().await?;
        let mut r = BufReader::new(s);
        let mut line = String::new();
        r.read_line(&mut line).await?;
        let status: u16 = line.split_whitespace().nth(1).and_then(|c| c.parse().ok()).context("not an HTTP answer")?;
        let (mut chunked, mut left) = (false, None);
        loop {
            line.clear();
            if r.read_line(&mut line).await? == 0 {
                bail!("the answer ended in its headers");
            }
            let l = line.trim_end();
            if l.is_empty() {
                break;
            }
            if let Some((k, v)) = l.split_once(':') {
                let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
                if k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked") {
                    chunked = true;
                } else if k == "content-length" {
                    left = v.parse().ok();
                }
            }
        }
        let done = !chunked && left == Some(0);
        Ok(Response { status, r, chunked, left: if chunked { None } else { left }, done })
    }

    impl<S: AsyncRead + Unpin> Response<S> {
        /// The next piece of the body; None at its end.
        pub async fn chunk(&mut self) -> Result<Option<bytes::Bytes>> {
            if self.done {
                return Ok(None);
            }
            if self.chunked {
                let mut line = String::new();
                if self.r.read_line(&mut line).await? == 0 {
                    self.done = true;
                    return Ok(None);
                }
                let size = usize::from_str_radix(line.trim().split(';').next().unwrap_or("").trim(), 16).context("bad chunk size")?;
                if size == 0 {
                    self.done = true;
                    return Ok(None);
                }
                let mut buf = vec![0u8; size + 2]; // the data and its CRLF
                self.r.read_exact(&mut buf).await?;
                buf.truncate(size);
                return Ok(Some(buf.into()));
            }
            let want = self.left.unwrap_or(16 * 1024).min(16 * 1024);
            let mut buf = vec![0u8; want];
            let n = self.r.read(&mut buf).await?;
            if n == 0 {
                self.done = true;
                return Ok(None);
            }
            if let Some(l) = self.left.as_mut() {
                *l -= n;
                if *l == 0 {
                    self.done = true;
                }
            }
            buf.truncate(n);
            Ok(Some(buf.into()))
        }

        pub async fn body(mut self) -> Result<Vec<u8>> {
            let mut out = Vec::new();
            while let Some(b) = self.chunk().await? {
                out.extend_from_slice(&b);
            }
            Ok(out)
        }
    }
}

#[cfg(not(windows))]
const BASE: &str = "http://docker";

#[cfg(not(windows))]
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
    pub async fn events(&self) -> Result<Events> {
        let filters = enc(r#"{"type":["container"]}"#);
        Ok(Events::Http(
            self.stream
                .get(format!("{BASE}/events?filters={filters}"))
                .send()
                .await?
                .error_for_status()?,
        ))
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

    /// The named-pipe client's HTTP: chunked, sized and read-to-close bodies.
    #[tokio::test]
    async fn http1_bodies() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        async fn answer(raw: &'static [u8]) -> http1::Response<tokio::io::DuplexStream> {
            let (a, mut b) = tokio::io::duplex(4096);
            tokio::spawn(async move {
                let mut req = [0u8; 256];
                let n = b.read(&mut req).await.unwrap();
                assert!(String::from_utf8_lossy(&req[..n]).starts_with("GET /events HTTP/1.1\r\n"));
                b.write_all(raw).await.unwrap();
            });
            http1::request(a, "GET", "/events").await.unwrap()
        }
        let mut r = answer(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n3;x=y\r\n!\n!\r\n0\r\n\r\n").await;
        assert_eq!(r.status, 200);
        assert_eq!(&r.chunk().await.unwrap().unwrap()[..], b"hello");
        assert_eq!(&r.chunk().await.unwrap().unwrap()[..], b"!\n!");
        assert!(r.chunk().await.unwrap().is_none());
        let r = answer(b"HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\n\r\nnopeEXTRA").await;
        assert_eq!(r.status, 404);
        assert_eq!(r.body().await.unwrap(), b"nope");
        let r = answer(b"HTTP/1.0 204 No Content\r\nContent-Length: 0\r\n\r\n").await;
        assert!(r.body().await.unwrap().is_empty());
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
