//! News sites and podcasts by their RSS or Atom feeds. A site is asked only
//! whether something changed (ETag / Last-Modified) once it was read.

use super::{cfg, row, span};
use crate::hub::Hub;
use anyhow::{Result, bail};
use chrono::{DateTime, Utc};
use mira_proto::Feed;
use quick_xml::events::Event;
use reqwest::StatusCode;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

/// Far bigger than the newest entries of any feed.
const MOST_BYTES: usize = 4 << 20;

#[derive(Debug, Clone, PartialEq, Default)]
struct Entry {
    title: String,
    link: String,
    /// Seconds since 1970 (0: it doesn't say).
    at: i64,
    /// Podcasts: "1:02:03" or seconds.
    length: String,
}

fn when(s: &str) -> i64 {
    let s = s.trim();
    DateTime::parse_from_rfc2822(s).or_else(|_| DateTime::parse_from_rfc3339(s)).map_or(0, |d| d.timestamp())
}

/// Text with leftover HTML taken out.
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in s.chars() {
        match c {
            '<' => inside = true,
            '>' if inside => inside = false,
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// (the site's name, its first `most` entries)
fn parse(xml: &str, most: usize) -> (String, Vec<Entry>) {
    let mut r = quick_xml::Reader::from_str(xml);
    r.config_mut().check_end_names = false;
    let (mut site, mut v, mut now) = (String::new(), Vec::new(), None::<Entry>);
    let (mut path, mut text): (Vec<String>, String) = (Vec::new(), String::new());
    let attr = |e: &quick_xml::events::BytesStart, k: &str| e.attributes().flatten().find(|a| a.key.as_ref() == k.as_bytes()).and_then(|a| String::from_utf8(a.value.to_vec()).ok()).map(|s| s.replace("&amp;", "&"));
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if e.name().as_ref() == b"link" && attr(&e, "href").is_some() => {
                // Atom; rel="alternate" (or none) is the page itself.
                if let Some(n) = &mut now
                    && attr(&e, "rel").is_none_or(|r| r == "alternate")
                {
                    n.link = attr(&e, "href").unwrap_or_default();
                }
                text.clear();
            }
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                if name == "item" || name == "entry" {
                    now = Some(Entry::default());
                }
                path.push(name);
                text.clear();
            }
            Ok(Event::Text(t)) => text.push_str(&t.decode().unwrap_or_default()),
            Ok(Event::CData(t)) => text.push_str(&String::from_utf8_lossy(&t)),
            Ok(Event::GeneralRef(g)) => {
                let name = String::from_utf8_lossy(&g).into_owned();
                match g.resolve_char_ref() {
                    Ok(Some(c)) => text.push(c),
                    _ => text.push_str(quick_xml::escape::resolve_predefined_entity(&name).unwrap_or(" ")),
                }
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                while path.pop().is_some_and(|p| p != name) {}
                let t = std::mem::take(&mut text);
                match (&mut now, name.as_str()) {
                    (Some(_), "item" | "entry") => {
                        v.extend(now.take().filter(|n| !n.title.is_empty()));
                        if v.len() >= most {
                            break;
                        }
                    }
                    (Some(n), "title") if n.title.is_empty() => n.title = plain(&t),
                    (Some(n), "link") if !t.trim().is_empty() => n.link = t.trim().into(),
                    (Some(n), "pubDate" | "published" | "dc:date") => n.at = when(&t),
                    (Some(n), "updated") if n.at == 0 => n.at = when(&t),
                    (Some(n), "itunes:duration") => n.length = t.trim().into(),
                    (None, "title") if site.is_empty() => site = plain(&t),
                    _ => {}
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    (site, v)
}

#[derive(Clone, Default)]
struct Kept {
    etag: Option<String>,
    modified: Option<String>,
    site: String,
    entries: Vec<Entry>,
}

static KEPT: LazyLock<Mutex<HashMap<String, Kept>>> = LazyLock::new(Default::default);

async fn read(hub: &Hub, url: &str, most: usize) -> Result<Kept> {
    let old = KEPT.lock().unwrap().get(url).cloned().unwrap_or_default();
    let mut r = hub.http.get(url).timeout(Duration::from_secs(20)).header("User-Agent", "Mira");
    if let Some(t) = &old.etag {
        r = r.header("If-None-Match", t);
    }
    if let Some(t) = &old.modified {
        r = r.header("If-Modified-Since", t);
    }
    let mut r = r.send().await?;
    if r.status() == StatusCode::NOT_MODIFIED {
        return Ok(old);
    }
    r = r.error_for_status()?;
    let h = |k: &str| r.headers().get(k).and_then(|v| v.to_str().ok()).map(String::from);
    let (etag, modified) = (h("etag"), h("last-modified"));
    let mut body = Vec::new();
    // Newest first in every feed: the rest of a long one isn't downloaded.
    let mut seen = 0;
    while let Some(c) = r.chunk().await? {
        let had = body.len();
        body.extend_from_slice(&c);
        // From a little before: a chunk may cut an end tag in two.
        seen += ["</item>", "</entry>"].iter().map(|end| memchr::memmem::find_iter(&body[had.saturating_sub(end.len() - 1)..], end).count()).sum::<usize>();
        if seen >= most {
            break;
        }
        if body.len() > MOST_BYTES {
            bail!("too big for a feed");
        }
    }
    let (site, entries) = tokio::task::spawn_blocking(move || parse(&String::from_utf8_lossy(&body), most)).await?;
    if entries.is_empty() && site.is_empty() {
        bail!("not an RSS feed");
    }
    let k = Kept { etag, modified, site, entries };
    KEPT.lock().unwrap().insert(url.into(), k.clone());
    Ok(k)
}

async fn all(hub: &Hub, title: &str, urls: Vec<String>, most: usize) -> Result<Feed> {
    KEPT.lock().unwrap().retain(|u, _| cfg(hub).news.contains(u) || cfg(hub).podcasts.contains(u));
    let got = futures::future::join_all(urls.iter().take(20).map(|u| read(hub, u, most))).await;
    let bad = got.iter().filter(|r| r.is_err()).count();
    if let (true, Some(Err(e))) = (bad == got.len(), got.first()) {
        bail!("{}", crate::net::hide_urls(&format!("{e:#}")));
    }
    let now = Utc::now().timestamp();
    let mut v: Vec<(&str, &Entry)> = got.iter().flatten().flat_map(|k| k.entries.iter().map(|e| (k.site.as_str(), e))).collect();
    v.sort_by_key(|(_, e)| -e.at);
    let rows = v.iter().take(40).map(|(site, e)| {
        let sub = if e.length.is_empty() { site.to_string() } else { format!("{site} · {}", length(&e.length)) };
        let tap = (e.link.starts_with("https://") || e.link.starts_with("http://")).then(|| format!("open:{}", e.link));
        row(&e.title, sub, if e.at > 0 { span(now - e.at) } else { String::new() }, "", tap)
    });
    Ok(super::feed(title, if bad > 0 { format!("{bad} not reachable") } else { String::new() }, rows.collect()))
}

/// "3723" or "1:02:03" → "62 min"
fn length(s: &str) -> String {
    let secs = s.split(':').try_fold(0u64, |a, p| p.trim().parse::<u64>().ok().map(|n| a * 60 + n));
    secs.map_or(s.to_string(), |s| format!("{} min", (s / 60).max(1)))
}

pub async fn headlines(hub: Arc<Hub>) -> Result<Feed> {
    let urls = cfg(&hub).news;
    all(&hub, "News", urls, 20).await
}

pub async fn podcasts(hub: Arc<Hub>) -> Result<Feed> {
    let urls = cfg(&hub).podcasts;
    all(&hub, "Podcasts", urls, 5).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rss_atom_and_podcasts() {
        let rss = r#"<?xml version="1.0"?><rss><channel><title>The Site</title><image><title>logo</title></image>
            <item><title><![CDATA[Fish & <b>chips</b>]]></title><link>https://a/1?x=1&amp;y=2</link><pubDate>Fri, 25 Dec 2026 10:00:00 +0530</pubDate><itunes:duration>1:02:03</itunes:duration></item>
            <item><title>Tom &amp; Jerry&#39;s</title><link>https://a/2</link></item></channel></rss>"#;
        let (site, v) = parse(rss, 9);
        assert_eq!((site.as_str(), v.len()), ("The Site", 2));
        assert_eq!((v[0].title.as_str(), v[0].link.as_str(), v[0].at), ("Fish & chips", "https://a/1?x=1&y=2", 1798173000));
        assert_eq!((v[1].title.as_str(), length(&v[0].length).as_str(), length("90").as_str()), ("Tom & Jerry's", "62 min", "1 min"));
        let atom = r#"<feed><title>Blog</title><link href="https://b/"/><entry><title type="html">One</title><link rel="self" href="https://b/self"/><link rel="alternate" href="https://b/1"/><updated>2026-12-25T00:00:00Z</updated></entry></feed>"#;
        let (site, v) = parse(atom, 9);
        assert_eq!((site.as_str(), v[0].title.as_str(), v[0].link.as_str(), v[0].at), ("Blog", "One", "https://b/1", 1798156800));
        assert_eq!(parse(rss, 1).1.len(), 1);
        assert!(parse("<html>not a feed", 9).1.is_empty());
    }
}
