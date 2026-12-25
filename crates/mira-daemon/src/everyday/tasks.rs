//! Tasks due today or late from Todoist (the user's own token), Google
//! Tasks and Microsoft To Do, as one list. A tap ticks one off.

use super::accounts::{self, Account};
use super::{cfg, feed, json, row};
use crate::hub::Hub;
use anyhow::{Context, Result, bail};
use mira_proto::Feed;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

const TODOIST: &str = "https://api.todoist.com/api/v1/tasks";
const GOOGLE: &str = "https://tasks.googleapis.com/tasks/v1";
const GRAPH: &str = "https://graph.microsoft.com/v1.0/me/todo/lists";

#[derive(Debug, Clone, PartialEq, Default)]
struct Task {
    title: String,
    from: String,
    /// "2026-12-25" or "2026-12-25T09:30:00"; empty: no day.
    due: String,
    /// 0 (none) to 3 (most urgent).
    urgent: u8,
    /// How to tick it off: "todoist/<id>", "<account>/<list>/<id>".
    tap: String,
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn list(v: &Value, k: &str) -> impl Iterator<Item = Value> {
    v[k].as_array().cloned().unwrap_or_default().into_iter()
}

fn todoist(v: &Value) -> Vec<Task> {
    list(v, "results")
        .map(|t| Task { title: s(&t, "content").into(), from: "Todoist".into(), due: s(&t["due"], "date").into(), urgent: (t["priority"].as_u64().unwrap_or(1).clamp(1, 4) - 1) as u8, tap: format!("todoist/{}", s(&t, "id")) })
        .collect()
}

fn google(v: &Value, name: &str, at: &str) -> Vec<Task> {
    // Google keeps only the day of `due`.
    list(v, "items").map(|t| Task { title: s(&t, "title").into(), from: name.into(), due: s(&t, "due").get(..10).unwrap_or("").into(), urgent: 0, tap: format!("{at}/{}", s(&t, "id")) }).collect()
}

fn microsoft(v: &Value, name: &str, at: &str) -> Vec<Task> {
    list(v, "value")
        .map(|t| Task { title: s(&t, "title").into(), from: name.into(), due: s(&t["dueDateTime"], "dateTime").get(..10).unwrap_or("").into(), urgent: if s(&t, "importance") == "high" { 3 } else { 0 }, tap: format!("{at}/{}", s(&t, "id")) })
        .collect()
}

fn tasks_feed(mut v: Vec<Task>, today: &str) -> Feed {
    let day = |t: &Task| t.due.get(..10).unwrap_or("").to_string();
    // Due later isn't for now; without a day it comes last.
    v.retain(|t| !t.title.trim().is_empty() && day(t).as_str() <= today);
    v.sort_by(|a, b| (a.due.is_empty(), &a.due, 3 - a.urgent.min(3)).cmp(&(b.due.is_empty(), &b.due, 3 - b.urgent.min(3))));
    let several = v.iter().any(|t| t.from != v[0].from);
    let status = if v.is_empty() { "All done".into() } else { format!("{} to do", v.len()) };
    let rows = v.iter().take(40).map(|t| {
        let late = !t.due.is_empty() && day(t).as_str() < today;
        let accent = match (late, t.urgent) {
            (true, _) | (_, 3) => "red",
            (_, 2) => "orange",
            (_, 1) => "blue",
            _ => "",
        };
        let when = if late { "Late" } else { t.due.get(11..16).unwrap_or("") };
        row(&t.title, if several { t.from.as_str() } else { "" }, when, accent, Some(format!("done:{}", t.tap)))
    });
    feed("Tasks", status, rows.collect())
}

async fn of_account(hub: &Hub, n: usize, a: &Account) -> Result<Vec<Task>> {
    let token = accounts::token(hub, a).await?;
    let get = |url: String| json(hub.http.get(url).bearer_auth(&token));
    let mut v = Vec::new();
    match a.provider.as_str() {
        "google" => {
            for l in list(&get(format!("{GOOGLE}/users/@me/lists?maxResults=10")).await?, "items") {
                let id = s(&l, "id").to_string();
                v.extend(google(&get(format!("{GOOGLE}/lists/{id}/tasks?showCompleted=false&maxResults=100")).await?, s(&l, "title"), &format!("{n}/{id}")));
            }
        }
        _ => {
            for l in list(&get(format!("{GRAPH}?$top=10")).await?, "value") {
                let id = s(&l, "id").to_string();
                v.extend(microsoft(&get(format!("{GRAPH}/{id}/tasks?$filter=status%20ne%20'completed'&$top=100")).await?, s(&l, "displayName"), &format!("{n}/{id}")));
            }
        }
    }
    Ok(v)
}

pub async fn today(hub: Arc<Hub>) -> Result<Feed> {
    let c = cfg(&hub);
    let (mut v, mut bad) = (Vec::new(), None);
    if !c.todoist.is_empty() {
        match json(hub.http.get(format!("{TODOIST}/filter")).query(&[("query", "today | overdue"), ("limit", "100")]).bearer_auth(&c.todoist)).await {
            Ok(t) => v.extend(todoist(&t)),
            Err(e) => bad = Some(e.context("Todoist")),
        }
    }
    let got = futures::future::join_all(c.accounts.iter().enumerate().map(|(n, a)| of_account(&hub, n, a))).await;
    for r in got {
        match r {
            Ok(t) => v.extend(t),
            Err(e) => bad = Some(e),
        }
    }
    let mut f = tasks_feed(v, &chrono::Local::now().format("%Y-%m-%d").to_string());
    match bad {
        Some(e) if f.items.is_empty() => return Err(e),
        Some(e) => f.status = crate::net::explain(&e),
        None => {}
    }
    Ok(f)
}

/// A new task for today, in the first service there is.
async fn add(hub: &Hub, title: &str) -> Result<()> {
    if title.is_empty() {
        bail!("Write the task first");
    }
    let c = cfg(hub);
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let r = if !c.todoist.is_empty() {
        hub.http.post(TODOIST).bearer_auth(&c.todoist).json(&json!({ "content": title, "due_date": today }))
    } else {
        let a = c.accounts.first().context("No task list is connected")?;
        let token = accounts::token(hub, a).await?;
        if a.provider == "google" {
            hub.http.post(format!("{GOOGLE}/lists/@default/tasks")).bearer_auth(token).json(&json!({ "title": title, "due": format!("{today}T00:00:00.000Z") }))
        } else {
            let lists: Vec<Value> = list(&json(hub.http.get(GRAPH).bearer_auth(&token)).await?, "value").collect();
            let id = lists.iter().find(|l| s(l, "wellknownListName") == "defaultList").or(lists.first()).map(|l| s(l, "id")).context("no task list")?;
            hub.http.post(format!("{GRAPH}/{id}/tasks")).bearer_auth(token).json(&json!({ "title": title, "dueDateTime": { "dateTime": format!("{today}T00:00:00"), "timeZone": "UTC" } }))
        }
    };
    r.timeout(Duration::from_secs(15)).send().await?.error_for_status()?;
    hub.toast("Added ✓");
    Ok(())
}

pub async fn tap(hub: Arc<Hub>, tap: String) -> Result<()> {
    if let Some(t) = tap.strip_prefix("add:") {
        return add(&hub, t).await;
    }
    let c = cfg(&hub);
    let parts: Vec<&str> = tap.strip_prefix("done:").context("bad tap")?.split('/').collect();
    let r = match parts[..] {
        ["todoist", id] => hub.http.post(format!("{TODOIST}/{id}/close")).bearer_auth(&c.todoist),
        [n, l, id] => {
            let a = n.parse::<usize>().ok().and_then(|n| c.accounts.get(n)).context("That account isn't there any more")?;
            let token = accounts::token(&hub, a).await?;
            let url = if a.provider == "google" { format!("{GOOGLE}/lists/{l}/tasks/{id}") } else { format!("{GRAPH}/{l}/tasks/{id}") };
            hub.http.request(reqwest::Method::PATCH, url).bearer_auth(token).json(&json!({ "status": "completed" }))
        }
        _ => bail!("bad tap"),
    };
    r.timeout(Duration::from_secs(15)).send().await?.error_for_status()?;
    hub.toast("Done ✓");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_services_one_list() {
        let t = |id: &str, due: &str, p: i64| json!({ "id": id, "content": id, "priority": p, "due": { "date": due } });
        let mut v = todoist(&json!({ "results": [t("b", "2026-12-25T09:30:00", 1), t("a", "2026-12-25", 4), t("c", "2026-12-20", 1)] }));
        v.extend(google(&json!({ "items": [{ "id": "g1", "title": "Milk", "due": "2026-12-25T00:00:00.000Z" }, { "id": "g2", "title": "Someday" }, { "id": "g3", "title": "Tomorrow", "due": "2026-12-26T00:00:00.000Z" }, { "id": "g4", "title": "" }] }), "Home", "0/L"));
        v.extend(microsoft(&json!({ "value": [{ "id": "m1", "title": "Report", "importance": "high", "dueDateTime": { "dateTime": "2026-12-25T00:00:00.0000000", "timeZone": "UTC" } }] }), "Work", "1/M"));
        let f = tasks_feed(v, "2026-12-25");
        let got: Vec<_> = f.items.iter().map(|i| (i.title.as_str(), i.sub.as_str(), i.trailing.as_str(), i.accent.as_str(), i.tap.as_deref().unwrap())).collect();
        assert_eq!(
            got,
            [
                ("c", "Todoist", "Late", "red", "done:todoist/c"),
                ("a", "Todoist", "", "red", "done:todoist/a"),
                ("Report", "Work", "", "red", "done:1/M/m1"),
                ("Milk", "Home", "", "", "done:0/L/g1"),
                ("b", "Todoist", "09:30", "", "done:todoist/b"),
                ("Someday", "Home", "", "", "done:0/L/g2"),
            ]
        );
        assert_eq!((f.status.as_str(), tasks_feed(vec![], "2026-12-25").status.as_str()), ("6 to do", "All done"));
    }
}
