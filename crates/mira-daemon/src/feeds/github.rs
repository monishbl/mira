//! GitHub (E5): pull requests waiting for your review and your own open
//! PRs with their CI state. Uses a token from the config, or the `gh` CLI's
//! login when none is set.

use crate::hub::Hub;
use anyhow::{Context, Result, anyhow};
use mira_proto::{Feed, FeedItem};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tracing::warn;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct GithubCfg {
    /// Personal access token; empty = use `gh auth token`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
}

const QUERY: &str = r#"query {
  reviews: search(query: "is:open is:pr review-requested:@me archived:false", type: ISSUE, first: 15) {
    nodes { ... on PullRequest { title url number repository { nameWithOwner } author { login } } }
  }
  mine: search(query: "is:open is:pr author:@me archived:false", type: ISSUE, first: 15) {
    nodes { ... on PullRequest { title url number isDraft reviewDecision repository { nameWithOwner }
      commits(last: 1) { nodes { commit { statusCheckRollup { state } } } } } }
  }
}"#;

async fn token(cfg: &GithubCfg) -> Result<String> {
    if !cfg.token.is_empty() {
        return Ok(cfg.token.clone());
    }
    let out = tokio::process::Command::new("gh")
        .args(["auth", "token"])
        .output()
        .await
        .context("no token set and the gh CLI isn't installed")?;
    let t = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if t.is_empty() {
        return Err(anyhow!("no token set and `gh auth login` hasn't been run"));
    }
    Ok(t)
}

pub async fn fetch(http: &crate::net::Net, cfg: &GithubCfg) -> Result<Value> {
    let v: Value = http
        .post("https://api.github.com/graphql")
        .bearer_auth(token(cfg).await?)
        .header("user-agent", "mira")
        .json(&json!({ "query": QUERY }))
        .timeout(Duration::from_secs(30))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if let Some(e) = v["errors"].get(0) {
        return Err(anyhow!(
            "{}",
            e["message"].as_str().unwrap_or("GitHub error")
        ));
    }
    Ok(v["data"].clone())
}

/// (feed, CI state per PR url).
pub fn to_feed(data: &Value) -> (Feed, HashMap<String, String>) {
    let mut items = Vec::new();
    let mut ci = HashMap::new();
    let reviews = data["reviews"]["nodes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for pr in &reviews {
        let Some(url) = pr["url"].as_str() else {
            continue;
        };
        items.push(FeedItem {
            title: pr["title"].as_str().unwrap_or("").into(),
            sub: format!(
                "Review requested · {}#{} · {}",
                pr["repository"]["nameWithOwner"].as_str().unwrap_or(""),
                pr["number"],
                pr["author"]["login"].as_str().unwrap_or("")
            ),
            trailing: "review".into(),
            accent: "orange".into(),
            tap: Some(format!("open:{url}")),
            image: None,
        });
    }
    for pr in data["mine"]["nodes"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        let Some(url) = pr["url"].as_str() else {
            continue;
        };
        let state = pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"]
            .as_str()
            .unwrap_or("");
        ci.insert(url.to_string(), state.to_string());
        let (trailing, accent) = match state {
            "SUCCESS" => ("✓ checks", "green"),
            "FAILURE" | "ERROR" => ("✗ checks", "red"),
            "PENDING" | "EXPECTED" => ("running", "blue"),
            _ => ("", ""),
        };
        let review = match pr["reviewDecision"].as_str() {
            Some("APPROVED") => " · approved",
            Some("CHANGES_REQUESTED") => " · changes requested",
            _ => "",
        };
        let draft = if pr["isDraft"].as_bool() == Some(true) {
            " · draft"
        } else {
            ""
        };
        items.push(FeedItem {
            title: pr["title"].as_str().unwrap_or("").into(),
            sub: format!(
                "{}#{}{draft}{review}",
                pr["repository"]["nameWithOwner"].as_str().unwrap_or(""),
                pr["number"]
            ),
            trailing: trailing.into(),
            accent: accent.into(),
            tap: Some(format!("open:{url}")),
            image: None,
        });
    }
    let status = match reviews.len() {
        0 => format!("{} open PRs", items.len()),
        n => format!("{n} to review"),
    };
    (
        Feed {
            title: "GitHub".into(),
            status,
            items,
        },
        ci,
    )
}

/// Polls every 2 minutes; toasts when one of your PRs' checks finish.
pub fn spawn(hub: Arc<Hub>) {
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        let mut last_ci: Option<HashMap<String, String>> = None;
        loop {
            let cfg = hub.config.borrow().integrations.github.clone();
            let Some(cfg) = cfg else {
                hub.feeds.send_if_modified(|m| m.remove("github").is_some());
                last_ci = None;
                let _ = cfg_rx.changed().await;
                continue;
            };
            if hub.offline() {
                hub.set_feed_offline("github", "GitHub", false);
                last_ci = None;
                let _ = cfg_rx.changed().await;
                continue;
            }
            match fetch(&hub.http, &cfg).await {
                Ok(data) => {
                    let (feed, ci) = to_feed(&data);
                    if let Some(prev) = &last_ci {
                        for (url, state) in &ci {
                            let was = prev.get(url).map(String::as_str);
                            if matches!(was, Some("PENDING" | "EXPECTED"))
                                && (state == "SUCCESS" || state == "FAILURE")
                            {
                                let title = feed
                                    .items
                                    .iter()
                                    .find(|i| i.tap.as_deref() == Some(&format!("open:{url}")))
                                    .map(|i| i.title.clone())
                                    .unwrap_or_default();
                                hub.toast(format!(
                                    "{} {title}",
                                    if state == "SUCCESS" {
                                        "✓ Checks passed:"
                                    } else {
                                        "✗ Checks failed:"
                                    }
                                ));
                            }
                        }
                    }
                    last_ci = Some(ci);
                    hub.set_feed("github", feed);
                }
                Err(e) => {
                    warn!("github: {e:#}");
                    hub.set_feed(
                        "github",
                        Feed {
                            title: "GitHub".into(),
                            status: format!("{e:#}"),
                            items: vec![],
                        },
                    );
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(120)) => {}
                Ok(()) = cfg_rx.changed() => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_feed() {
        let data = json!({
            "reviews": {"nodes": [{"title": "Fix bug", "url": "https://github.com/a/b/pull/1", "number": 1,
                "repository": {"nameWithOwner": "a/b"}, "author": {"login": "sam"}}]},
            "mine": {"nodes": [{"title": "Feature", "url": "https://github.com/a/b/pull/2", "number": 2, "isDraft": false,
                "reviewDecision": "APPROVED", "repository": {"nameWithOwner": "a/b"},
                "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]}}]}
        });
        let (f, ci) = to_feed(&data);
        assert_eq!(f.status, "1 to review");
        assert_eq!(f.items[0].accent, "orange");
        assert_eq!(f.items[1].sub, "a/b#2 · approved");
        assert_eq!(f.items[1].accent, "red");
        assert_eq!(ci["https://github.com/a/b/pull/2"], "FAILURE");
    }
}
