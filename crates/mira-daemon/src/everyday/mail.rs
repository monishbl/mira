//! Unread mail of all mailboxes, newest first: Outlook and Gmail by their
//! sign-in, any other (and Gmail too) by IMAP with an app password. A tap
//! opens the mail on the PC, or marks it read where it has no web page.

use super::accounts::{self, Account};
use super::{cfg, feed, imap, json, row, span};
use crate::hub::Hub;
use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Utc};
use mira_proto::Feed;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

const GRAPH: &str = "https://graph.microsoft.com/v1.0/me";
const GMAIL: &str = "https://gmail.googleapis.com/gmail/v1/users/me/messages";
/// Shown per mailbox.
const MOST: usize = 15;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Mailbox {
    /// "imap.gmail.com" (":993" unless said).
    pub host: String,
    pub user: String,
    /// An app password.
    pub password: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
struct Mail {
    /// "<mailbox>/<id>"
    id: String,
    from: String,
    subject: String,
    at: i64,
    link: Option<String>,
}

fn microsoft(v: &Value, n: usize) -> Vec<Mail> {
    let list = v["value"].as_array().into_iter().flatten();
    list.map(|m| {
        let f = &m["from"]["emailAddress"];
        let s = |v: &Value| v.as_str().unwrap_or("").to_string();
        Mail {
            id: format!("a{n}/{}", s(&m["id"])),
            from: f["name"].as_str().filter(|n| !n.is_empty()).or(f["address"].as_str()).unwrap_or("").into(),
            subject: s(&m["subject"]),
            at: m["receivedDateTime"].as_str().and_then(|d| DateTime::parse_from_rfc3339(d).ok()).map_or(0, |d| d.timestamp()),
            link: m["webLink"].as_str().map(String::from),
        }
    })
    .collect()
}

fn gmail_link(user: &str, id: &str) -> String {
    let mut u = reqwest::Url::parse("https://mail.google.com/mail/").expect("a fixed address");
    u.query_pairs_mut().append_pair("authuser", user);
    u.set_fragment(Some(&format!("inbox/{id}")));
    u.into()
}

fn gmail(m: &Value, n: usize, user: &str) -> Mail {
    let id = m["id"].as_str().unwrap_or("");
    let head = |k: &str| m["payload"]["headers"].as_array().and_then(|h| h.iter().find(|h| h["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(k)))).and_then(|h| h["value"].as_str()).unwrap_or("");
    Mail { id: format!("a{n}/{id}"), from: imap::sender(head("From")), subject: head("Subject").into(), at: m["internalDate"].as_str().and_then(|d| d.parse::<i64>().ok()).unwrap_or(0) / 1000, link: Some(gmail_link(user, id)) }
}

/// Gmail gives a list of ids and then each mail: those known aren't asked again.
static KNOWN: LazyLock<Mutex<HashMap<String, Mail>>> = LazyLock::new(Default::default);

/// (how many are unread, the newest)
async fn of_account(hub: &Hub, n: usize, a: &Account) -> Result<(usize, Vec<Mail>)> {
    let token = accounts::token(hub, a).await?;
    let get = |url: String| json(hub.http.get(url).bearer_auth(&token));
    if a.provider != "google" {
        let v = get(format!("{GRAPH}/mailFolders/inbox/messages?$filter=isRead%20eq%20false&$count=true&$top={MOST}&$select=id,subject,from,receivedDateTime,webLink")).await?;
        let m = microsoft(&v, n);
        return Ok((v["@odata.count"].as_u64().map_or(m.len(), |c| c as usize), m));
    }
    let v = get(format!("{GMAIL}?labelIds=INBOX&labelIds=UNREAD&maxResults={MOST}")).await?;
    let ids: Vec<String> = v["messages"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(String::from)).collect();
    let key = |id: &str| format!("a{n}/{id}");
    let old: HashMap<String, Mail> = KNOWN.lock().unwrap().iter().filter(|(k, m)| ids.iter().any(|i| key(i) == **k) && m.link.as_deref() == Some(gmail_link(&a.name, k.rsplit('/').next().unwrap_or("")).as_str())).map(|(k, m)| (k.clone(), m.clone())).collect();
    let new = ids.iter().filter(|i| !old.contains_key(&key(i))).map(|i| get(format!("{GMAIL}/{i}?format=metadata&metadataHeaders=From&metadataHeaders=Subject")));
    let mut m: Vec<Mail> = futures::future::try_join_all(new).await?.iter().map(|m| gmail(m, n, &a.name)).collect();
    m.extend(old.into_values());
    let mut k = KNOWN.lock().unwrap();
    k.retain(|i, _| !i.starts_with(&key("")));
    k.extend(m.iter().map(|m| (m.id.clone(), m.clone())));
    Ok((v["resultSizeEstimate"].as_u64().map_or(m.len(), |c| (c as usize).max(m.len())), m))
}

fn is_gmail(b: &Mailbox) -> bool {
    b.host.contains("imap.gmail.com")
}

async fn of_mailbox(n: usize, b: &Mailbox) -> Result<(usize, Vec<Mail>)> {
    let mut c = imap::open(&b.host, &b.user, &b.password).await?;
    let r = tokio::time::timeout(Duration::from_secs(20), c.unread(MOST, is_gmail(b))).await.context("The mail server didn't answer")?;
    c.bye().await;
    let (count, v) = r?;
    Ok((count, v.into_iter().map(|m| Mail { id: format!("m{n}/{}", m.uid), link: m.gmail.map(|g| gmail_link(&b.user, &format!("{g:x}"))), from: m.from, subject: m.subject, at: m.at }).collect()))
}

fn mail_feed(mut v: Vec<Mail>, count: usize, now: i64) -> Feed {
    v.sort_by_key(|m| -m.at);
    v.truncate(30);
    let mut rows: Vec<_> = v
        .iter()
        .map(|m| {
            let tap = match &m.link {
                Some(l) if l.starts_with("https://") => format!("open:{l}"),
                _ => format!("read:{}", m.id),
            };
            row(&m.from, if m.subject.is_empty() { "(no subject)" } else { &m.subject }, if m.at > 0 { span(now - m.at) } else { String::new() }, "blue", Some(tap))
        })
        .collect();
    if v.len() > 1 {
        rows.push(row(format!("Mark these {} as read", v.len()), "", "", "", Some(format!("read:{}", v.iter().map(|m| m.id.as_str()).collect::<Vec<_>>().join(",")))));
    }
    feed("Mail", if count == 0 { "Nothing unread".into() } else { format!("{count} unread") }, rows)
}

pub async fn unread(hub: Arc<Hub>) -> Result<Feed> {
    let c = cfg(&hub);
    let (a, b) = tokio::join!(
        futures::future::join_all(c.accounts.iter().enumerate().map(|(n, a)| of_account(&hub, n, a))),
        futures::future::join_all(c.mailboxes.iter().enumerate().map(|(n, b)| of_mailbox(n, b))),
    );
    let (mut v, mut count, mut bad) = (Vec::new(), 0, None);
    for r in a.into_iter().chain(b) {
        match r {
            Ok((n, m)) => {
                count += n;
                v.extend(m);
            }
            Err(e) => bad = Some(e),
        }
    }
    let mut f = mail_feed(v, count, Utc::now().timestamp());
    match bad {
        Some(e) if f.items.is_empty() => return Err(e),
        Some(e) => f.status = crate::net::explain(&e),
        None => {}
    }
    Ok(f)
}

pub async fn tap(hub: Arc<Hub>, tap: String) -> Result<()> {
    let c = cfg(&hub);
    // By mailbox: one visit for all of its mails.
    let mut by: HashMap<&str, Vec<&str>> = HashMap::new();
    for id in tap.strip_prefix("read:").context("bad tap")?.split(',') {
        let (b, id) = id.split_once('/').context("bad tap")?;
        by.entry(b).or_default().push(id);
    }
    for (b, ids) in by {
        let gone = || anyhow!("That mailbox isn't there any more");
        let n: usize = b.get(1..).and_then(|n| n.parse().ok()).context("bad tap")?;
        if b.starts_with('m') {
            let b = c.mailboxes.get(n).ok_or_else(gone)?;
            let mut i = imap::open(&b.host, &b.user, &b.password).await?;
            i.seen(&ids.iter().filter_map(|i| i.parse().ok()).collect::<Vec<_>>()).await?;
            i.bye().await;
            continue;
        }
        let a = c.accounts.get(n).ok_or_else(gone)?;
        let token = accounts::token(&hub, a).await?;
        let r = if a.provider == "google" {
            vec![hub.http.post(format!("{GMAIL}/batchModify")).json(&json!({ "ids": ids, "removeLabelIds": ["UNREAD"] }))]
        } else {
            ids.iter().map(|i| hub.http.request(reqwest::Method::PATCH, format!("{GRAPH}/messages/{i}")).json(&json!({ "isRead": true }))).collect()
        };
        for r in r {
            let r = r.bearer_auth(&token).timeout(Duration::from_secs(15)).send().await?;
            if !r.status().is_success() {
                bail!("That mail couldn't be marked as read ({})", r.status().as_u16());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mails_of_all_kinds() {
        let mut v = microsoft(&json!({ "value": [{ "id": "AA=", "subject": "Hi", "from": { "emailAddress": { "name": "Ann", "address": "a@x" } }, "receivedDateTime": "2026-12-25T10:00:00Z", "webLink": "https://outlook.live.com/owa/?ItemID=AA" }] }), 0);
        v.push(gmail(&json!({ "id": "18f", "internalDate": "1798200000000", "payload": { "headers": [{ "name": "From", "value": "Bob <b@x>" }, { "name": "Subject", "value": "Lunch" }] } }), 1, "me@gmail.com"));
        v.push(Mail { id: "m0/7".into(), from: "Cy".into(), ..Default::default() });
        let f = mail_feed(v, 9, 1798200000 + 300);
        assert_eq!(f.status, "9 unread");
        let got: Vec<_> = f.items.iter().map(|i| (i.title.as_str(), i.sub.as_str(), i.trailing.as_str(), i.tap.as_deref().unwrap())).collect();
        assert_eq!(got[0], ("Bob", "Lunch", "5 min", "open:https://mail.google.com/mail/?authuser=me%40gmail.com#inbox/18f"));
        assert_eq!((got[1].0, got[1].3), ("Ann", "open:https://outlook.live.com/owa/?ItemID=AA"));
        assert_eq!(got[2], ("Cy", "(no subject)", "", "read:m0/7"));
        assert_eq!(got[3].3, "read:a1/18f,a0/AA=,m0/7");
        assert_eq!(mail_feed(vec![], 0, 0).status, "Nothing unread");
    }
}
