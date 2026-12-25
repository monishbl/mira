//! Downloads in qBittorrent and Transmission: how far, how fast. A tap
//! stops one or starts it again.

use super::{feed, row, span};
use crate::hub::Hub;
use anyhow::{Context, Result, anyhow, bail};
use mira_proto::{Feed, FeedItem};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Where an app's web interface answers.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Login {
    /// "http://127.0.0.1:8080"
    pub url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub user: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub password: String,
}

impl Login {
    fn base(&self) -> String {
        let u = self.url.trim().trim_end_matches('/');
        if u.contains("://") { u.into() } else { format!("http://{u}") }
    }
}

struct One {
    tap: String,
    name: String,
    /// 0..1
    done: f64,
    speed: u64,
    eta: i64,
    stopped: bool,
    wrong: bool,
}

fn rate(n: u64) -> String {
    if n >= 1 << 20 { format!("{:.1} MB/s", n as f64 / (1 << 20) as f64) } else { format!("{} KB/s", n >> 10) }
}

fn show(o: &One) -> FeedItem {
    let done = o.done >= 1.0;
    let sub = if o.wrong {
        "something is wrong with it".into()
    } else if o.stopped {
        if done { "done".into() } else { "stopped · tap to go on".into() }
    } else if done {
        "done · sharing".into()
    } else if o.speed == 0 {
        "waiting".into()
    } else {
        // 8640000: qBittorrent's "no idea".
        let left = (o.eta > 0 && o.eta < 8_640_000).then(|| format!(" · {} left", span(o.eta.max(60)))).unwrap_or_default();
        format!("{}{left}", rate(o.speed))
    };
    let accent = if o.wrong { "red" } else if done { "green" } else if o.stopped { "" } else { "blue" };
    row(&o.name, sub, format!("{} %", (o.done * 100.0).floor()), accent, Some(o.tap.clone()))
}

// ---- qBittorrent ----------------------------------------------------------------

/// Its session cookie ("name=value").
static COOKIE: Mutex<Option<String>> = Mutex::new(None);

async fn qbit(hub: &Hub, l: &Login, path: &str, form: Option<&[(&str, &str)]>) -> Result<reqwest::Response> {
    let base = l.base();
    let ask = |cookie: Option<String>| {
        let url = format!("{base}/api/v2/{path}");
        let mut r = if let Some(f) = form { hub.http.post(url).form(f) } else { hub.http.get(url) };
        r = r.header("referer", &base).timeout(Duration::from_secs(8));
        if let Some(c) = cookie {
            r = r.header("cookie", c);
        }
        r.send()
    };
    let kept = COOKIE.lock().unwrap().clone();
    let r = ask(kept).await?;
    if r.status() != StatusCode::FORBIDDEN && r.status() != StatusCode::UNAUTHORIZED {
        return Ok(r);
    }
    if l.user.is_empty() && l.password.is_empty() {
        bail!("qBittorrent wants its name and password (admin panel → Apps & services)");
    }
    let r = hub.http.post(format!("{base}/api/v2/auth/login")).form(&[("username", &l.user), ("password", &l.password)]).header("referer", &base).timeout(Duration::from_secs(8)).send().await?;
    if r.status() == StatusCode::FORBIDDEN {
        bail!("qBittorrent blocks this PC for now (too many wrong passwords)");
    }
    // Older versions say 200 with "Fails."; newer ones 401.
    let cookie = r.headers().get("set-cookie").and_then(|c| c.to_str().ok()).and_then(|c| c.split(';').next()).map(String::from);
    let cookie = cookie.filter(|_| r.status().is_success()).ok_or_else(|| anyhow!("qBittorrent: wrong name or password"))?;
    *COOKIE.lock().unwrap() = Some(cookie.clone());
    Ok(ask(Some(cookie)).await?)
}

fn qbit_list(v: &Value) -> Vec<One> {
    let one = |t: &Value| {
        let state = t["state"].as_str().unwrap_or("");
        // "paused…" up to version 4, "stopped…" since 5.
        let stopped = state.starts_with("paused") || state.starts_with("stopped");
        Some(One {
            tap: format!("qbit:{}:{}", if stopped { "start" } else { "stop" }, t["hash"].as_str()?),
            name: t["name"].as_str()?.into(),
            done: t["progress"].as_f64().unwrap_or(0.0),
            speed: t["dlspeed"].as_u64().unwrap_or(0),
            eta: t["eta"].as_i64().unwrap_or(0),
            stopped,
            wrong: state == "error" || state == "missingFiles",
        })
    };
    v.as_array().into_iter().flatten().filter_map(one).collect()
}

// ---- Transmission -----------------------------------------------------------------

static SESSION: Mutex<String> = Mutex::new(String::new());

async fn transmission(hub: &Hub, l: &Login, body: Value) -> Result<Value> {
    let base = l.base();
    let url = if base.ends_with("/rpc") { base } else { format!("{base}/transmission/rpc") };
    // The first answer may only hand out the session's number.
    for _ in 0..2 {
        let session = SESSION.lock().unwrap().clone();
        let mut r = hub.http.post(&url).header("x-transmission-session-id", session).json(&body).timeout(Duration::from_secs(8));
        if !l.user.is_empty() {
            r = r.basic_auth(&l.user, Some(&l.password));
        }
        let r = r.send().await?;
        match r.status() {
            StatusCode::CONFLICT => {
                let id = r.headers().get("x-transmission-session-id").and_then(|h| h.to_str().ok()).context("Transmission didn't give a session")?;
                *SESSION.lock().unwrap() = id.into();
            }
            StatusCode::UNAUTHORIZED => bail!("Transmission: wrong name or password"),
            _ => return Ok(r.error_for_status()?.json().await?),
        }
    }
    bail!("Transmission keeps asking for a new session")
}

fn transmission_list(v: &Value) -> Vec<One> {
    let one = |t: &Value| {
        let stopped = t["status"].as_u64() == Some(0);
        Some(One {
            tap: format!("tr:{}:{}", if stopped { "start" } else { "stop" }, t["hashString"].as_str()?),
            name: t["name"].as_str()?.into(),
            done: t["percentDone"].as_f64().unwrap_or(0.0),
            speed: t["rateDownload"].as_u64().unwrap_or(0),
            eta: t["eta"].as_i64().unwrap_or(0),
            stopped,
            wrong: t["error"].as_u64().is_some_and(|e| e > 0),
        })
    };
    v["arguments"]["torrents"].as_array().into_iter().flatten().filter_map(one).collect()
}

// ---- both --------------------------------------------------------------------------

pub async fn list(hub: Arc<Hub>) -> Result<Feed> {
    let c = super::cfg(&hub);
    let mut all = Vec::new();
    let mut wrong = Vec::new();
    let mut take = |name: &str, r: Result<Vec<One>>| match r {
        Ok(v) => all.extend(v),
        Err(e) if e.downcast_ref::<reqwest::Error>().is_some_and(|e| e.is_connect()) => wrong.push(format!("{name} isn't open")),
        Err(e) => wrong.push(crate::net::explain(&e)),
    };
    if let Some(l) = &c.qbittorrent {
        let r = async { Ok(qbit_list(&qbit(&hub, l, "torrents/info?sort=added_on&reverse=true&limit=30", None).await?.error_for_status()?.json().await?)) };
        take("qBittorrent", r.await);
    }
    if let Some(l) = &c.transmission {
        let ask = json!({ "method": "torrent-get", "arguments": { "fields": ["name", "percentDone", "rateDownload", "eta", "status", "hashString", "error"] } });
        take("Transmission", transmission(&hub, l, ask).await.map(|v| transmission_list(&v)));
    }
    // Downloading first, then stopped ones, then done.
    all.sort_by_key(|o| (o.done >= 1.0, o.stopped));
    all.truncate(30);
    let speed: u64 = all.iter().map(|o| o.speed).sum();
    let status = match (wrong.is_empty(), all.is_empty(), speed) {
        (false, ..) => wrong.join(" · "),
        (_, true, _) => "No downloads".into(),
        (_, _, 0) => String::new(),
        (_, _, n) => rate(n),
    };
    Ok(feed("Torrents", status, all.iter().map(show).collect()))
}

pub async fn tap(hub: Arc<Hub>, tap: String) -> Result<()> {
    let mut p = tap.splitn(3, ':');
    let (Some(app), Some(what @ ("start" | "stop")), Some(id)) = (p.next(), p.next(), p.next()) else { bail!("bad tap") };
    let c = super::cfg(&hub);
    if app == "qbit" {
        let l = c.qbittorrent.context("qBittorrent isn't set up")?;
        let mut r = qbit(&hub, &l, &format!("torrents/{what}"), Some(&[("hashes", id)])).await?;
        if r.status() == StatusCode::NOT_FOUND {
            // Version 4's words.
            let old = if what == "start" { "torrents/resume" } else { "torrents/pause" };
            r = qbit(&hub, &l, old, Some(&[("hashes", id)])).await?;
        }
        r.error_for_status()?;
    } else {
        let l = c.transmission.context("Transmission isn't set up")?;
        transmission(&hub, &l, json!({ "method": format!("torrent-{what}"), "arguments": { "ids": [id] } })).await?;
    }
    // The apps show it only on their next round (qBittorrent: 1.5 s).
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_millis(1700)).await;
        super::refresh("day:torrents");
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows() {
        let q = qbit_list(&json!([
            {"hash": "a", "name": "Linux", "progress": 0.426, "dlspeed": 3_145_728, "eta": 600, "state": "downloading"},
            {"hash": "b", "name": "Old", "progress": 0.1, "dlspeed": 0, "eta": 8_640_000, "state": "pausedDL"},
            {"hash": "c", "name": "New", "progress": 1, "state": "stoppedUP"},
            {"hash": "d", "name": "Bad", "progress": 0.2, "state": "missingFiles"}]));
        let r: Vec<_> = q.iter().map(show).collect();
        assert_eq!((r[0].sub.as_str(), r[0].trailing.as_str(), r[0].tap.as_deref()), ("3.0 MB/s · 10 min left", "42 %", Some("qbit:stop:a")));
        assert_eq!((r[1].tap.as_deref(), r[2].sub.as_str(), r[3].accent.as_str()), (Some("qbit:start:b"), "done", "red"));
        let t = transmission_list(&json!({"arguments": {"torrents": [{"name": "T", "percentDone": 1, "rateDownload": 0, "eta": -1, "status": 6, "hashString": "z", "error": 0}]}}));
        assert_eq!((show(&t[0]).sub.as_str(), t[0].tap.as_str()), ("done · sharing", "tr:stop:z"));
    }

    #[test]
    fn addresses() {
        assert_eq!(Login { url: "localhost:8080/".into(), ..Default::default() }.base(), "http://localhost:8080");
    }
}
