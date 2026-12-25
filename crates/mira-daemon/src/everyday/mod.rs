//! Everyday apps and services as lists on the phone (`day:<what>`): what to
//! watch next, games, projects, news, prices, scores, tasks.
//!
//! Each list costs nothing until it's on a screen and a phone is there: no
//! requests, no files read. What was fetched is kept for its own time, so a
//! phone that comes and goes doesn't ask the service again.

pub mod accounts;
pub mod admin;
pub mod books;
pub mod editors;
pub mod events;
pub mod files;
pub mod github;
pub mod habits;
pub mod home;
mod imap;
pub mod library;
pub mod mail;
pub mod markets;
pub mod messages;
pub mod news;
pub mod player;
pub mod plex;
pub mod slack;
pub mod sports;
pub mod steam;
pub mod streams;
pub mod stremio;
pub mod tasks;
pub mod torrents;

use crate::config::Integrations;
use crate::hub::{Hub, placed};
use anyhow::{Result, anyhow, bail};
use futures::future::BoxFuture;
use mira_proto::{Feed, FeedItem};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct EverydayCfg {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stremio: Option<stremio::StremioCfg>,
    /// News sites: addresses of their RSS or Atom feeds.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub news: Vec<String>,
    /// Podcasts: addresses of their RSS feeds.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub podcasts: Vec<String>,
    /// Yahoo Finance symbols: "AAPL", "RELIANCE.NS", "BTC-USD".
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub markets: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sports: Option<sports::SportsCfg>,
    /// Todoist personal token.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub todoist: String,
    /// Signed in with Microsoft or Google (their tokens: accounts.json).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<accounts::Account>,
    /// Your own registrations with them, by service.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub clients: BTreeMap<String, accounts::Client>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mailboxes: Vec<mail::Mailbox>,
    /// Folders of notes besides Obsidian's own vaults.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub habits: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qbittorrent: Option<torrents::Login>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transmission: Option<torrents::Login>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub twitch: Option<streams::TwitchUser>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plex: Option<plex::PlexCfg>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audiobookshelf: Option<plex::PlexCfg>,
    /// Slack user token of your own app.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub slack: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home: Option<home::HomeCfg>,
    #[serde(skip_serializing_if = "is_default")]
    pub player: player::PlayerCfg,
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

impl EverydayCfg {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// One list: how often it's looked at while watched, where its rows come
/// from and what a tap on one does.
pub struct List {
    pub id: &'static str,
    pub name: &'static str,
    pub group: &'static str,
    /// Rows of the phone's grid it starts with (4 wide).
    pub h: u8,
    pub every: Duration,
    /// Set up, or there without setting up?
    pub ready: fn(&Integrations) -> bool,
    pub fetch: fn(Arc<Hub>) -> BoxFuture<'static, Result<Feed>>,
    pub tap: fn(Arc<Hub>, String) -> BoxFuture<'static, Result<()>>,
}

const MIN: u64 = 60;

static LISTS: &[List] = &[
    List { id: "day:stremio", name: "Stremio: continue watching", group: "Media", h: 4, every: Duration::from_secs(2 * MIN), ready: |c| c.everyday.stremio.is_some(), fetch: |h| Box::pin(stremio::watching(h)), tap: |h, t| Box::pin(stremio::tap(h, t)) },
    List { id: "day:episodes", name: "Stremio: new episodes", group: "Media", h: 4, every: Duration::from_secs(180 * MIN), ready: |c| c.everyday.stremio.is_some(), fetch: |h| Box::pin(stremio::episodes(h)), tap: |h, t| Box::pin(stremio::tap(h, t)) },
    List { id: "day:steam", name: "Steam games", group: "Games", h: 4, every: Duration::from_secs(20), ready: |_| steam::here(), fetch: |_| Box::pin(steam::games()), tap: |h, t| Box::pin(steam::tap(h, t)) },
    List { id: "day:editor", name: "Editor projects", group: "Dev", h: 4, every: Duration::from_secs(30), ready: |_| true, fetch: |h| Box::pin(editors::recent(h)), tap: |h, t| Box::pin(editors::tap(h, t)) },
    List { id: "day:news", name: "News", group: "Info", h: 4, every: Duration::from_secs(15 * MIN), ready: |c| !c.everyday.news.is_empty(), fetch: |h| Box::pin(news::headlines(h)), tap: |_, _| Box::pin(nothing()) },
    List { id: "day:podcasts", name: "Podcasts", group: "Media", h: 4, every: Duration::from_secs(60 * MIN), ready: |c| !c.everyday.podcasts.is_empty(), fetch: |h| Box::pin(news::podcasts(h)), tap: |_, _| Box::pin(nothing()) },
    List { id: "day:markets", name: "Stocks & crypto", group: "Info", h: 3, every: Duration::from_secs(2 * MIN), ready: |c| !c.everyday.markets.is_empty(), fetch: |h| Box::pin(markets::prices(h)), tap: |_, _| Box::pin(nothing()) },
    List { id: "day:sports", name: "Sports scores", group: "Info", h: 4, every: Duration::from_secs(MIN), ready: |c| c.everyday.sports.is_some(), fetch: |h| Box::pin(sports::scores(h)), tap: |_, _| Box::pin(nothing()) },
    List { id: "day:tasks", name: "Tasks", group: "Info", h: 4, every: Duration::from_secs(2 * MIN), ready: |c| !c.everyday.todoist.is_empty() || !c.everyday.accounts.is_empty(), fetch: |h| Box::pin(tasks::today(h)), tap: |h, t| Box::pin(tasks::tap(h, t)) },
    List { id: "day:mail", name: "Mail", group: "Info", h: 4, every: Duration::from_secs(3 * MIN), ready: |c| !c.everyday.mailboxes.is_empty() || !c.everyday.accounts.is_empty(), fetch: |h| Box::pin(mail::unread(h)), tap: |h, t| Box::pin(mail::tap(h, t)) },
    List { id: "day:plex", name: "Plex", group: "Media", h: 4, every: Duration::from_secs(MIN), ready: |c| c.everyday.plex.is_some(), fetch: |h| Box::pin(plex::watching(h)), tap: |_, _| Box::pin(nothing()) },
    // (A new message shows at once; this is only for "5 min" to move on.)
    List { id: "day:messages", name: "Messages", group: "Info", h: 4, every: Duration::from_secs(MIN), ready: |c| c.notifications != Some(false), fetch: |h| Box::pin(messages::latest(h)), tap: |h, t| Box::pin(messages::tap(h, t)) },
    List { id: "day:notes", name: "Notes", group: "Info", h: 4, every: Duration::from_secs(2 * MIN), ready: |c| files::has_notes(&c.everyday.notes), fetch: |h| Box::pin(files::notes(h)), tap: |h, t| Box::pin(files::tap(h, t)) },
    List { id: "day:files", name: "Recent downloads", group: "System", h: 4, every: Duration::from_secs(10), ready: |_| true, fetch: |_| Box::pin(files::downloads()), tap: |h, t| Box::pin(files::tap(h, t)) },
    List { id: "day:torrents", name: "Torrents", group: "System", h: 4, every: Duration::from_secs(5), ready: |c| c.everyday.qbittorrent.is_some() || c.everyday.transmission.is_some(), fetch: |h| Box::pin(torrents::list(h)), tap: |h, t| Box::pin(torrents::tap(h, t)) },
    List { id: "day:habits", name: "Habits", group: "Info", h: 3, every: Duration::from_secs(5 * MIN), ready: |c| !c.everyday.habits.is_empty(), fetch: |h| Box::pin(habits::today(h)), tap: |h, t| Box::pin(habits::tap(h, t)) },
    List { id: "day:github", name: "GitHub: to do", group: "Dev", h: 4, every: Duration::from_secs(2 * MIN), ready: |c| c.github.is_some(), fetch: |h| Box::pin(github::todo(h)), tap: |h, t| Box::pin(github::tap(h, t)) },
    List { id: "day:player", name: "Video player", group: "Media", h: 4, every: Duration::from_secs(5), ready: |c| !is_default(&c.everyday.player), fetch: |h| Box::pin(player::now(h)), tap: |h, t| Box::pin(player::tap(h, t)) },
    List { id: "day:books", name: "Audiobooks", group: "Media", h: 4, every: Duration::from_secs(2 * MIN), ready: |c| c.everyday.audiobookshelf.is_some(), fetch: |h| Box::pin(books::listening(h)), tap: |_, _| Box::pin(nothing()) },
    List { id: "day:slack", name: "Slack", group: "Info", h: 4, every: Duration::from_secs(MIN), ready: |c| !c.everyday.slack.is_empty(), fetch: |h| Box::pin(slack::slack(h)), tap: |h, t| Box::pin(slack::tap(h, t)) },
    List { id: "day:cloud", name: "Synced files", group: "System", h: 4, every: Duration::from_secs(5 * MIN), ready: |_| files::has_synced(), fetch: |_| Box::pin(files::cloud()), tap: |h, t| Box::pin(files::tap(h, t)) },
    List { id: "day:home", name: "Lights & plugs", group: "Home", h: 4, every: Duration::from_secs(10), ready: |c| c.everyday.home.is_some(), fetch: |h| Box::pin(home::devices(h)), tap: |h, t| Box::pin(home::tap(h, t)) },
    List { id: "day:twitch", name: "Twitch: who's live", group: "Media", h: 4, every: Duration::from_secs(2 * MIN), ready: |c| c.everyday.twitch.is_some(), fetch: |h| Box::pin(streams::twitch_live(h)), tap: |_, _| Box::pin(nothing()) },
    List { id: "day:youtube", name: "YouTube: subscriptions", group: "Media", h: 4, every: Duration::from_secs(60 * MIN), ready: |c| c.everyday.accounts.iter().any(|a| a.provider == "google"), fetch: |h| Box::pin(streams::youtube_new(h)), tap: |_, _| Box::pin(nothing()) },
    List { id: "day:library", name: "Music library", group: "Media", h: 4, every: Duration::from_secs(10 * MIN), ready: library::has_library, fetch: |h| Box::pin(library::library(h)), tap: |h, t| Box::pin(library::tap(h, t)) },
    List { id: "day:devices", name: "Play Spotify on", group: "Media", h: 2, every: Duration::from_secs(30), ready: library::has_spotify, fetch: |h| Box::pin(library::devices(h)), tap: |h, t| Box::pin(library::tap(h, t)) },
];

/// For lists whose rows only open links (the hub does that).
async fn nothing() -> Result<()> {
    bail!("That isn't in the list any more")
}

pub fn row(title: impl Into<String>, sub: impl Into<String>, trailing: impl Into<String>, accent: &str, tap: Option<String>) -> FeedItem {
    FeedItem { title: title.into(), sub: sub.into(), trailing: trailing.into(), accent: accent.into(), tap, image: None }
}

pub fn feed(title: &str, status: impl Into<String>, items: Vec<FeedItem>) -> Feed {
    Feed { title: title.into(), status: status.into(), items }
}

pub fn cfg(hub: &Hub) -> EverydayCfg {
    hub.config.borrow().integrations.everyday.clone()
}

/// A GET or POST's answer as JSON, at most 15 s.
pub async fn json(r: reqwest::RequestBuilder) -> Result<serde_json::Value> {
    Ok(r.timeout(Duration::from_secs(15)).send().await?.error_for_status()?.json().await?)
}

/// "5 min", "3 h", "2 days": how far `secs` is.
pub fn span(secs: i64) -> String {
    match secs.max(0) {
        s if s < 60 => "now".into(),
        s if s < 3600 => format!("{} min", s / 60),
        s if s < 86_400 => format!("{} h", s / 3600),
        s if s < 2 * 86_400 => "1 day".into(),
        s => format!("{} days", s / 86_400),
    }
}

static NOW: LazyLock<HashMap<&'static str, Notify>> = LazyLock::new(|| LISTS.iter().map(|l| (l.id, Notify::new())).collect());

/// Look at this list again at once (something in it was just changed).
pub fn refresh(id: &str) {
    if let Some(n) = NOW.get(id) {
        n.notify_one();
    }
}

/// What the phone's gallery can offer: (id, name, category, height).
pub fn offered(c: &Integrations) -> impl Iterator<Item = (&'static str, &'static str, &'static str, u8)> + '_ {
    LISTS.iter().filter(|l| (l.ready)(c)).map(|l| (l.id, l.name, l.group, l.h))
}

/// The settings that make a list worth reading again.
type Cares = (EverydayCfg, Option<String>, bool);

fn cares(i: &Integrations) -> Cares {
    let m = i.music.as_ref();
    // (Spotify's token changes by itself: only whether there is one.)
    (i.everyday.clone(), m.and_then(|m| m.cider.clone()), m.is_some_and(|m| !m.spotify_refresh_token.is_empty()))
}

async fn run(hub: Arc<Hub>, l: &'static List) {
    let mut cfg_rx = hub.config.subscribe();
    let mut last: Option<(Instant, Cares, Feed)> = None;
    loop {
        crate::dev::while_watched(&hub, l.id, |c| placed(c, l.id) && (l.ready)(&c.integrations), || {}).await;
        let now = cares(&cfg_rx.borrow_and_update().integrations);
        let wait = match &last {
            Some((at, c, f)) if *c == now && at.elapsed() < l.every => {
                hub.set_feed(l.id, f.clone());
                l.every - at.elapsed()
            }
            _ => match (l.fetch)(hub.clone()).await {
                Ok(f) => {
                    hub.set_feed(l.id, f.clone());
                    last = Some((Instant::now(), now.clone(), f));
                    l.every
                }
                Err(e) => {
                    // The last rows stay, under what went wrong.
                    let mut f = match last.take() {
                        Some((_, c, f)) if c == now => f,
                        _ => feed(l.name, "", vec![]),
                    };
                    f.status = crate::net::explain(&e);
                    hub.set_feed(l.id, f);
                    l.every.clamp(Duration::from_secs(MIN), Duration::from_secs(5 * MIN))
                }
            },
        };
        let changed = async {
            loop {
                if cfg_rx.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
                let c = cfg_rx.borrow_and_update();
                if cares(&c.integrations) != now || !placed(&c, l.id) {
                    return;
                }
            }
        };
        let gone = async {
            let mut here = crate::dev::phones();
            while *here.borrow_and_update() > 0 {
                if here.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        };
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = NOW[l.id].notified() => last = None,
            _ = changed => {}
            _ = gone => {}
        }
    }
}

/// Words typed on the phone: a search in the music library or a new task
/// (which list, and the tap with its text tidied).
fn typed(tap: &str) -> Option<(&'static str, String)> {
    let (id, what, text) = [("day:library", "find:"), ("day:tasks", "add:")].into_iter().find_map(|(id, p)| Some((id, p, tap.strip_prefix(p)?)))?;
    let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(300).collect();
    Some((id, format!("{what}{}", text.trim())))
}

pub fn spawn(hub: Arc<Hub>) {
    let h = hub.clone();
    hub.on_feed_tap(
        "day:",
        Arc::new(move |tap: String| {
            let h = h.clone();
            Box::pin(async move {
                if let Some((id, text)) = typed(&tap) {
                    let l = LISTS.iter().find(|l| l.id == id && h.feeds.borrow().contains_key(id)).ok_or_else(|| anyhow!("That list isn't on the phone"))?;
                    (l.tap)(h, text).await?;
                    refresh(l.id);
                    return Ok(());
                }
                // Otherwise only rows a list shows now can be tapped.
                let l = LISTS.iter().find(|l| h.feeds.borrow().get(l.id).is_some_and(|f| f.items.iter().any(|i| i.tap.as_deref() == Some(tap.as_str()))));
                let l = l.ok_or_else(|| anyhow!("That isn't in the list any more"))?;
                (l.tap)(h, tap).await?;
                refresh(l.id);
                Ok(())
            })
        }),
    );
    for l in LISTS {
        tokio::spawn(run(hub.clone(), l));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_set_up_is_offered() {
        let ids = |c: &EverydayCfg| offered(&Integrations { everyday: c.clone(), ..Default::default() }).map(|l| l.0).collect::<Vec<_>>();
        assert!(ids(&EverydayCfg::default()).iter().all(|i| ["day:steam", "day:editor", "day:messages", "day:notes", "day:files", "day:cloud"].contains(i)));
        let c = EverydayCfg { news: vec!["https://a/rss".into()], ..Default::default() };
        assert!(ids(&c).contains(&"day:news"));
        assert_eq!(serde_json::to_string(&EverydayCfg::default()).unwrap(), "{}");
    }

    #[test]
    fn typed_words() {
        assert_eq!(typed("find: a\nb "), Some(("day:library", "find:a b".into())));
        assert_eq!(typed("add:milk"), Some(("day:tasks", "add:milk".into())));
        assert_eq!(typed("rerun:a/b:1"), None);
        assert_eq!(typed(&format!("add:{}", "x".repeat(900))).unwrap().1.len(), 304);
    }

    #[test]
    fn spans() {
        assert_eq!([span(5), span(300), span(7200), span(90_000), span(200_000)], ["now", "5 min", "2 h", "1 day", "2 days"]);
    }
}
