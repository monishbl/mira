//! Plex: what's playing on your server and what to go on with. A tap opens
//! it in Plex's web player.

use super::{feed, json as get, row, span};
use crate::hub::Hub;
use anyhow::{Context, Result};
use mira_proto::{Feed, FeedItem};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

/// A server's address and key (Audiobookshelf's too).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct PlexCfg {
    /// "http://127.0.0.1:32400"
    pub url: String,
    pub token: String,
}

impl PlexCfg {
    pub fn base(&self, usual: &str) -> String {
        let u = self.url.trim().trim_end_matches('/');
        match u {
            "" => usual.into(),
            u if u.contains("://") => u.into(),
            u => format!("http://{u}"),
        }
    }
}

fn titles(m: &Value) -> Option<(String, String)> {
    let title = m["title"].as_str()?.to_string();
    let Some(show) = m["grandparentTitle"].as_str() else { return Some((title, m["year"].as_u64().map(|y| y.to_string()).unwrap_or_default())) };
    match (m["parentIndex"].as_u64(), m["index"].as_u64()) {
        (Some(s), Some(e)) if m["type"] == "episode" => Some((show.into(), format!("S{s} E{e} · {title}"))),
        _ => Some((title, show.into())),
    }
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v["MediaContainer"]["Metadata"].as_array().into_iter().flatten()
}

fn rows(playing: &Value, deck: &Value, base: &str, server: &str) -> Vec<FeedItem> {
    let link = |m: &Value| m["ratingKey"].as_str().filter(|_| !server.is_empty()).map(|k| format!("open:{base}/web/index.html#!/server/{server}/details?key=%2Flibrary%2Fmetadata%2F{k}"));
    let left = |m: &Value| Some(span((m["duration"].as_i64()? - m["viewOffset"].as_i64()?) / 1000));
    let now = list(playing).filter_map(|m| {
        let (title, sub) = titles(m)?;
        let on = m["Player"]["title"].as_str().unwrap_or("Plex");
        let paused = m["Player"]["state"] == "paused";
        Some(row(title, format!("{sub} · on {on}"), if paused { "paused" } else { "playing" }, "green", link(m)))
    });
    let next = list(deck).filter_map(|m| {
        let (title, sub) = titles(m)?;
        Some(row(title, sub, left(m).map(|l| format!("{l} left")).unwrap_or_default(), "orange", link(m)))
    });
    now.chain(next).take(25).collect()
}

pub async fn watching(hub: Arc<Hub>) -> Result<Feed> {
    let c = super::cfg(&hub).plex.context("Plex isn't set up")?;
    let base = c.base("http://127.0.0.1:32400");
    let ask = |path: &str| get(hub.http.get(format!("{base}{path}")).header("accept", "application/json").header("x-plex-token", &c.token));
    let (playing, deck, id) = tokio::join!(ask("/status/sessions"), ask("/library/onDeck?X-Plex-Container-Start=0&X-Plex-Container-Size=20"), ask("/identity"));
    let deck = deck.map_err(|e| match e.downcast_ref::<reqwest::Error>() {
        Some(r) if r.is_connect() => anyhow::anyhow!("The Plex server isn't answering"),
        Some(r) if r.status().is_some_and(|s| s == 401 || s == 403) => anyhow::anyhow!("Plex refused the token (admin panel → Apps & services)"),
        _ => e,
    })?;
    let id = id.unwrap_or_default();
    // (Sessions are only for the server's owner: without them the rest still shows.)
    let v = rows(&playing.unwrap_or_default(), &deck, &base, id["MediaContainer"]["machineIdentifier"].as_str().unwrap_or(""));
    Ok(feed("Plex", if v.is_empty() { "Nothing to go on with" } else { "" }, v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn playing_then_on_deck() {
        let m = |v: Value| json!({"MediaContainer": {"Metadata": [v]}});
        let p = m(json!({"type": "movie", "title": "Film", "year": 2020, "ratingKey": "5", "Player": {"title": "TV", "state": "playing"}}));
        let d = m(json!({"type": "episode", "title": "Pilot", "grandparentTitle": "Show", "parentIndex": 1, "index": 2, "ratingKey": "9", "duration": 3_000_000, "viewOffset": 1_200_000}));
        let r = rows(&p, &d, "http://a:32400", "srv");
        assert_eq!((r[0].sub.as_str(), r[0].trailing.as_str()), ("2020 · on TV", "playing"));
        assert_eq!((r[1].title.as_str(), r[1].sub.as_str(), r[1].trailing.as_str()), ("Show", "S1 E2 · Pilot", "30 min left"));
        assert_eq!(r[1].tap.as_deref(), Some("open:http://a:32400/web/index.html#!/server/srv/details?key=%2Flibrary%2Fmetadata%2F9"));
        assert!(rows(&json!({}), &json!({}), "", "").is_empty());
    }
}
