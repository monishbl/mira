//! Audiobooks and podcasts under way on an Audiobookshelf server. A tap
//! opens one in its web player.

use super::{feed, json, row, span};
use crate::hub::Hub;
use anyhow::{Context, Result, anyhow};
use mira_proto::{Feed, FeedItem};
use serde_json::Value;
use std::sync::Arc;

fn rows(items: &Value, me: &Value, base: &str) -> Vec<FeedItem> {
    let progress = me["mediaProgress"].as_array().cloned().unwrap_or_default();
    let one = |i: &Value| {
        let id = i["id"].as_str()?;
        let m = &i["media"]["metadata"];
        let episode = &i["recentEpisode"];
        let title = episode["title"].as_str().or(m["title"].as_str())?;
        let by = if episode.is_object() { m["title"].as_str() } else { m["authorName"].as_str() }.unwrap_or("");
        let p = progress.iter().find(|p| p["libraryItemId"] == id && (episode["id"].is_null() || p["episodeId"] == episode["id"]));
        let left = p.and_then(|p| Some(p["duration"].as_f64()? - p["currentTime"].as_f64()?)).filter(|s| *s > 0.0);
        Some(row(title, by, left.map(|s| format!("{} left", span((s as i64).max(60)))).unwrap_or_default(), "orange", Some(format!("open:{base}/item/{id}"))))
    };
    items["libraryItems"].as_array().into_iter().flatten().filter_map(one).take(25).collect()
}

pub async fn listening(hub: Arc<Hub>) -> Result<Feed> {
    let c = super::cfg(&hub).audiobookshelf.context("Audiobookshelf isn't set up")?;
    let base = c.base("http://127.0.0.1:13378");
    let ask = |p: &str| json(hub.http.get(format!("{base}{p}")).bearer_auth(c.token.trim()));
    let (items, me) = tokio::try_join!(ask("/api/me/items-in-progress"), ask("/api/me")).map_err(|e| match e.downcast_ref::<reqwest::Error>() {
        Some(r) if r.is_connect() => anyhow!("Audiobookshelf isn't answering"),
        Some(r) if r.status().is_some_and(|s| s == 401) => anyhow!("Audiobookshelf refused the key (admin panel → Apps & services)"),
        _ => e,
    })?;
    let v = rows(&items, &me, &base);
    Ok(feed("Audiobooks", if v.is_empty() { "Nothing under way" } else { "" }, v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_book_and_an_episode() {
        let items = json!({"libraryItems": [
            {"id": "b", "media": {"metadata": {"title": "Book", "authorName": "Ana"}}},
            {"id": "p", "media": {"metadata": {"title": "Show"}}, "recentEpisode": {"id": "e", "title": "Pilot"}}]});
        let me = json!({"mediaProgress": [{"libraryItemId": "b", "episodeId": null, "duration": 7230.0, "currentTime": 30.0}, {"libraryItemId": "p", "episodeId": "e", "duration": 600, "currentTime": 570}]});
        let r = rows(&items, &me, "http://h");
        assert_eq!((r[0].sub.as_str(), r[0].trailing.as_str(), r[0].tap.as_deref()), ("Ana", "2 h left", Some("open:http://h/item/b")));
        assert_eq!((r[1].title.as_str(), r[1].sub.as_str(), r[1].trailing.as_str()), ("Pilot", "Show", "1 min left"));
    }
}
