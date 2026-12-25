//! Who you follow: live channels on Twitch (signed in with a code on
//! twitch.tv) and new videos from your YouTube subscriptions (through the
//! Google sign-in).

use super::accounts::{self, Account, TWITCH};
use super::{cfg, feed, json, row};
use crate::feeds::streams::{compact, parse_rss, youtube_feed};
use crate::hub::Hub;
use anyhow::{Context, Result, bail};
use futures::StreamExt;
use mira_proto::Feed;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct TwitchUser {
    pub login: String,
    pub id: String,
}

impl TwitchUser {
    fn account(&self) -> Account {
        Account { provider: "twitch".into(), name: self.login.clone() }
    }
}

const DEVICE: &str = "https://id.twitch.tv/oauth2/device";
const GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// What the panel shows: the code to type and where. The sign-in then
/// finishes by itself (or times out).
#[derive(Serialize)]
pub struct Code {
    code: String,
    url: String,
}

/// Only the newest sign-in is waited for.
static WAITING: Mutex<Option<tokio::task::AbortHandle>> = Mutex::new(None);

pub async fn twitch_start(hub: Arc<Hub>) -> Result<Code> {
    let c = accounts::client_of(&hub, &TWITCH).context("Enter your Twitch client ID first")?;
    let v = accounts::ask(hub.http.post(DEVICE).form(&[("client_id", c.id.trim()), ("scopes", TWITCH.scopes)])).await?;
    let s = |k: &str| v[k].as_str().map(String::from).with_context(|| format!("Twitch sent no {k}"));
    let (device, out) = (s("device_code")?, Code { code: s("user_code")?, url: s("verification_uri")? });
    let every = Duration::from_secs(v["interval"].as_u64().unwrap_or(5).clamp(2, 30));
    let until = Instant::now() + Duration::from_secs(v["expires_in"].as_u64().unwrap_or(1800).min(1800));
    let t = tokio::spawn(async move {
        while Instant::now() < until {
            tokio::time::sleep(every).await;
            let form = [("client_id", c.id.trim()), ("scopes", TWITCH.scopes), ("device_code", device.as_str()), ("grant_type", GRANT)];
            match accounts::ask(hub.http.post(TWITCH.token).form(&form)).await {
                Ok(v) => {
                    match twitch_done(&hub, &v).await {
                        Ok(name) => hub.toast(format!("Twitch: {name} connected ✓")),
                        Err(e) => tracing::warn!("Twitch sign-in: {}", crate::net::explain(&e)),
                    }
                    return;
                }
                // Not yet, or the internet blinked: asked again.
                Err(e) if e.to_string().contains("authorization_pending") || e.is::<reqwest::Error>() => {}
                Err(e) => return tracing::warn!("Twitch sign-in: {}", crate::net::explain(&e)),
            }
        }
    });
    if let Some(old) = WAITING.lock().unwrap().replace(t.abort_handle()) {
        old.abort();
    }
    Ok(out)
}

async fn twitch_done(hub: &Arc<Hub>, v: &Value) -> Result<String> {
    let token = v["access_token"].as_str().context("no access token")?;
    let me = json(hub.http.get("https://id.twitch.tv/oauth2/validate").header("authorization", format!("OAuth {token}"))).await?;
    let user = TwitchUser { login: me["login"].as_str().context("no name")?.into(), id: me["user_id"].as_str().context("no id")?.into() };
    accounts::keep(hub, &user.account(), v).await?;
    let name = user.login.clone();
    hub.update_config(|c| {
        c.integrations.everyday.twitch = Some(user);
        true
    })?;
    Ok(name)
}

pub async fn twitch_out(hub: &Arc<Hub>) -> Result<()> {
    if let Some(u) = cfg(hub).twitch {
        accounts::forget(hub, &u.account()).await?;
    }
    hub.update_config(|c| c.integrations.everyday.twitch.take().is_some())
}

fn live_feed(v: &Value) -> Feed {
    let one = |s: &Value| {
        let login = s["user_login"].as_str()?;
        let sub = [s["game_name"].as_str().unwrap_or(""), s["title"].as_str().unwrap_or("")].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ");
        Some(row(s["user_name"].as_str().unwrap_or(login), sub, compact(s["viewer_count"].as_u64().unwrap_or(0)), "red", Some(format!("open:https://www.twitch.tv/{login}"))))
    };
    let rows: Vec<_> = v["data"].as_array().into_iter().flatten().filter_map(one).collect();
    let status = if rows.is_empty() { "Nobody you follow is live".into() } else { format!("{} live", rows.len()) };
    feed("Twitch: following", status, rows)
}

pub async fn twitch_live(hub: Arc<Hub>) -> Result<Feed> {
    let u = cfg(&hub).twitch.context("Twitch isn't connected")?;
    let c = accounts::client_of(&hub, &TWITCH).context("no Twitch client ID")?;
    let token = accounts::token(&hub, &u.account()).await?;
    let r = hub.http.get("https://api.twitch.tv/helix/streams/followed").query(&[("user_id", u.id.as_str()), ("first", "40")]);
    Ok(live_feed(&json(r.bearer_auth(token).header("client-id", c.id.trim())).await?))
}

// ---- YouTube ----------------------------------------------------------------------

/// Channels followed at most.
const CHANNELS: usize = 100;
/// (when, which account, their ids): the list of subscriptions, once a day.
static SUBS: Mutex<Option<(Instant, String, Vec<String>)>> = Mutex::new(None);

async fn subscriptions(hub: &Hub, a: &Account) -> Result<Vec<String>> {
    if let Some((at, who, v)) = &*SUBS.lock().unwrap()
        && *who == a.name
        && at.elapsed() < Duration::from_secs(24 * 3600)
    {
        return Ok(v.clone());
    }
    let token = accounts::token(hub, a).await?;
    let (mut ids, mut page) = (Vec::new(), String::new());
    while ids.len() < CHANNELS {
        let mut q = vec![("part", "snippet"), ("mine", "true"), ("maxResults", "50"), ("order", "relevance"), ("fields", "nextPageToken,items/snippet/resourceId/channelId")];
        if !page.is_empty() {
            q.push(("pageToken", &page));
        }
        let v = json(hub.http.get("https://www.googleapis.com/youtube/v3/subscriptions").query(&q).bearer_auth(&token)).await?;
        ids.extend(v["items"].as_array().into_iter().flatten().filter_map(|i| i["snippet"]["resourceId"]["channelId"].as_str().map(String::from)));
        match v["nextPageToken"].as_str() {
            Some(p) => page = p.into(),
            None => break,
        }
    }
    ids.truncate(CHANNELS);
    *SUBS.lock().unwrap() = Some((Instant::now(), a.name.clone(), ids.clone()));
    Ok(ids)
}

pub async fn youtube_new(hub: Arc<Hub>) -> Result<Feed> {
    let a = cfg(&hub).accounts.into_iter().find(|a| a.provider == "google").context("Google isn't connected")?;
    let ids = subscriptions(&hub, &a).await?;
    if ids.is_empty() {
        return Ok(feed("YouTube: subscriptions", "No subscriptions", vec![]));
    }
    // Each channel's public feed: costs nothing of Google's daily allowance.
    let get = |id: String| {
        let http = hub.http.clone();
        async move { http.get(format!("https://www.youtube.com/feeds/videos.xml?channel_id={id}")).timeout(Duration::from_secs(15)).send().await?.error_for_status()?.text().await }
    };
    let got: Vec<_> = futures::stream::iter(ids.into_iter().map(get)).buffer_unordered(6).collect().await;
    let all = got.len();
    let ok: Vec<String> = got.into_iter().filter_map(Result::ok).collect();
    if ok.is_empty() && all > 0 {
        bail!("YouTube isn't answering");
    }
    let mut f = youtube_feed(ok.iter().flat_map(|x| parse_rss(x).into_iter().take(3)).collect(), &Default::default());
    f.title = "YouTube: subscriptions".into();
    // Lists don't show them: not sent for nothing.
    f.items.truncate(30);
    f.items.iter_mut().for_each(|i| i.image = None);
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn who_is_live() {
        let f = live_feed(&json!({"data": [{"user_login": "ana", "user_name": "Ana", "game_name": "Chess", "title": "hi", "viewer_count": 1500}, {"user_login": "bo", "game_name": "", "title": "", "viewer_count": 3}]}));
        assert_eq!((f.status.as_str(), f.items[0].sub.as_str(), f.items[0].trailing.as_str()), ("2 live", "Chess · hi", "1.5k"));
        assert_eq!((f.items[1].title.as_str(), f.items[1].tap.as_deref()), ("bo", Some("open:https://www.twitch.tv/bo")));
        assert!(live_feed(&json!({})).items.is_empty());
    }
}
