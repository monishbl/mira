//! Scores from ESPN's public scoreboards ("soccer/eng.1", "cricket/8048",
//! "basketball/nba"). ESPN doesn't document them; they need no key.

use super::{cfg, feed, json, row, span};
use crate::hub::Hub;
use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Utc};
use mira_proto::{Feed, FeedItem};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct SportsCfg {
    /// "soccer/eng.1"
    pub leagues: Vec<String>,
    /// Only matches of these teams (none: all).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub teams: Vec<String>,
}

/// (sorts by: live, next, over; the row)
fn game(e: &Value, teams: &[String], now: DateTime<Utc>) -> Option<((u8, i64), FeedItem)> {
    let c = &e["competitions"][0];
    let side = |home: &str| c["competitors"].as_array().and_then(|v| v.iter().find(|t| t["homeAway"].as_str() == Some(home)));
    let (h, a) = (side("home").or(c["competitors"].get(0))?, side("away").or(c["competitors"].get(1))?);
    let name = |t: &Value| ["shortDisplayName", "displayName", "name"].iter().find_map(|k| t["team"][*k].as_str()).unwrap_or("?").to_string();
    let full = |t: &Value| t["team"]["displayName"].as_str().unwrap_or_default().to_lowercase();
    let mine = |t: &String| [full(h), full(a), name(h).to_lowercase(), name(a).to_lowercase()].iter().any(|n| n.contains(&t.trim().to_lowercase()));
    if !teams.is_empty() && !teams.iter().any(mine) {
        return None;
    }
    let score = |t: &Value| t["score"].as_str().unwrap_or("").to_string();
    let st = e.get("status").filter(|s| !s.is_null()).unwrap_or(&c["status"]);
    let detail = st["type"]["shortDetail"].as_str().or(st["type"]["detail"].as_str()).unwrap_or("");
    let at = e["date"].as_str().and_then(|d| DateTime::parse_from_rfc3339(d).or_else(|_| DateTime::parse_from_str(&d.replace('Z', ":00+00:00"), "%Y-%m-%dT%H:%M:%S%:z")).ok()).map(|d| (d.with_timezone(&Utc) - now).num_seconds()).unwrap_or(0);
    let title = format!("{} – {}", name(h), name(a));
    let tap = e["links"].as_array().and_then(|l| l.iter().find_map(|l| l["href"].as_str())).filter(|l| l.starts_with("https://")).map(|l| format!("open:{l}"));
    let scores = format!("{} – {}", score(h), score(a));
    Some(match st["type"]["state"].as_str() {
        Some("in") => ((0, at), row(title, detail, scores, "red", tap)),
        Some("post") => ((2, -at), row(title, detail, scores, "", tap)),
        _ => ((1, at), row(title, "", if at > 0 { format!("in {}", span(at)) } else { "soon".into() }, "blue", tap)),
    })
}

/// "soccer/eng.1": two plain parts, nothing else gets into the address.
fn valid(league: &str) -> bool {
    let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) && !s.starts_with('.');
    league.split_once('/').is_some_and(|(s, l)| ok(s) && ok(l))
}

pub async fn scores(hub: Arc<Hub>) -> Result<Feed> {
    let c = cfg(&hub).sports.ok_or_else(|| anyhow!("No leagues chosen"))?;
    let ask = |l: &String| {
        let r = valid(l.trim()).then(|| hub.http.get(format!("https://site.api.espn.com/apis/site/v2/sports/{}/scoreboard", l.trim())));
        async move { json(r.ok_or_else(|| anyhow!("bad league"))?).await }
    };
    let got = futures::future::join_all(c.leagues.iter().take(10).map(ask)).await;
    if !got.is_empty() && got.iter().all(|r| r.is_err()) {
        bail!("No scores right now");
    }
    let now = Utc::now();
    let events = got.iter().flatten().flat_map(|v| v["events"].as_array().into_iter().flatten());
    let mut v: Vec<_> = events.filter_map(|e| game(e, &c.teams, now)).collect();
    v.sort_by_key(|(k, _)| *k);
    let live = v.iter().filter(|(k, _)| k.0 == 0).count();
    let status = match (v.len(), live) {
        (0, _) => "No matches now".into(),
        (_, 0) => String::new(),
        (_, n) => format!("{n} live"),
    };
    Ok(feed("Scores", status, v.into_iter().take(30).map(|(_, r)| r).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_live_match_and_a_coming_one() {
        let now = DateTime::parse_from_rfc3339("2026-12-25T12:00:00Z").unwrap().with_timezone(&Utc);
        let t = |ha: &str, n: &str, s: &str| json!({ "homeAway": ha, "score": s, "team": { "displayName": format!("{n} FC"), "shortDisplayName": n } });
        let e = |state: &str, date: &str| json!({ "date": date, "status": { "type": { "state": state, "shortDetail": "67'" } }, "competitions": [{ "competitors": [t("home", "Leeds", "2"), t("away", "Hull", "1")] }] });
        let (k, r) = game(&e("in", "2026-12-25T11:00Z"), &[], now).unwrap();
        assert_eq!((k.0, r.title.as_str(), r.sub.as_str(), r.trailing.as_str()), (0, "Leeds – Hull", "67'", "2 – 1"));
        let (k, r) = game(&e("pre", "2026-12-25T15:00Z"), &["leeds fc".into()], now).unwrap();
        assert_eq!((k.0, r.trailing.as_str()), (1, "in 3 h"));
        assert!(game(&e("in", "2026-12-25T11:00Z"), &["Arsenal".into()], now).is_none());
        assert!(valid("soccer/eng.1") && !valid("soccer") && !valid("a/../b") && !valid("a/b?c"));
    }
}
