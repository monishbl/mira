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
    /// `owner/name` repos whose default-branch CI is shown (feed `github:ci`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<String>,
}

/// Checked every 3 minutes, and only while a phone is connected.
const EVERY: Duration = Duration::from_secs(180);

/// `owner/name` with only the characters GitHub allows.
pub fn valid_repo(r: &str) -> bool {
    let ok = |s: &str| {
        !s.is_empty() && s.len() <= 100 && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    r.split_once('/').is_some_and(|(o, n)| ok(o) && ok(n) && !n.contains('/'))
}

/// The GraphQL query: PRs, plus one aliased `repository` per watched repo.
fn query(repos: &[String]) -> String {
    let mut q = QUERY.trim_end().strip_suffix('}').unwrap_or(QUERY).to_string();
    for (i, r) in repos.iter().filter(|r| valid_repo(r)).enumerate() {
        let (o, n) = r.split_once('/').unwrap();
        q.push_str(&format!(
            "  r{i}: repository(owner: \"{o}\", name: \"{n}\") {{ nameWithOwner url defaultBranchRef {{ name target {{ ... on Commit {{ messageHeadline committedDate statusCheckRollup {{ state }} }} }} }} }}\n"
        ));
    }
    q.push('}');
    q
}

/// CI of the watched repos: (feed, state per repo).
pub fn ci_feed(data: &Value, repos: &[String]) -> (Feed, HashMap<String, String>) {
    let mut items = Vec::new();
    let mut states = HashMap::new();
    let mut failing = 0;
    for (i, r) in repos.iter().filter(|r| valid_repo(r)).enumerate() {
        let v = &data[format!("r{i}")];
        if v.is_null() {
            items.push(FeedItem {
                title: r.clone(),
                sub: "not found (or no access)".into(),
                accent: "".into(),
                ..Default::default()
            });
            continue;
        }
        let b = &v["defaultBranchRef"];
        let c = &b["target"];
        let state = c["statusCheckRollup"]["state"].as_str().unwrap_or("");
        let (trailing, accent) = match state {
            "SUCCESS" => ("✓ passing", "green"),
            "FAILURE" | "ERROR" => {
                failing += 1;
                ("✗ failing", "red")
            }
            "PENDING" | "EXPECTED" => ("running", "blue"),
            _ => ("no checks", ""),
        };
        let name = v["nameWithOwner"].as_str().unwrap_or(r).to_string();
        states.insert(name.clone(), state.to_string());
        items.push(FeedItem {
            title: name,
            sub: format!(
                "{} · {}",
                b["name"].as_str().unwrap_or(""),
                c["messageHeadline"].as_str().unwrap_or("")
            ),
            trailing: trailing.into(),
            accent: accent.into(),
            tap: v["url"].as_str().map(|u| format!("open:{u}/actions")),
            image: None,
        });
    }
    let status = match failing {
        0 => format!("{} repos", items.len()),
        n => format!("{n} failing"),
    };
    (
        Feed {
            title: "CI".into(),
            status,
            items,
        },
        states,
    )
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

pub async fn token(cfg: &GithubCfg) -> Result<String> {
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
        .json(&json!({ "query": query(&cfg.repos) }))
        .timeout(Duration::from_secs(30))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    // A watched repo that doesn't resolve is an error next to good data.
    if let Some(e) = v["errors"].get(0).filter(|_| v["data"]["reviews"].is_null()) {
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

/// Polls every 3 minutes while a phone is connected (never otherwise);
/// toasts when one of your PRs' checks finish, and reports CI results of
/// watched repos to rules.
pub fn spawn(hub: Arc<Hub>) {
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        let mut phones = crate::dev::phones();
        let mut last_ci: Option<HashMap<String, String>> = None;
        let mut last_repo_ci: Option<HashMap<String, String>> = None;
        let mut last_poll: Option<(tokio::time::Instant, GithubCfg)> = None;
        loop {
            let cfg = cfg_rx.borrow_and_update().integrations.github.clone();
            let Some(cfg) = cfg else {
                hub.feeds.send_if_modified(|m| {
                    m.remove("github").is_some() | m.remove("github:ci").is_some()
                });
                last_ci = None;
                last_repo_ci = None;
                last_poll = None;
                let _ = cfg_rx.changed().await;
                continue;
            };
            if cfg.repos.is_empty() {
                hub.feeds.send_if_modified(|m| m.remove("github:ci").is_some());
                last_repo_ci = None;
            }
            // Nobody to show it to: wait for a phone (or a config change).
            if *phones.borrow_and_update() == 0 {
                tokio::select! {
                    Ok(()) = phones.changed() => {}
                    Ok(()) = cfg_rx.changed() => {}
                }
                continue;
            }
            // Fresh enough (a phone reconnecting soon after the last poll).
            if let Some((at, c)) = &last_poll
                && c == &cfg
                && at.elapsed() < EVERY
            {
                let wait = EVERY - at.elapsed();
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    Ok(()) = cfg_rx.changed() => {}
                    Ok(()) = phones.changed() => {}
                }
                continue;
            }
            last_poll = Some((tokio::time::Instant::now(), cfg.clone()));
            match fetch(&hub.http, &cfg).await {
                Ok(data) => {
                    if !cfg.repos.is_empty() {
                        let (feed, states) = ci_feed(&data, &cfg.repos);
                        if let Some(prev) = &last_repo_ci {
                            for (repo, state) in &states {
                                let was = prev.get(repo).map(String::as_str);
                                let done = match state.as_str() {
                                    "SUCCESS" => "success",
                                    "FAILURE" | "ERROR" => "failure",
                                    _ => continue,
                                };
                                if was.is_some_and(|w| w != state) {
                                    crate::rules::happen(crate::rules::Happening::Ci {
                                        repo: repo.clone(),
                                        state: done.into(),
                                    });
                                }
                            }
                        }
                        last_repo_ci = Some(states);
                        hub.set_feed("github:ci", feed);
                    }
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
                _ = tokio::time::sleep(EVERY) => {}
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

    #[test]
    fn watched_repos() {
        let repos = vec!["me/app".to_string(), "bad repo\"){".to_string(), "me/gone".to_string()];
        let q = query(&repos);
        assert!(q.contains(r#"r0: repository(owner: "me", name: "app")"#));
        assert!(q.contains(r#"r1: repository(owner: "me", name: "gone")"#));
        assert!(!q.contains("bad"));
        assert_eq!(q.matches('{').count(), q.matches('}').count());
        assert!(!valid_repo("a/b/c") && !valid_repo("nope") && valid_repo("rust-lang/rust.vim"));
        let data = json!({
            "r0": {"nameWithOwner": "me/app", "url": "https://github.com/me/app",
                "defaultBranchRef": {"name": "main", "target": {"messageHeadline": "Fix", "statusCheckRollup": {"state": "FAILURE"}}}},
            "r1": null
        });
        let (f, s) = ci_feed(&data, &repos);
        assert_eq!(f.status, "1 failing");
        assert_eq!(f.items[0].sub, "main · Fix");
        assert_eq!(f.items[0].tap.as_deref(), Some("open:https://github.com/me/app/actions"));
        assert_eq!(f.items[1].title, "me/gone");
        assert_eq!(s["me/app"], "FAILURE");
    }
}
