//! Stremio: the library of a signed-in account, as its own apps read it
//! (api.strem.io, from stremio-core). Only the sign-in's key is kept, never
//! the password. Rows open in Stremio on the PC by its `stremio://` links.

use super::{cfg, feed, json, row, span};
use crate::hub::Hub;
use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Utc};
use mira_proto::{Feed, FeedItem};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use tokio::sync::Mutex;

const API: &str = "https://api.strem.io/api";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct StremioCfg {
    pub email: String,
    pub key: String,
}

#[derive(Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
struct State {
    #[serde(rename = "lastWatched")]
    last_watched: Option<String>,
    #[serde(rename = "timeOffset")]
    offset: f64,
    duration: f64,
    video_id: Option<String>,
    #[serde(rename = "noNotif")]
    no_notif: bool,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
struct Item {
    #[serde(rename = "_id")]
    id: String,
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    removed: bool,
    #[serde(default)]
    temp: bool,
    #[serde(default)]
    state: State,
}

/// Stremio's own rule for "Continue watching".
fn unfinished(i: &Item) -> bool {
    i.kind != "other" && (!i.removed || i.temp) && i.state.offset > 0.0
}

/// Series in the library that Stremio itself would tell you about.
fn followed(i: &Item) -> bool {
    i.kind == "series" && !i.removed && !i.temp && !i.state.no_notif && i.id.starts_with("tt")
}

/// One part of a `stremio:///detail/…` link.
fn part(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn link(kind: &str, id: &str, video: Option<&str>) -> String {
    let base = format!("stremio:///detail/{}/{}", part(kind), part(id));
    video.map_or(base.clone(), |v| format!("{base}/{}", part(v)))
}

/// "tt123:2:5" → "S2 E5"
fn episode(video: &str) -> Option<String> {
    let mut p = video.rsplit(':');
    let (e, s) = (p.next()?.parse::<u32>().ok()?, p.next()?.parse::<u32>().ok()?);
    p.next().map(|_| format!("S{s} E{e}"))
}

fn watching_feed(items: &[Item]) -> Feed {
    let mut v: Vec<&Item> = items.iter().filter(|i| unfinished(i)).collect();
    v.sort_by(|a, b| b.state.last_watched.cmp(&a.state.last_watched));
    let rows: Vec<FeedItem> = v
        .iter()
        .take(20)
        .map(|i| {
            let s = &i.state;
            let left = ((s.duration - s.offset) / 60_000.0).round();
            let left = (s.duration > 0.0 && left >= 1.0).then(|| format!("{left:.0} min left"));
            let sub: Vec<String> = [s.video_id.as_deref().and_then(episode), left].into_iter().flatten().collect();
            let done = if s.duration > 0.0 { format!("{:.0} %", (s.offset / s.duration * 100.0).clamp(0.0, 100.0)) } else { String::new() };
            row(&i.name, sub.join(" · "), done, "purple", Some(link(&i.kind, &i.id, s.video_id.as_deref())))
        })
        .collect();
    let status = if rows.is_empty() { "Nothing started".into() } else { String::new() };
    feed("Continue watching", status, rows)
}

/// Out in the last two weeks, or coming in the next two.
fn episodes_feed(metas: &[Value], now: DateTime<Utc>) -> Feed {
    let mut v: Vec<(i64, FeedItem)> = Vec::new();
    for m in metas {
        let (Some(id), Some(name)) = (m["id"].as_str().or(m["imdb_id"].as_str()), m["name"].as_str()) else { continue };
        for e in m["videos"].as_array().into_iter().flatten() {
            let Some(at) = e["released"].as_str().and_then(|s| DateTime::parse_from_rfc3339(s).ok()) else { continue };
            let secs = (at.with_timezone(&Utc) - now).num_seconds();
            let season = e["season"].as_u64().unwrap_or(0);
            if secs.abs() > 14 * 86_400 || season == 0 {
                continue;
            }
            let n = e["episode"].as_u64().or(e["number"].as_u64()).unwrap_or(0);
            let title = e["name"].as_str().or(e["title"].as_str()).unwrap_or("");
            let out = secs <= 0;
            let when = if out { format!("{} ago", span(-secs)).replace("now ago", "now") } else { format!("in {}", span(secs)) };
            let tap = out.then(|| link("series", id, e["id"].as_str()));
            v.push((secs, row(name, format!("S{season} E{n} · {title}").trim_end_matches(" · "), when, if out { "green" } else { "" }, tap)));
        }
    }
    // Newest that's out first, then what's coming.
    v.sort_by_key(|(s, _)| if *s <= 0 { (0, -s) } else { (1, *s) });
    let rows: Vec<FeedItem> = v.into_iter().take(24).map(|(_, r)| r).collect();
    let status = if rows.is_empty() { "Nothing new these two weeks".into() } else { String::new() };
    feed("New episodes", status, rows)
}

/// Stremio answers 200 with `{"error": {"message": …}}`.
fn result(v: Value) -> Result<Value> {
    if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
        let m = e["message"].as_str().unwrap_or("refused");
        // 1: the session doesn't exist (signed out elsewhere).
        if e["code"].as_i64() == Some(1) {
            bail!("Sign in to Stremio again (admin panel → Apps & services)");
        }
        bail!("Stremio: {m}");
    }
    v.get("result").cloned().context("Stremio's answer made no sense")
}

/// The admin panel's sign-in: returns what to keep.
pub async fn sign_in(hub: &Hub, email: &str, password: &str) -> Result<StremioCfg> {
    let body = json!({ "type": "Login", "email": email, "password": password, "facebook": false });
    let r = result(json(hub.http.post(format!("{API}/login")).json(&body)).await?)?;
    let key = r["authKey"].as_str().context("Stremio gave no key")?;
    Ok(StremioCfg { email: email.into(), key: key.into() })
}

/// The library as last seen: only what changed since is fetched.
#[derive(Default)]
struct Seen {
    key: String,
    items: HashMap<String, (i64, Option<Item>)>,
}

static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(Default::default);

async fn library(hub: &Hub) -> Result<Vec<Item>> {
    let c = cfg(hub).stremio.ok_or_else(|| anyhow!("Stremio isn't set up"))?;
    let mut seen = SEEN.lock().await;
    if seen.key != c.key {
        *seen = Seen { key: c.key.clone(), ..Default::default() };
    }
    let ask = |what: &str, more: Value| {
        let mut b = json!({ "authKey": c.key, "collection": "libraryItem" });
        b.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap_or_default());
        hub.http.post(format!("{API}/{what}")).json(&b)
    };
    let meta: Vec<(String, i64)> = serde_json::from_value(result(json(ask("datastoreMeta", json!({}))).await?)?)?;
    let new: Vec<&str> = meta.iter().filter(|(id, at)| seen.items.get(id).is_none_or(|(a, _)| a != at)).map(|(id, _)| id.as_str()).collect();
    if !new.is_empty() {
        let got = result(json(ask("datastoreGet", json!({ "ids": new, "all": false }))).await?)?;
        let mut got: HashMap<String, Item> = got.as_array().into_iter().flatten().filter_map(|v| serde_json::from_value::<Item>(v.clone()).ok()).map(|i| (i.id.clone(), i)).collect();
        for (id, at) in &meta {
            if seen.items.get(id).is_none_or(|(a, _)| a != at) {
                // Only what a list could show stays in memory.
                let keep = got.remove(id).filter(|i| unfinished(i) || followed(i));
                seen.items.insert(id.clone(), (*at, keep));
            }
        }
    }
    let there: std::collections::HashSet<&str> = meta.iter().map(|(id, _)| id.as_str()).collect();
    seen.items.retain(|id, _| there.contains(id.as_str()));
    Ok(seen.items.values().filter_map(|(_, i)| i.clone()).collect())
}

pub async fn watching(hub: Arc<Hub>) -> Result<Feed> {
    Ok(watching_feed(&library(&hub).await?))
}

pub async fn episodes(hub: Arc<Hub>) -> Result<Feed> {
    let mut ids: Vec<String> = library(&hub).await?.into_iter().filter(followed).map(|i| i.id).collect();
    ids.sort();
    let mut metas = Vec::new();
    for some in ids.chunks(50) {
        let url = format!("https://v3-cinemeta.strem.io/catalog/series/last-videos/lastVideosIds={}.json", some.join(","));
        let v = json(hub.http.get(url)).await?;
        metas.extend(v["metasDetailed"].as_array().cloned().unwrap_or_default().into_iter().filter(|m| !m.is_null()));
    }
    Ok(episodes_feed(&metas, Utc::now()))
}

pub async fn tap(hub: Arc<Hub>, tap: String) -> Result<()> {
    if !tap.starts_with("stremio:///detail/") {
        bail!("bad tap");
    }
    hub.toast("Opening Stremio…");
    mira_platform::launch::launch(&tap, &[]).context("Is Stremio installed on this PC?")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, kind: &str, offset: f64, at: &str, video: Option<&str>) -> Item {
        serde_json::from_value(json!({ "_id": id, "name": id, "type": kind, "removed": false, "temp": false, "_mtime": "x",
            "state": { "lastWatched": at, "timeOffset": offset, "duration": 3_600_000, "video_id": video, "timeWatched": 1, "noNotif": false } })).unwrap()
    }

    #[test]
    fn continue_watching_as_stremio_does() {
        let mut gone = item("tt3", "movie", 9.0, "2026-12-25T00:00:00Z", None);
        gone.removed = true;
        let f = watching_feed(&[
            item("tt1", "movie", 1_800_000.0, "2026-12-01T00:00:00Z", Some("tt1")),
            item("tt2", "series", 900_000.0, "2026-12-20T00:00:00Z", Some("tt2:2:5")),
            item("tt4", "movie", 0.0, "2026-12-24T00:00:00Z", None),
            gone,
        ]);
        let got: Vec<_> = f.items.iter().map(|i| (i.title.as_str(), i.sub.as_str(), i.trailing.as_str(), i.tap.as_deref().unwrap())).collect();
        assert_eq!(got, [("tt2", "S2 E5 · 45 min left", "25 %", "stremio:///detail/series/tt2/tt2%3A2%3A5"), ("tt1", "30 min left", "50 %", "stremio:///detail/movie/tt1/tt1")]);
    }

    #[test]
    fn episodes_out_first_then_coming() {
        let now = DateTime::parse_from_rfc3339("2026-12-25T12:00:00Z").unwrap().with_timezone(&Utc);
        let e = |n: u32, at: &str| json!({ "id": format!("tt2:1:{n}"), "season": 1, "episode": n, "name": "x", "released": at });
        let m = json!({ "id": "tt2", "name": "Show", "videos": [e(1, "2026-11-01T00:00:00Z"), e(2, "2026-12-20T12:00:00Z"), e(4, "2026-12-27T12:00:00Z"), e(3, "2026-12-24T11:00:00Z"),
            { "id": "tt2:0:1", "season": 0, "episode": 1, "released": "2026-12-24T11:00:00Z" }] });
        let f = episodes_feed(&[m], now);
        let got: Vec<_> = f.items.iter().map(|i| (i.sub.as_str(), i.trailing.as_str(), i.tap.is_some())).collect();
        assert_eq!(got, [("S1 E3 · x", "1 day ago", true), ("S1 E2 · x", "5 days ago", true), ("S1 E4 · x", "in 2 days", false)]);
    }

    #[test]
    fn a_dead_session_says_sign_in() {
        let e = result(json!({ "result": null, "error": { "code": 1, "message": "Session does not exist" } })).unwrap_err();
        assert!(e.to_string().contains("Sign in"), "{e}");
        assert!(result(json!({ "error": { "code": 3, "message": "Wrong passphrase" } })).unwrap_err().to_string().contains("Wrong passphrase"));
        assert_eq!(result(json!({ "result": [1], "error": null })).unwrap(), json!([1]));
    }
}
