//! Example Mira plugin: GitHub repository stats.
//!
//! Exports `widget` (returns a card) and `action` (returns a URL to open).
//! Build: cargo build --release --target wasm32-unknown-unknown
//! Install: copy target/wasm32-unknown-unknown/release/*.wasm as
//! `plugin.wasm` next to `mira-plugin.json` in ~/.config/mira/plugins/github-repo/

use extism_pdk::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Input {
    #[serde(default)]
    settings: BTreeMap<String, String>,
    #[serde(default)]
    action: String,
}

#[derive(Serialize)]
struct Card {
    title: String,
    value: String,
    sub: String,
}

#[derive(Serialize)]
struct ActionResult {
    open: Option<String>,
    message: Option<String>,
}

fn repo(i: &Input) -> String {
    i.settings.get("repo").filter(|r| r.contains('/')).cloned().unwrap_or_else(|| "rust-lang/rust".into())
}

fn short(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}k", n as f64 / 1e3),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

#[plugin_fn]
pub fn widget(Json(i): Json<Input>) -> FnResult<Json<Card>> {
    let repo = repo(&i);
    let req = HttpRequest::new(format!("https://api.github.com/repos/{repo}"))
        .with_header("User-Agent", "mira-plugin")
        .with_header("Accept", "application/vnd.github+json");
    let res = http::request::<()>(&req, None)?;
    if res.status_code() != 200 {
        return Ok(Json(Card { title: repo, value: "—".into(), sub: format!("GitHub said {}", res.status_code()) }));
    }
    let v: serde_json::Value = res.json()?;
    let n = |k: &str| v[k].as_u64().unwrap_or(0);
    Ok(Json(Card {
        title: repo,
        value: format!("★ {}", short(n("stargazers_count"))),
        sub: format!("{} forks · {} open issues", short(n("forks_count")), short(n("open_issues_count"))),
    }))
}

#[plugin_fn]
pub fn action(Json(i): Json<Input>) -> FnResult<Json<ActionResult>> {
    let repo = repo(&i);
    Ok(Json(match i.action.as_str() {
        "open" => ActionResult { open: Some(format!("https://github.com/{repo}")), message: Some(format!("Opening {repo}")) },
        other => ActionResult { open: None, message: Some(format!("Unknown action {other}")) },
    }))
}
