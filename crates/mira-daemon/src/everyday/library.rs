//! Your playlists and what you played last, from Spotify and Cider (Apple
//! Music), and Spotify's devices. A tap plays it.

use super::{feed, row};
use crate::feeds::music::{MusicCfg, cider_call};
use crate::hub::Hub;
use anyhow::{Context, Result, anyhow, bail};
use mira_proto::{Feed, FeedItem};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn cfg(hub: &Hub) -> MusicCfg {
    hub.config.borrow().integrations.music.clone().unwrap_or_default()
}

pub fn has_library(c: &crate::config::Integrations) -> bool {
    c.music.as_ref().is_some_and(|m| m.cider.is_some() || !m.spotify_refresh_token.is_empty())
}

pub fn has_spotify(c: &crate::config::Integrations) -> bool {
    c.music.as_ref().is_some_and(|m| !m.spotify_refresh_token.is_empty())
}

/// One call to Spotify; `None` for an empty answer.
async fn spotify(hub: &Hub, method: Method, path: &str, body: Option<Value>) -> Result<Option<Value>> {
    let token = hub.spotify.token(hub, &cfg(hub)).await?;
    let mut r = hub.http.request(method, format!("https://api.spotify.com/v1{path}")).bearer_auth(token).timeout(Duration::from_secs(10));
    if let Some(b) = &body {
        r = r.json(b);
    }
    let r = r.send().await?;
    let status = r.status();
    let text = r.text().await.unwrap_or_default();
    if status.is_success() {
        return Ok(serde_json::from_str(&text).ok());
    }
    bail!(refusal(status, &text))
}

/// Spotify's refusals, in words.
fn refusal(status: StatusCode, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    let said = v["error"]["message"].as_str().unwrap_or("");
    let reason = v["error"]["reason"].as_str().unwrap_or("");
    let premium = reason == "PREMIUM_REQUIRED" || said.to_ascii_lowercase().contains("premium");
    match status {
        _ if premium => "Spotify only allows this with Premium".into(),
        StatusCode::FORBIDDEN if said.to_ascii_lowercase().contains("scope") => "Reconnect Spotify once for this (admin panel → Apps & services)".into(),
        StatusCode::NOT_FOUND => "Spotify isn't open on any device".into(),
        StatusCode::TOO_MANY_REQUESTS => "Spotify wants a short break".into(),
        s if said.is_empty() => format!("Spotify answered {}", s.as_u16()),
        _ => format!("Spotify: {said}"),
    }
}

fn spotify_playlists(v: &Value) -> Vec<FeedItem> {
    v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let songs = p["items"]["total"].as_u64().or(p["tracks"]["total"].as_u64()).map(|n| format!("{n} songs")).unwrap_or_default();
            Some(row(p["name"].as_str()?, "Spotify playlist", songs, "green", Some(p["uri"].as_str()?.to_string())))
        })
        .collect()
}

fn spotify_recent(v: &Value) -> Vec<FeedItem> {
    let mut out: Vec<FeedItem> = Vec::new();
    for t in v["items"].as_array().into_iter().flatten().map(|i| &i["track"]) {
        let (Some(name), Some(uri)) = (t["name"].as_str(), t["uri"].as_str()) else { continue };
        if out.iter().any(|i| i.tap.as_deref() == Some(uri)) {
            continue;
        }
        out.push(row(name, t["artists"][0]["name"].as_str().unwrap_or(""), "recent", "", Some(uri.into())));
    }
    out
}

/// Apple Music's lists, straight or in Cider's `data` wrapper.
fn apple_rows(v: &Value, what: &str) -> Vec<FeedItem> {
    let list = v["data"].as_array().or(v["data"]["data"].as_array());
    list.into_iter()
        .flatten()
        .filter_map(|x| {
            let a = &x["attributes"];
            let sub = a["artistName"].as_str().or(a["curatorName"].as_str()).unwrap_or("Apple Music");
            let tap = format!("cider:{}:{}", x["type"].as_str()?, x["id"].as_str()?);
            Some(row(a["name"].as_str()?, sub, what, "purple", Some(tap)))
        })
        .collect()
}

async fn apple(hub: &Hub, path: &str) -> Result<Value> {
    let r = cider_call(hub, Method::POST, "/api/v1/amapi/run-v3", Some(json!({ "path": path }))).await?;
    Ok(r.json().await?)
}

pub async fn library(hub: Arc<Hub>) -> Result<Feed> {
    if let Some(q) = searching() {
        return find(&hub, &q).await;
    }
    let c = cfg(&hub);
    let (cider, spot) = (c.cider.is_some(), !c.spotify_refresh_token.is_empty());
    let a = async {
        if !cider {
            return Ok(vec![]);
        }
        let (recent, lists) = tokio::try_join!(apple(&hub, "/v1/me/recent/played?limit=10"), apple(&hub, "/v1/me/library/playlists?limit=25"))?;
        let mut v = apple_rows(&recent, "recent");
        v.extend(apple_rows(&lists, "playlist"));
        Ok::<_, anyhow::Error>(v)
    };
    let s = async {
        if !spot {
            return Ok(vec![]);
        }
        let (recent, lists) = tokio::try_join!(spotify(&hub, Method::GET, "/me/player/recently-played?limit=10", None), spotify(&hub, Method::GET, "/me/playlists?limit=25", None))?;
        let mut v = spotify_recent(&recent.unwrap_or_default());
        v.extend(spotify_playlists(&lists.unwrap_or_default()));
        Ok(v)
    };
    let (a, s) = tokio::join!(a, s);
    both("Music library", a, s)
}

/// Cider's rows, then Spotify's; one that fails doesn't hide the other.
fn both(title: &str, cider: Result<Vec<FeedItem>>, spotify: Result<Vec<FeedItem>>) -> Result<Feed> {
    let (mut rows, mut wrong) = (Vec::new(), Vec::new());
    for (name, r) in [("Cider", cider), ("", spotify)] {
        match r {
            Ok(v) => rows.extend(v),
            Err(e) if name.is_empty() => wrong.push(crate::net::explain(&e)),
            Err(e) if e.downcast_ref::<reqwest::Error>().is_some_and(|e| e.is_connect()) => wrong.push(format!("{name} isn't open")),
            Err(e) => wrong.push(format!("{name}: {}", crate::net::explain(&e))),
        }
    }
    if rows.is_empty() && !wrong.is_empty() {
        bail!(wrong.join(" · "));
    }
    Ok(feed(title, wrong.join(" · "), rows))
}

// ---- search ----------------------------------------------------------------------

/// What was searched for, shown in place of the library for a while.
static SEARCH: Mutex<Option<(String, Instant)>> = Mutex::new(None);
const SHOWN_FOR: Duration = Duration::from_secs(3 * 60);

fn searching() -> Option<String> {
    SEARCH.lock().unwrap().as_ref().filter(|(_, at)| at.elapsed() < SHOWN_FOR).map(|(q, _)| q.clone())
}

fn spotify_found(v: &Value) -> Vec<FeedItem> {
    let of = |k: &str| v[k]["items"].as_array().cloned().unwrap_or_default();
    let one = |x: &Value, what: &str| Some(row(x["name"].as_str()?, x["artists"][0]["name"].as_str().unwrap_or("Spotify"), what, "green", Some(x["uri"].as_str()?.to_string())));
    let songs = of("tracks");
    songs.iter().filter_map(|x| one(x, "")).chain(of("albums").iter().filter_map(|x| one(x, "album"))).chain(of("playlists").iter().filter_map(|x| one(x, "playlist"))).collect()
}

async fn find(hub: &Hub, q: &str) -> Result<Feed> {
    let c = cfg(hub);
    // Letters, digits and escapes only: it goes into Apple's own path too.
    let term: String = reqwest::Url::parse_with_params("http://x", [("t", q)])?.query().and_then(|q| q.strip_prefix("t=")).unwrap_or("").into();
    let a = async {
        if c.cider.is_none() {
            return Ok(vec![]);
        }
        let store = apple(hub, "/v1/me/storefront").await?;
        let at = store["data"][0]["id"].as_str().or(store["data"]["data"][0]["id"].as_str()).unwrap_or("us").to_string();
        let v = apple(hub, &format!("/v1/catalog/{at}/search?types=songs,albums,playlists&limit=8&term={term}")).await?;
        let found = if v["results"].is_object() { &v["results"] } else { &v["data"]["results"] };
        Ok::<_, anyhow::Error>([("songs", ""), ("albums", "album"), ("playlists", "playlist")].iter().flat_map(|(k, what)| apple_rows(&found[*k], what)).collect())
    };
    let s = async {
        if c.spotify_refresh_token.is_empty() {
            return Ok(vec![]);
        }
        // (Spotify allows apps like this 10 of each at most.)
        Ok(spotify_found(&spotify(hub, Method::GET, &format!("/search?type=track,album,playlist&limit=8&q={term}"), None).await?.unwrap_or_default()))
    };
    let (a, s) = tokio::join!(a, s);
    let mut f = both(&format!("“{q}”"), a, s)?;
    if f.items.is_empty() && f.status.is_empty() {
        f.status = "Nothing found".into();
    }
    f.items.insert(0, row("Back to your library", "", "", "", Some("find:".into())));
    Ok(f)
}

fn device_rows(v: &Value) -> Vec<FeedItem> {
    v["devices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["is_restricted"].as_bool() != Some(true))
        .filter_map(|d| {
            let on = d["is_active"].as_bool() == Some(true);
            Some(row(d["name"].as_str()?, d["type"].as_str().unwrap_or("").to_lowercase(), if on { "playing here" } else { "" }, if on { "green" } else { "" }, Some(format!("device:{}", d["id"].as_str()?))))
        })
        .collect()
}

pub async fn devices(hub: Arc<Hub>) -> Result<Feed> {
    let rows = device_rows(&spotify(&hub, Method::GET, "/me/player/devices", None).await?.unwrap_or_default());
    Ok(feed("Play Spotify on", if rows.is_empty() { "Open Spotify on a device to see it here" } else { "" }, rows))
}

fn play_body(uri: &str) -> Value {
    if uri.starts_with("spotify:track:") { json!({ "uris": [uri] }) } else { json!({ "context_uri": uri }) }
}

pub async fn tap(hub: Arc<Hub>, tap: String) -> Result<()> {
    if let Some(q) = tap.strip_prefix("find:") {
        *SEARCH.lock().unwrap() = (!q.is_empty()).then(|| (q.to_string(), Instant::now()));
        if !q.is_empty() {
            tokio::spawn(async {
                tokio::time::sleep(SHOWN_FOR + Duration::from_secs(1)).await;
                if searching().is_none() && SEARCH.lock().unwrap().take().is_some() {
                    super::refresh("day:library");
                }
            });
        }
        return Ok(());
    }
    if let Some(id) = tap.strip_prefix("device:") {
        spotify(&hub, Method::PUT, "/me/player", Some(json!({ "device_ids": [id] }))).await?;
        return Ok(());
    }
    if let Some((kind, id)) = tap.strip_prefix("cider:").and_then(|t| t.split_once(':')) {
        cider_call(&hub, Method::POST, "/api/v1/playback/play-item", Some(json!({ "type": kind, "id": id }))).await.context("Cider didn't play it")?;
        return Ok(());
    }
    if tap.starts_with("spotify:") {
        // Premium can start a song from here; everyone can open it in the app.
        if spotify(&hub, Method::PUT, "/me/player/play", Some(play_body(&tap))).await.is_err() {
            mira_platform::launch::launch(&tap, &[]).context("Spotify didn't open")?;
        }
        return Ok(());
    }
    Err(anyhow!("bad tap"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotify_lists() {
        let v = json!({"items": [{"name": "Mix", "uri": "spotify:playlist:1", "items": {"total": 12}, "images": [{"url": "https://i/1"}]}, {"name": null}, null]});
        let r = spotify_playlists(&v);
        assert_eq!((r.len(), r[0].trailing.as_str()), (1, "12 songs"));
        let t = json!({"track": {"name": "S", "uri": "spotify:track:1", "artists": [{"name": "A"}], "album": {"images": []}}});
        let r = spotify_recent(&json!({"items": [t, t]}));
        assert_eq!((r.len(), r[0].sub.as_str()), (1, "A"));
        assert_eq!(play_body("spotify:track:1"), json!({"uris": ["spotify:track:1"]}));
        assert_eq!(play_body("spotify:album:1"), json!({"context_uri": "spotify:album:1"}));
    }

    #[test]
    fn apple_lists_with_and_without_the_wrapper() {
        let x = json!({"data": [{"id": "p.1", "type": "library-playlists", "attributes": {"name": "Gym", "artwork": {"url": "https://a/{w}x{h}.jpg"}}}]});
        for v in [x.clone(), json!({ "data": x })] {
            let r = apple_rows(&v, "playlist");
            assert_eq!(r[0].tap.as_deref(), Some("cider:library-playlists:p.1"));
        }
    }

    #[test]
    fn found() {
        let r = spotify_found(&json!({"tracks": {"items": [{"name": "S", "uri": "spotify:track:1", "artists": [{"name": "A"}]}]}, "playlists": {"items": [null, {"name": "P", "uri": "spotify:playlist:2"}]}}));
        assert_eq!(r.iter().map(|i| (i.title.as_str(), i.sub.as_str(), i.trailing.as_str())).collect::<Vec<_>>(), [("S", "A", ""), ("P", "Spotify", "playlist")]);
    }

    #[test]
    fn devices_that_can_be_used() {
        let v = json!({"devices": [{"id": "a", "name": "PC", "type": "Computer", "is_active": true}, {"id": null, "name": "TV"}, {"id": "c", "name": "Car", "is_restricted": true}]});
        let r = device_rows(&v);
        assert_eq!((r.len(), r[0].tap.as_deref(), r[0].accent.as_str()), (1, Some("device:a"), "green"));
    }

    #[test]
    fn refusals_say_what_to_do() {
        let r = |s, b| refusal(StatusCode::from_u16(s).unwrap(), b);
        assert!(r(403, r#"{"error":{"message":"Player command failed: Premium required","reason":"PREMIUM_REQUIRED"}}"#).contains("Premium"));
        assert!(r(403, r#"{"error":{"message":"Insufficient client scope"}}"#).contains("Reconnect"));
        assert_eq!(r(500, ""), "Spotify answered 500");
    }
}
