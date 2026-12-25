//! What chat apps on this PC said last, from its notifications: one row per
//! person or group. A tap opens the chat where the desktop allows it.

use super::{feed, row, span};
use crate::hub::Hub;
use anyhow::{Result, anyhow};
use mira_proto::{Feed, NotifControl, PcNotification};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const APPS: [&str; 22] = [
    "whatsapp", "telegram", "signal", "slack", "teams", "discord", "vesktop", "element", "messenger", "messages", "thunderbird", "beeper", "ferdium", "franz", "rambox", "mattermost", "zulip", "wechat", "viber", "line", "skype", "zapzap",
];

pub fn is_chat(app: &str) -> bool {
    let a = app.to_lowercase();
    a.split(|c: char| !c.is_alphanumeric()).any(|w| APPS.contains(&w)) || APPS.iter().any(|x| x.len() > 5 && a.contains(x))
}

fn show(notes: &[PcNotification], controls: &[NotifControl], now: u64) -> Feed {
    let mut rows: Vec<mira_proto::FeedItem> = Vec::new();
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for n in notes.iter().rev().filter(|n| is_chat(&n.app)) {
        if seen.contains(&(&n.app, &n.title)) {
            continue;
        }
        seen.push((&n.app, &n.title));
        let open = controls.iter().find(|c| c.app == n.app && c.title == n.title && c.time == n.time && c.buttons.iter().any(|b| b.key == "default"));
        let text = n.body.split_whitespace().collect::<Vec<_>>().join(" ");
        rows.push(row(&n.title, format!("{} · {text}", n.app), span(now.saturating_sub(n.time) as i64), if open.is_some() { "blue" } else { "" }, open.map(|c| format!("chat:{}", c.id))));
    }
    feed("Messages", if rows.is_empty() { "New messages on this PC show here" } else { "" }, rows)
}

pub async fn latest(hub: Arc<Hub>) -> Result<Feed> {
    let notes: Vec<PcNotification> = hub.notifications.lock().unwrap().iter().cloned().collect();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let controls = hub.notifs.controls.borrow().clone();
    Ok(show(&notes, &controls, now))
}

pub async fn tap(hub: Arc<Hub>, tap: String) -> Result<()> {
    let id = tap.strip_prefix("chat:").and_then(|t| t.parse().ok()).ok_or_else(|| anyhow!("bad tap"))?;
    hub.notifs.act(id, "default", "").await.map_err(|e| anyhow!(e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mira_proto::NotifButton;

    #[test]
    fn newest_per_chat() {
        let n = |app: &str, title: &str, body: &str, time| PcNotification { app: app.into(), title: title.into(), body: body.into(), time };
        let notes = [n("Slack", "Ana", "one", 10), n("Backup", "Done", "", 20), n("Slack", "Ana", "two\nlines", 30), n("org.telegram.desktop", "Family", "hi", 40)];
        let c = [NotifControl { id: 7, app: "Slack".into(), title: "Ana".into(), time: 30, buttons: vec![NotifButton { key: "default".into(), label: "Open".into() }], reply: false }];
        let f = show(&notes, &c, 100);
        assert_eq!(f.items.iter().map(|i| i.title.as_str()).collect::<Vec<_>>(), ["Family", "Ana"]);
        assert_eq!((f.items[1].sub.as_str(), f.items[1].tap.as_deref(), f.items[0].tap.as_deref()), ("Slack · two lines", Some("chat:7"), None));
    }

    #[test]
    fn chat_apps() {
        assert!(["Signal", "WhatsApp Web", "org.telegram.desktop", "Microsoft Teams", "TelegramDesktop"].iter().all(|a| is_chat(a)));
        assert!(!["Pipeline", "Firefox", "Timeline", "Online backup"].iter().any(|a| is_chat(a)));
    }
}
