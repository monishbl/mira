//! Twitch and YouTube (E4).
//!
//! * Twitch chat: anonymous read-only IRC, no account needed.
//! * Twitch live status/viewers: Helix API with your own (free) app's client
//!   id + secret.
//! * YouTube: channels' public RSS feeds for new uploads (no key); with a
//!   free Data API key also live status and viewer counts.

use crate::hub::Hub;
use anyhow::{Context, Result, bail};
use mira_proto::{Feed, FeedItem};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tracing::{info, warn};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct TwitchCfg {
    /// Channels to watch (logins, e.g. "shroud").
    #[serde(default)]
    pub channels: Vec<String>,
    /// Channel whose chat is shown ("twitch:chat" feed). Empty = first channel.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub chat: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_secret: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct YoutubeCfg {
    /// Channel ids ("UC…").
    #[serde(default)]
    pub channels: Vec<String>,
    /// Optional Data API key for live status.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_key: String,
}

fn compact(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1000..=999_999 => format!("{:.1}k", n as f64 / 1000.0).replace(".0k", "k"),
        _ => format!("{:.1}M", n as f64 / 1e6).replace(".0M", "M"),
    }
}

// ---- Twitch chat (anonymous IRC) ------------------------------------------------

/// Parses a tagged PRIVMSG into (display name, text).
pub fn parse_privmsg(line: &str) -> Option<(String, String)> {
    let (tags, rest) = match line.strip_prefix('@') {
        Some(l) => l.split_once(' ')?,
        None => ("", line),
    };
    let rest = rest.strip_prefix(':')?;
    let (prefix, rest) = rest.split_once(' ')?;
    let rest = rest.strip_prefix("PRIVMSG ")?;
    let (_, text) = rest.split_once(" :")?;
    let nick = prefix.split('!').next()?.to_string();
    let display = tags
        .split(';')
        .find_map(|t| t.strip_prefix("display-name="))
        .filter(|d| !d.is_empty())
        .map(String::from)
        .unwrap_or(nick);
    Some((display, text.trim_end().to_string()))
}

const TWITCH_IRC: &str = "irc.chat.twitch.tv";

async fn chat_session(hub: &Hub, channel: &str, log: &mut VecDeque<FeedItem>) -> Result<()> {
    let s = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::net::TcpStream::connect((TWITCH_IRC, 6667)),
    )
    .await??;
    let (r, mut w) = s.into_split();
    let nick = format!("justinfan{}", 10000 + rand::random::<u16>() as u32 % 80000);
    w.write_all(
        format!("CAP REQ :twitch.tv/tags\r\nPASS SCHMOOPIIE\r\nNICK {nick}\r\nJOIN #{channel}\r\n")
            .as_bytes(),
    )
    .await?;
    info!(%channel, "Twitch chat joined");
    hub.set_feed(
        "twitch:chat",
        Feed {
            title: format!("#{channel} chat"),
            status: "live chat".into(),
            items: vec![],
        },
    );
    let mut lines = BufReader::new(r).lines();
    loop {
        let Some(line) =
            tokio::time::timeout(Duration::from_secs(360), lines.next_line()).await??
        else {
            bail!("chat closed");
        };
        if let Some(p) = line.strip_prefix("PING") {
            w.write_all(format!("PONG{p}\r\n").as_bytes()).await?;
            continue;
        }
        if let Some((who, text)) = parse_privmsg(&line) {
            log.push_front(FeedItem {
                title: text,
                sub: who,
                trailing: String::new(),
                accent: "purple".into(),
                tap: None,
                image: None,
            });
            log.truncate(40);
            hub.set_feed(
                "twitch:chat",
                Feed {
                    title: format!("#{channel} chat"),
                    status: "live chat".into(),
                    items: log.iter().cloned().collect(),
                },
            );
        }
        // Changed settings end this session (checked by the caller).
        if hub
            .config
            .borrow()
            .integrations
            .twitch
            .as_ref()
            .map(chat_channel)
            .as_deref()
            != Some(channel)
        {
            return Ok(());
        }
    }
}

fn chat_channel(c: &TwitchCfg) -> String {
    let ch = if c.chat.is_empty() {
        c.channels.first().cloned().unwrap_or_default()
    } else {
        c.chat.clone()
    };
    ch.trim().trim_start_matches('#').to_lowercase()
}

fn spawn_chat(hub: Arc<Hub>) {
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        loop {
            let ch = hub
                .config
                .borrow()
                .integrations
                .twitch
                .as_ref()
                .map(chat_channel)
                .unwrap_or_default();
            if ch.is_empty() {
                hub.feeds
                    .send_if_modified(|m| m.remove("twitch:chat").is_some());
                let _ = cfg_rx.changed().await;
                continue;
            }
            // Chat is a raw TCP link to Twitch, outside the HTTP guard. The
            // config is read too: the guard follows it a moment later, and
            // the cut below fires on the config.
            if hub.offline() || hub.config.borrow().offline {
                hub.set_feed_offline("twitch:chat", &format!("#{ch} chat"), false);
                let _ = cfg_rx.changed().await;
                continue;
            }
            let mut log = VecDeque::new();
            hub.set_feed(
                "twitch:chat",
                Feed {
                    title: format!("#{ch} chat"),
                    status: "connecting…".into(),
                    items: vec![],
                },
            );
            // An open session only notices a channel change on its next
            // line, so Offline turning on has to cut it from outside.
            let r = tokio::select! {
                r = chat_session(&hub, &ch, &mut log) => r,
                _ = crate::net::offline_cut(hub.config.subscribe(), TWITCH_IRC) => {
                    info!("offline: Twitch chat closed");
                    continue;
                }
            };
            if let Err(e) = r {
                warn!("Twitch chat: {e:#}");
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        }
    });
}

// ---- Twitch live status (Helix) --------------------------------------------------

async fn twitch_token(
    hub: &Hub,
    c: &TwitchCfg,
    cache: &mut Option<(String, Instant)>,
) -> Result<String> {
    if let Some((t, until)) = cache
        && Instant::now() < *until
    {
        return Ok(t.clone());
    }
    let v: Value = hub
        .http
        .post("https://id.twitch.tv/oauth2/token")
        .form(&[
            ("client_id", c.client_id.as_str()),
            ("client_secret", c.client_secret.as_str()),
            ("grant_type", "client_credentials"),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let t = v["access_token"].as_str().context("no token")?.to_string();
    *cache = Some((
        t.clone(),
        Instant::now()
            + Duration::from_secs(v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(300)),
    ));
    Ok(t)
}

pub fn twitch_feed(channels: &[String], live: &Value) -> Feed {
    let streams = live["data"].as_array().cloned().unwrap_or_default();
    let mut items: Vec<FeedItem> = Vec::new();
    for ch in channels {
        let login = ch.trim().to_lowercase();
        let s = streams
            .iter()
            .find(|s| s["user_login"].as_str() == Some(&login));
        items.push(match s {
            Some(s) => FeedItem {
                title: s["user_name"].as_str().unwrap_or(&login).into(),
                sub: format!(
                    "{} · {}",
                    s["game_name"].as_str().unwrap_or(""),
                    s["title"].as_str().unwrap_or("")
                ),
                trailing: format!(
                    "LIVE · {}",
                    compact(s["viewer_count"].as_u64().unwrap_or(0))
                ),
                accent: "red".into(),
                tap: Some(format!("open:https://twitch.tv/{login}")),
                image: None,
            },
            None => FeedItem {
                title: login.clone(),
                sub: "offline".into(),
                trailing: String::new(),
                accent: String::new(),
                tap: Some(format!("open:https://twitch.tv/{login}")),
                image: None,
            },
        });
    }
    items.sort_by_key(|i| i.accent != "red");
    let n = items.iter().filter(|i| i.accent == "red").count();
    Feed {
        title: "Twitch".into(),
        status: format!("{n} live"),
        items,
    }
}

// ---- YouTube ---------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Upload {
    pub id: String,
    pub title: String,
    pub channel: String,
    pub published: String,
}

fn tag<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let start = s.find(&open)? + open.len();
    let end = s[start..].find(&format!("</{name}>"))? + start;
    Some(&s[start..end])
}

fn xml_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

pub fn parse_rss(xml: &str) -> Vec<Upload> {
    xml.split("<entry>")
        .skip(1)
        .filter_map(|e| {
            Some(Upload {
                id: tag(e, "yt:videoId")?.to_string(),
                title: xml_unescape(tag(e, "title")?),
                channel: xml_unescape(tag(tag(e, "author")?, "name")?),
                published: tag(e, "published")?.to_string(),
            })
        })
        .collect()
}

fn ago(rfc3339: &str) -> String {
    let Ok(t) = chrono::DateTime::parse_from_rfc3339(rfc3339) else {
        return String::new();
    };
    let m = (chrono::Utc::now() - t.with_timezone(&chrono::Utc))
        .num_minutes()
        .max(0);
    match m {
        0..=59 => format!("{m}m"),
        60..=1439 => format!("{}h", m / 60),
        _ => format!("{}d", m / 1440),
    }
}

/// `live`: video id → concurrent viewers (Some(0) = live, count hidden).
pub fn youtube_feed(
    mut uploads: Vec<Upload>,
    live: &std::collections::HashMap<String, u64>,
) -> Feed {
    uploads.sort_by(|a, b| b.published.cmp(&a.published));
    let mut items: Vec<FeedItem> = uploads
        .iter()
        .take(25)
        .map(|u| {
            let viewers = live.get(&u.id);
            FeedItem {
                title: u.title.clone(),
                sub: u.channel.clone(),
                trailing: match viewers {
                    Some(0) => "LIVE".into(),
                    Some(n) => format!("LIVE · {}", compact(*n)),
                    None => ago(&u.published),
                },
                accent: if viewers.is_some() {
                    "red".into()
                } else {
                    String::new()
                },
                tap: Some(format!("open:https://www.youtube.com/watch?v={}", u.id)),
                image: Some(format!("https://i.ytimg.com/vi/{}/mqdefault.jpg", u.id)),
            }
        })
        .collect();
    items.sort_by_key(|i| i.accent != "red");
    let n = live.len();
    Feed {
        title: "YouTube".into(),
        status: if n > 0 {
            format!("{n} live")
        } else {
            "latest uploads".into()
        },
        items,
    }
}

async fn youtube_poll(hub: &Hub, c: &YoutubeCfg) -> Result<Feed> {
    let mut uploads = Vec::new();
    for ch in &c.channels {
        let url = format!(
            "https://www.youtube.com/feeds/videos.xml?channel_id={}",
            ch.trim()
        );
        match hub
            .http
            .get(&url)
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .and_then(|r| r.error_for_status())
        {
            Ok(r) => uploads.extend(parse_rss(&r.text().await?).into_iter().take(5)),
            Err(e) => warn!("YouTube {ch}: {e}"),
        }
    }
    let mut live = std::collections::HashMap::new();
    if !c.api_key.is_empty() && !uploads.is_empty() {
        let ids: Vec<&str> = uploads.iter().map(|u| u.id.as_str()).take(50).collect();
        let v: Value = hub
            .http
            .get("https://www.googleapis.com/youtube/v3/videos")
            .query(&[
                ("part", "snippet,liveStreamingDetails"),
                ("id", &ids.join(",")),
                ("key", &c.api_key),
            ])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        for it in v["items"].as_array().cloned().unwrap_or_default() {
            if it["snippet"]["liveBroadcastContent"].as_str() == Some("live") {
                let n = it["liveStreamingDetails"]["concurrentViewers"]
                    .as_str()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                live.insert(it["id"].as_str().unwrap_or("").to_string(), n);
            }
        }
    }
    Ok(youtube_feed(uploads, &live))
}

pub fn spawn(hub: Arc<Hub>) {
    spawn_chat(hub.clone());
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        let mut token: Option<(String, Instant)> = None;
        let mut yt_at: Option<Instant> = None;
        let mut was_live: std::collections::HashSet<String> = Default::default();
        loop {
            let (tw, yt) = {
                let c = hub.config.borrow();
                (
                    c.integrations.twitch.clone(),
                    c.integrations.youtube.clone(),
                )
            };
            let offline = hub.offline();
            match tw.filter(|t| !t.channels.is_empty()) {
                Some(_) if offline => hub.set_feed_offline("twitch", "Twitch", false),
                Some(t) if !t.client_id.is_empty() && !t.client_secret.is_empty() => {
                    let res: Result<Value> = async {
                        let tok = twitch_token(&hub, &t, &mut token).await?;
                        let q: Vec<(&str, String)> = t
                            .channels
                            .iter()
                            .map(|c| ("user_login", c.trim().to_lowercase()))
                            .collect();
                        Ok(hub
                            .http
                            .get("https://api.twitch.tv/helix/streams")
                            .query(&q)
                            .bearer_auth(tok)
                            .header("Client-Id", &t.client_id)
                            .send()
                            .await?
                            .error_for_status()?
                            .json()
                            .await?)
                    }
                    .await;
                    match res {
                        Ok(v) => {
                            let feed = twitch_feed(&t.channels, &v);
                            for i in feed.items.iter().filter(|i| i.accent == "red") {
                                if was_live.insert(i.title.to_lowercase()) {
                                    hub.toast(format!("{} is live on Twitch", i.title));
                                }
                            }
                            was_live.retain(|n| {
                                feed.items
                                    .iter()
                                    .any(|i| i.accent == "red" && i.title.to_lowercase() == *n)
                            });
                            hub.set_feed("twitch", feed);
                        }
                        Err(e) => {
                            token = None;
                            hub.set_feed(
                                "twitch",
                                Feed {
                                    title: "Twitch".into(),
                                    status: format!("{e:#}"),
                                    items: vec![],
                                },
                            );
                        }
                    }
                }
                Some(t) => hub.set_feed(
                    "twitch",
                    Feed {
                        title: "Twitch".into(),
                        status: "add a client id + secret for live status".into(),
                        items: t
                            .channels
                            .iter()
                            .map(|c| FeedItem {
                                title: c.clone(),
                                tap: Some(format!("open:https://twitch.tv/{}", c.trim())),
                                ..Default::default()
                            })
                            .collect(),
                    },
                ),
                None => {
                    hub.feeds.send_if_modified(|m| m.remove("twitch").is_some());
                }
            }
            match yt.filter(|y| !y.channels.is_empty()) {
                Some(_) if offline => {
                    hub.set_feed_offline("youtube", "YouTube", false);
                    yt_at = None;
                }
                Some(y) => {
                    // RSS every 5 min; the API key's quota allows that comfortably.
                    if yt_at.is_none_or(|t| t.elapsed() > Duration::from_secs(300)) {
                        yt_at = Some(Instant::now());
                        match youtube_poll(&hub, &y).await {
                            Ok(f) => hub.set_feed("youtube", f),
                            Err(e) => hub.set_feed(
                                "youtube",
                                Feed {
                                    title: "YouTube".into(),
                                    status: format!("{e:#}"),
                                    items: vec![],
                                },
                            ),
                        }
                    }
                }
                None => {
                    hub.feeds
                        .send_if_modified(|m| m.remove("youtube").is_some());
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                Ok(()) = cfg_rx.changed() => { yt_at = None; }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn irc() {
        let l = "@badge-info=;color=#FF0000;display-name=CoolGuy;emotes= :coolguy!coolguy@coolguy.tmi.twitch.tv PRIVMSG #chan :hello there :)\r";
        assert_eq!(
            parse_privmsg(l),
            Some(("CoolGuy".into(), "hello there :)".into()))
        );
        assert_eq!(
            parse_privmsg(":tmi.twitch.tv 001 justinfan1 :Welcome"),
            None
        );
    }

    #[test]
    fn twitch_live_first() {
        let v = json!({"data": [{"user_login": "b", "user_name": "B", "game_name": "Chess", "title": "gm", "viewer_count": 12345}]});
        let f = twitch_feed(&["a".into(), "B".into()], &v);
        assert_eq!(f.items[0].title, "B");
        assert_eq!(f.items[0].trailing, "LIVE · 12.3k");
        assert_eq!(f.status, "1 live");
    }

    #[test]
    fn rss() {
        let xml = r#"<feed><entry><yt:videoId>abc</yt:videoId><title>Tom &amp; Jerry</title><author><name>Chan</name></author><published>2026-11-27T10:00:00+00:00</published></entry>
            <entry><yt:videoId>def</yt:videoId><title>Live now</title><author><name>Chan</name></author><published>2026-11-27T12:00:00+00:00</published></entry></feed>"#;
        let ups = parse_rss(xml);
        assert_eq!(ups[0].title, "Tom & Jerry");
        let f = youtube_feed(ups, &[("abc".to_string(), 1500u64)].into());
        assert_eq!(
            (f.items[0].title.as_str(), f.items[0].trailing.as_str()),
            ("Tom & Jerry", "LIVE · 1.5k")
        );
        assert_eq!(
            f.items[1].tap.as_deref(),
            Some("open:https://www.youtube.com/watch?v=def")
        );
    }
}
