//! "Needs you": what waits for the user, in one list feed (`inbox`). AI
//! questions, failed checks, pull requests to review, crashed tasks, calls
//! about to start and finished AI work.
//!
//! It is made from the other widgets' feeds, and a row does what its own
//! widget's row does: a tap is `<feed>|<that row's tap>`. Phones that know
//! `ask:<id>` and `ai:<session>` open those themselves.

use crate::hub::Hub;
use mira_proto::{Feed, FeedItem};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

/// Rows of another feed that need the user.
fn from_feed(feeds: &BTreeMap<String, Feed>, id: &str, wanted: impl Fn(&FeedItem) -> bool, sub: impl Fn(&FeedItem) -> String) -> Vec<FeedItem> {
    let rows = feeds.get(id).map(|f| f.items.as_slice()).unwrap_or_default();
    rows.iter()
        .filter(|i| wanted(i))
        .map(|i| FeedItem {
            sub: sub(i),
            // Links are checked against this feed's own rows.
            tap: i.tap.as_ref().map(|t| if t.starts_with("open:") { t.clone() } else { format!("{id}|{t}") }),
            image: None,
            ..i.clone()
        })
        .collect()
}

pub fn build(asks: &[mira_proto::AgentAskMore], finished: &[crate::steer::Finished], feeds: &BTreeMap<String, Feed>) -> Feed {
    let own = |i: &FeedItem| i.sub.clone();
    let mut items: Vec<FeedItem> = asks
        .iter()
        .map(|a| FeedItem {
            title: a.ask.title.clone(),
            sub: format!("{} · {}", crate::agents::label(&a.ask.agent), a.ask.project),
            trailing: if a.ask.kind == "permission" { "allow?" } else { "answer" }.into(),
            accent: "orange".into(),
            tap: Some(format!("ask:{}", a.ask.id)),
            image: None,
        })
        .collect();
    // Soon (or now, while there's a link to join with).
    items.extend(from_feed(feeds, "calendar", |i| i.accent == "orange" || (i.accent == "green" && i.tap.is_some()), own));
    items.extend(from_feed(feeds, "dev:tasks", |i| i.accent == "red", |i| if i.sub.is_empty() { "Tap to run it again".into() } else { format!("{} · tap to run it again", i.sub) }));
    // The same failed check can be in both lists.
    let mut links = std::collections::HashSet::new();
    for id in ["github", "github:ci"] {
        let rows = from_feed(feeds, id, |i| i.accent == "red" || i.trailing == "review", own);
        items.extend(rows.into_iter().filter(|i| i.tap.as_ref().is_none_or(|t| links.insert(t.clone()))));
    }
    items.extend(finished.iter().map(|f| FeedItem {
        title: f.title.clone(),
        sub: f.summary.clone(),
        trailing: "done".into(),
        accent: "blue".into(),
        tap: Some(format!("ai:{}", f.session)),
        image: None,
    }));
    items.truncate(40);
    let status = match items.len() {
        0 => "All clear".to_string(),
        n => format!("{n} waiting"),
    };
    Feed { title: "Needs you".into(), status, items }
}

pub fn spawn(hub: Arc<Hub>) {
    let taps = Arc::downgrade(&hub);
    hub.on_feed_tap(
        "inbox",
        Arc::new(move |tap: String| {
            let hub = taps.upgrade();
            Box::pin(async move {
                let Some(hub) = hub else { return Ok(()) };
                if tap.starts_with("ask:") {
                    hub.toast("Answer it on its card, or update Mira on this phone to open it from here.");
                    return Ok(());
                }
                // Only what both lists show right now.
                let source = {
                    let feeds = hub.feeds.borrow();
                    let shows = |feed: &str, tap: &str| feeds.get(feed).is_some_and(|f| f.items.iter().any(|i| i.tap.as_deref() == Some(tap)));
                    tap.split_once('|').filter(|(from, t)| shows("inbox", &tap) && shows(from, t)).map(|(a, b)| (a.to_string(), b.to_string()))
                };
                if let Some((from, t)) = source {
                    hub.feed_tap(&from, &t).await;
                }
                Ok(())
            })
        }),
    );
    tokio::spawn(async move {
        let (mut feeds, mut asks, mut done) = (hub.feeds.subscribe(), hub.asks.list.subscribe(), hub.steer.finished.subscribe());
        loop {
            let f = build(&asks.borrow_and_update().asks, &done.borrow_and_update(), &feeds.borrow_and_update());
            hub.set_feed("inbox", f);
            tokio::select! {
                r = feeds.changed() => if r.is_err() { return },
                r = asks.changed() => if r.is_err() { return },
                r = done.changed() => if r.is_err() { return },
            }
            // Feeds come in bursts.
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(title: &str, trailing: &str, accent: &str, tap: &str) -> FeedItem {
        FeedItem { title: title.into(), trailing: trailing.into(), accent: accent.into(), tap: Some(tap.into()), ..Default::default() }
    }

    #[test]
    fn gathers_only_what_needs_the_user() {
        let feed = |items| Feed { items, ..Default::default() };
        let feeds = BTreeMap::from([
            ("calendar".to_string(), feed(vec![row("Standup", "in 4m", "orange", "open:https://meet.google.com/a"), row("Lunch", "in 2h", "blue", "")])),
            ("dev:tasks".into(), feed(vec![row("api", "exit 1", "red", "toggle:task:api"), row("web", "running", "green", "toggle:task:web")])),
            ("github".into(), feed(vec![row("Fix login", "review", "orange", "open:https://x/1"), row("Mine", "ok", "green", "open:https://x/2"), row("Bad", "failed", "red", "open:https://x/3")])),
            ("github:ci".into(), feed(vec![row("Bad", "failed", "red", "open:https://x/3")])),
        ]);
        let mut ask = mira_proto::AgentAskMore::default();
        (ask.ask.id, ask.ask.title, ask.ask.agent, ask.ask.project, ask.ask.kind) = ("7".into(), "Run a command".into(), "opencode".into(), "mira".into(), "permission".into());
        let f = build(&[ask], &[], &feeds);
        let got: Vec<_> = f.items.iter().map(|i| (i.title.as_str(), i.tap.as_deref().unwrap())).collect();
        assert_eq!(
            got,
            [
                ("Run a command", "ask:7"),
                ("Standup", "open:https://meet.google.com/a"),
                ("api", "dev:tasks|toggle:task:api"),
                ("Fix login", "open:https://x/1"),
                ("Bad", "open:https://x/3"),
            ]
        );
        assert_eq!(f.status, "5 waiting");
        assert_eq!(build(&[], &[], &BTreeMap::new()).status, "All clear");
    }
}
