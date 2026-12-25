//! GitHub, what wants you: failed builds of the watched repos (a tap runs
//! the failed jobs again), notifications and issues assigned to you.

use super::{feed, row};
use crate::feeds::github::{token, valid_repo};
use crate::hub::Hub;
use anyhow::{Context, Result, bail};
use mira_proto::{Feed, FeedItem};
use reqwest::{Method, StatusCode};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

/// Answers kept with their ETag: GitHub says "not changed" for free.
static KEPT: LazyLock<Mutex<HashMap<String, (String, Value)>>> = LazyLock::new(Default::default);

async fn get(hub: &Hub, token: &str, path: &str) -> Result<Value> {
    let kept = KEPT.lock().unwrap().get(path).cloned();
    let mut r = request(hub, Method::GET, token, path);
    if let Some((tag, _)) = &kept {
        r = r.header("if-none-match", tag);
    }
    let r = r.send().await?;
    if let (StatusCode::NOT_MODIFIED, Some((_, v))) = (r.status(), kept) {
        return Ok(v);
    }
    let r = r.error_for_status()?;
    let tag = r.headers().get("etag").and_then(|t| t.to_str().ok()).map(String::from);
    let v: Value = r.json().await?;
    if let Some(t) = tag {
        KEPT.lock().unwrap().insert(path.into(), (t, v.clone()));
    }
    Ok(v)
}

fn request(hub: &Hub, m: Method, token: &str, path: &str) -> reqwest::RequestBuilder {
    hub.http.request(m, format!("https://api.github.com{path}")).bearer_auth(token).header("user-agent", "mira").header("accept", "application/vnd.github+json").timeout(Duration::from_secs(15))
}

/// The page of what a notification is about.
fn page(n: &Value) -> Option<String> {
    let home = n["repository"]["html_url"].as_str().filter(|u| u.starts_with("https://"))?;
    let api = n["subject"]["url"].as_str().unwrap_or("");
    let end = api.split_once("/repos/").and_then(|(_, p)| p.splitn(3, '/').nth(2)).unwrap_or("");
    Some(match end.split_once('/') {
        Some(("pulls", id)) => format!("{home}/pull/{id}"),
        Some(("issues", id)) => format!("{home}/issues/{id}"),
        Some(("commits", id)) => format!("{home}/commit/{id}"),
        _ => home.into(),
    })
}

fn notifications(v: &Value) -> Vec<FeedItem> {
    let why = |r: &str| match r {
        "mention" | "team_mention" => "mentioned you",
        "review_requested" => "review",
        "assign" => "assigned",
        "ci_activity" => "build",
        "comment" | "author" => "reply",
        _ => "",
    };
    v.as_array().into_iter().flatten().filter_map(|n| Some(row(n["subject"]["title"].as_str()?, n["repository"]["full_name"].as_str().unwrap_or(""), why(n["reason"].as_str().unwrap_or("")), "blue", page(n).map(|u| format!("open:{u}"))))).collect()
}

fn issues(v: &Value) -> Vec<FeedItem> {
    let mine = v.as_array().into_iter().flatten().filter(|i| i["pull_request"].is_null());
    mine.filter_map(|i| Some(row(i["title"].as_str()?, format!("{}#{}", i["repository"]["full_name"].as_str().unwrap_or(""), i["number"]), "issue", "purple", Some(format!("open:{}", i["html_url"].as_str()?))))).collect()
}

/// The newest run on the default branch, when it failed.
fn failed(repo: &str, v: &Value) -> Option<FeedItem> {
    let r = &v["workflow_runs"][0];
    if r["status"] != "completed" || !["failure", "timed_out"].contains(&r["conclusion"].as_str()?) {
        return None;
    }
    Some(row(format!("{} failed", r["name"].as_str().unwrap_or("Build")), format!("{repo} · tap to run it again"), "✗", "red", Some(format!("rerun:{repo}:{}", r["id"].as_u64()?))))
}

pub async fn todo(hub: Arc<Hub>) -> Result<Feed> {
    let cfg = hub.config.borrow().integrations.github.clone().context("GitHub isn't set up")?;
    let t = token(&cfg).await?;
    let repos: Vec<&String> = cfg.repos.iter().filter(|r| valid_repo(r)).take(10).collect();
    let runs = futures::future::join_all(repos.iter().map(|r| {
        let (hub, t) = (&hub, &t);
        async move { failed(r, &get(hub, t, &format!("/repos/{r}/actions/runs?per_page=1&exclude_pull_requests=true&event=push")).await.ok()?) }
    }));
    let (runs, news, mine) = tokio::join!(runs, get(&hub, &t, "/notifications?per_page=20"), get(&hub, &t, "/issues?filter=assigned&state=open&per_page=20"));
    // Fine-grained tokens can't read notifications: the rest still shows.
    let status = match (&news, &mine) {
        (Err(e), Err(_)) => bail!(crate::net::explain(&anyhow::anyhow!("{e:#}"))),
        (Err(_), _) => "This token can't read notifications",
        _ => "",
    };
    let mut rows: Vec<FeedItem> = runs.into_iter().flatten().collect();
    rows.extend(notifications(&news.unwrap_or_default()));
    rows.extend(issues(&mine.unwrap_or_default()));
    let status = if rows.is_empty() && status.is_empty() { "Nothing wants you" } else { status };
    Ok(feed("GitHub: to do", status, rows))
}

pub async fn tap(hub: Arc<Hub>, tap: String) -> Result<()> {
    let (repo, id) = tap.strip_prefix("rerun:").and_then(|t| t.rsplit_once(':')).context("bad tap")?;
    let id: u64 = id.parse()?;
    let cfg = hub.config.borrow().integrations.github.clone().context("GitHub isn't set up")?;
    let r = request(&hub, Method::POST, &token(&cfg).await?, &format!("/repos/{repo}/actions/runs/{id}/rerun-failed-jobs")).send().await?;
    match r.status() {
        s if s.is_success() => hub.toast(format!("Running it again: {repo}")),
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => bail!("This GitHub sign-in may not run builds in {repo}"),
        s => bail!("GitHub answered {}", s.as_u16()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rows() {
        let n = |api: &str| json!({"subject": {"title": "T", "url": api}, "reason": "mention", "repository": {"full_name": "a/b", "html_url": "https://github.com/a/b"}});
        let v = notifications(&json!([n("https://api.github.com/repos/a/b/pulls/3"), n("https://api.github.com/repos/a/b/issues/4"), {"subject": {"title": "R", "url": null}, "repository": {"html_url": "https://github.com/a/b"}}]));
        assert_eq!(v.iter().map(|r| r.tap.as_deref().unwrap()).collect::<Vec<_>>(), ["open:https://github.com/a/b/pull/3", "open:https://github.com/a/b/issues/4", "open:https://github.com/a/b"]);
        let i = issues(&json!([{"title": "I", "number": 1, "html_url": "https://github.com/a/b/issues/1", "repository": {"full_name": "a/b"}}, {"title": "PR", "number": 2, "html_url": "x", "pull_request": {}}]));
        assert_eq!((i.len(), i[0].sub.as_str()), (1, "a/b#1"));
        let run = |s: &str, c: Value| failed("a/b", &json!({"workflow_runs": [{"id": 9, "name": "CI", "status": s, "conclusion": c}]}));
        assert_eq!(run("completed", json!("failure")).unwrap().tap.as_deref(), Some("rerun:a/b:9"));
        assert!(run("completed", json!("success")).is_none() && run("in_progress", json!(null)).is_none());
        assert!(failed("a/b", &json!({"workflow_runs": []})).is_none());
    }
}
