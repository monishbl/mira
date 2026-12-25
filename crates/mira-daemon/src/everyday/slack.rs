//! Slack with the user's own app and token: set a status in one tap, and
//! the newest messages sent to you.

use super::{feed, row, span};
use crate::hub::Hub;
use anyhow::{Context, Result, bail};
use mira_proto::{Feed, FeedItem};
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// (id, words, emoji, minutes, notifications off too)
const STATUS: [(&str, &str, &str, u64, bool); 4] = [
    ("meeting", "In a meeting", ":calendar:", 60, false),
    ("focus", "Focusing", ":headphones:", 60, true),
    ("lunch", "Lunch", ":fork_and_knife:", 45, false),
    ("away", "Back soon", ":walking:", 15, false),
];

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Slack says no inside a normal answer.
fn refused(v: &Value) -> Result<()> {
    if v["ok"] == true {
        return Ok(());
    }
    bail!(match v["error"].as_str().unwrap_or("") {
        "invalid_auth" | "token_revoked" | "account_inactive" | "not_authed" => "Slack refused the token (admin panel → Apps & services)".into(),
        "missing_scope" => format!("The Slack app needs the permission {}", v["needed"].as_str().unwrap_or("it asks for")),
        "ratelimited" => "Slack wants a short break".into(),
        e => format!("Slack: {e}"),
    })
}

async fn call(hub: &Hub, m: Method, method: &str, query: &[(&str, &str)], body: Option<Value>) -> Result<Value> {
    let token = super::cfg(hub).slack;
    let mut r = hub.http.request(m, format!("https://slack.com/api/{method}")).query(query).bearer_auth(token.trim()).timeout(Duration::from_secs(12));
    if let Some(b) = &body {
        r = r.header("content-type", "application/json; charset=utf-8").body(b.to_string());
    }
    let v: Value = r.send().await?.json().await?;
    refused(&v).map(|()| v)
}

/// "<@U1|ana> see <https://a.b|this>" → "@ana see this".
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('<') {
        out.push_str(before);
        let Some((tag, more)) = after.split_once('>') else {
            rest = after;
            break;
        };
        let name = tag.split_once('|').map(|(_, n)| n);
        match tag.chars().next() {
            Some('@') => out.push_str(&format!("@{}", name.unwrap_or("someone"))),
            Some('#') => out.push_str(&format!("#{}", name.unwrap_or("channel"))),
            _ => out.push_str(name.unwrap_or(tag)),
        }
        rest = more;
    }
    out.push_str(rest);
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect()
}

fn messages(v: &Value, now: u64) -> Vec<FeedItem> {
    let one = |m: &Value| {
        let at = m["ts"].as_str()?.split('.').next()?.parse::<u64>().ok()?;
        let link = m["permalink"].as_str().filter(|u| u.starts_with("https://")).map(|u| format!("open:{u}"));
        Some(row(m["username"].as_str().filter(|u| !u.is_empty()).unwrap_or("Slack"), plain(m["text"].as_str()?), span(now.saturating_sub(at) as i64), "blue", link))
    };
    v["messages"]["matches"].as_array().into_iter().flatten().filter_map(one).collect()
}

fn statuses(profile: &Value) -> (String, Vec<FeedItem>) {
    let text = profile["profile"]["status_text"].as_str().unwrap_or("");
    let mut rows: Vec<FeedItem> = STATUS.iter().map(|(id, words, _, min, quiet)| row(*words, format!("status for {min} min{}", if *quiet { ", notifications off" } else { "" }), if *words == text { "on" } else { "" }, if *words == text { "green" } else { "" }, Some(format!("status:{id}")))).collect();
    if !text.is_empty() {
        rows.insert(0, row("Clear status", text, "", "", Some("status:clear".into())));
    }
    (text.into(), rows)
}

pub async fn slack(hub: Arc<Hub>) -> Result<Feed> {
    let q = [("query", "to:me"), ("sort", "timestamp"), ("count", "15")];
    let (profile, found) = tokio::join!(call(&hub, Method::GET, "users.profile.get", &[], None), call(&hub, Method::GET, "search.messages", &q, None));
    // One permission missing doesn't hide the rest.
    let note = match (&profile, &found) {
        (Err(e), Err(_)) => bail!(crate::net::explain(e)),
        (Err(e), _) | (_, Err(e)) => crate::net::explain(e),
        _ => String::new(),
    };
    let (text, mut rows) = statuses(&profile.unwrap_or_default());
    rows.extend(messages(&found.unwrap_or_default(), now()));
    Ok(feed("Slack", if note.is_empty() { text } else { note }, rows))
}

pub async fn tap(hub: Arc<Hub>, tap: String) -> Result<()> {
    let id = tap.strip_prefix("status:").context("bad tap")?;
    let set = |text: &str, emoji: &str, until: u64| json!({ "profile": { "status_text": text, "status_emoji": emoji, "status_expiration": until } });
    if id == "clear" {
        call(&hub, Method::POST, "users.profile.set", &[], Some(set("", "", 0))).await?;
        return Ok(());
    }
    let (_, words, emoji, min, quiet) = STATUS.iter().find(|s| s.0 == id).context("bad tap")?;
    call(&hub, Method::POST, "users.profile.set", &[], Some(set(words, emoji, now() + min * 60))).await?;
    if *quiet {
        call(&hub, Method::POST, "dnd.setSnooze", &[("num_minutes", &min.to_string())], None).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_rows() {
        assert_eq!(plain("<@U1|ana> see <https://a.b|this> &amp; <#C1|dev>\nnow"), "@ana see this & #dev now");
        assert_eq!(plain("a < b"), "a  b".split_whitespace().collect::<Vec<_>>().join(" "));
        let v = json!({"messages": {"matches": [{"ts": "1000.5", "username": "ana", "text": "hi", "permalink": "https://x.slack.com/1"}]}});
        let r = messages(&v, 1300);
        assert_eq!((r[0].trailing.as_str(), r[0].tap.as_deref()), ("5 min", Some("open:https://x.slack.com/1")));
        let (t, r) = statuses(&json!({"profile": {"status_text": "Lunch"}}));
        assert_eq!((t.as_str(), r[0].tap.as_deref(), r[3].accent.as_str(), r.len()), ("Lunch", Some("status:clear"), "green", 5));
        assert!(refused(&json!({"ok": false, "error": "missing_scope", "needed": "search:read"})).unwrap_err().to_string().contains("search:read"));
    }
}
