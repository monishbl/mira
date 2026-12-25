//! A Jellyfin server on the home network: what plays, with controls, and
//! what to watch next, played on the player that's open.

use extism_pdk::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Input {
    #[serde(default)]
    settings: BTreeMap<String, String>,
    #[serde(default)]
    widget: String,
    #[serde(default)]
    action: String,
    #[serde(default)]
    args: Value,
}

fn call(i: &Input, method: &str, path: &str) -> Result<HttpResponse, String> {
    let get = |k: &str| i.settings.get(k).map(|v| v.trim().trim_end_matches('/')).unwrap_or_default();
    let (a, key) = (get("address"), get("key"));
    if a.is_empty() || key.is_empty() {
        return Err("Set the address and API key in the panel".into());
    }
    let base = if a.contains("://") { a.to_string() } else { format!("http://{a}") };
    let req = HttpRequest::new(format!("{base}{path}")).with_method(method).with_header("Authorization", format!("MediaBrowser Token=\"{key}\""));
    let res = http::request::<()>(&req, None).map_err(|_| "Not reachable".to_string())?;
    match res.status_code() {
        200..=299 => Ok(res),
        401 | 403 => Err("Jellyfin refused the API key".into()),
        s => Err(format!("Jellyfin answered {s}")),
    }
}

type Res<T> = Result<T, String>;

/// `new`, or `old` on servers before 10.9.
fn either(i: &Input, new: &str, old: &str) -> Res<Value> {
    get(i, new).or_else(|e| if [" 400", " 404", " 405"].iter().any(|c| e.ends_with(c)) { get(i, old) } else { Err(e) })
}

fn get(i: &Input, path: &str) -> Res<Value> {
    call(i, "GET", path)?.json::<Value>().map_err(|_| "That isn't a Jellyfin server".to_string())
}

/// Ids are hex: nothing else goes into an address.
fn id(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// "The Show S2·E5: Its name", or a film's name.
fn title(item: &Value) -> Option<String> {
    let name = item["Name"].as_str()?;
    let Some(series) = item["SeriesName"].as_str() else { return Some(name.to_string()) };
    Some(match (item["ParentIndexNumber"].as_u64(), item["IndexNumber"].as_u64()) {
        (Some(s), Some(e)) => format!("{series} S{s}·E{e}: {name}"),
        _ => format!("{series}: {name}"),
    })
}

fn secs(ticks: &Value) -> u64 {
    ticks.as_u64().unwrap_or(0) / 10_000_000
}

fn minutes(s: u64) -> String {
    match s / 60 {
        0 => "under a minute".into(),
        m if m >= 60 => format!("{} h {} min", m / 60, m % 60),
        m => format!("{m} min"),
    }
}

/// What plays in a session, then its buttons.
fn rows(s: &Value) -> Vec<Value> {
    let item = &s["NowPlayingItem"];
    let (Some(title), Some(session)) = (title(item), id(&s["Id"])) else { return Vec::new() };
    let paused = s["PlayState"]["IsPaused"] == true;
    let left = secs(&item["RunTimeTicks"]).saturating_sub(secs(&s["PlayState"]["PositionTicks"]));
    let text = |k: &str| s[k].as_str().unwrap_or_default();
    let mut v = vec![json!({
        "title": title,
        "sub": format!("{} · {}", text("UserName"), text("DeviceName")),
        "trailing": if paused { "paused".into() } else { format!("{} left", minutes(left)) },
        "accent": if paused { "" } else { "green" },
        "action": "pause",
        "args": { "session": session },
    })];
    let mut button = |name: &str, action: &str| v.push(json!({ "title": name, "action": action, "args": { "session": session } }));
    button("Back 10 seconds", "back");
    button("Forward 30 seconds", "forward");
    if item["Type"] == "Episode" {
        button("Previous episode", "previous");
        button("Next episode", "next");
    }
    button("Stop", "stop");
    v
}

fn user(i: &Input) -> Res<String> {
    let want = i.settings.get("user").map(|s| s.trim()).unwrap_or_default();
    let all = get(i, "/Users")?;
    let mut all = all.as_array().into_iter().flatten().filter(|u| u["Policy"]["IsDisabled"] != true);
    all.find(|u| want.is_empty() || u["Name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(want)))
        .and_then(|u| id(&u["Id"]))
        .map(String::from)
        .ok_or_else(|| if want.is_empty() { "No user there".into() } else { format!("No user called {want}") })
}

fn library(i: &Input) -> Res<(&'static str, Vec<Value>)> {
    let u = user(i)?;
    let (name, list) = match i.widget.as_str() {
        "continue" => ("Continue watching", either(i, &format!("/UserItems/Resume?userId={u}&limit=20&mediaTypes=Video"), &format!("/Users/{u}/Items/Resume?limit=20&mediaTypes=Video"))?["Items"].take()),
        "next" => ("Next up", get(i, &format!("/Shows/NextUp?userId={u}&limit=20"))?["Items"].take()),
        _ => ("Latest", {
            let q = "limit=20&groupItems=false&includeItemTypes=Movie,Episode";
            either(i, &format!("/Items/Latest?userId={u}&{q}"), &format!("/Users/{u}/Items/Latest?{q}"))?
        }),
    };
    let rows = list.as_array().into_iter().flatten().filter_map(|item| {
        let (long, at) = (secs(&item["RunTimeTicks"]), secs(&item["UserData"]["PlaybackPositionTicks"]));
        let year = item["ProductionYear"].as_u64().map(|y| y.to_string()).unwrap_or_default();
        Some(json!({
            "title": title(item)?,
            "sub": if at > 0 { format!("{} left", minutes(long.saturating_sub(at))) } else { year },
            "trailing": if at > 0 || long == 0 { String::new() } else { minutes(long) },
            "accent": if at > 0 { "blue" } else { "" },
            "action": "play",
            "args": { "item": id(&item["Id"])?, "at": item["UserData"]["PlaybackPositionTicks"].as_u64().unwrap_or(0) },
        }))
    });
    Ok((name, rows.collect()))
}

#[plugin_fn]
pub fn widget(Json(i): Json<Input>) -> FnResult<Json<Value>> {
    if i.widget != "playing" {
        return Ok(Json(match library(&i) {
            Ok((name, items)) => json!({ "title": name, "value": if items.is_empty() { "nothing here" } else { "" }, "items": items }),
            Err(e) => json!({ "title": "Jellyfin", "value": e, "items": [] }),
        }));
    }
    Ok(Json(match get(&i, "/Sessions?activeWithinSeconds=600") {
        Ok(l) => {
            let each: Vec<Vec<Value>> = l.as_array().into_iter().flatten().map(rows).filter(|r| !r.is_empty()).collect();
            let value = if each.is_empty() { "nothing playing".into() } else { format!("{} playing", each.len()) };
            // Several at once: just what plays, no buttons.
            let one = each.len() == 1;
            let items: Vec<Value> = each.into_iter().flat_map(|r| r.into_iter().take(if one { 9 } else { 1 })).collect();
            json!({ "title": "Jellyfin", "value": value, "items": items })
        }
        Err(e) => json!({ "title": "Jellyfin", "value": e, "items": [] }),
    }))
}

/// Starts an item where it was left, on the player this user used last
/// (never on somebody else's).
fn play(i: &Input) -> Res<String> {
    let item = id(&i.args["item"]).ok_or("Unknown item")?;
    let at = i.args["at"].as_u64().unwrap_or(0);
    let u = user(i)?;
    let all = get(i, "/Sessions?activeWithinSeconds=600")?;
    let video = |s: &&Value| s["UserId"].as_str() == Some(&u) && s["SupportsRemoteControl"] == true && s["PlayableMediaTypes"].as_array().is_some_and(|m| m.iter().any(|t| t == "Video"));
    let mut open: Vec<&Value> = all.as_array().into_iter().flatten().filter(video).collect();
    // (times are ISO, so they sort as text)
    open.sort_by_key(|s| s["LastActivityDate"].as_str().unwrap_or_default());
    let s = open.last().ok_or("Open Jellyfin on the PC or TV first, then tap again")?;
    let session = id(&s["Id"]).ok_or("Unknown player")?;
    call(i, "POST", &format!("/Sessions/{session}/Playing?playCommand=PlayNow&itemIds={item}&startPositionTicks={at}"))?;
    Ok(format!("Playing on {}", s["DeviceName"].as_str().unwrap_or("your player")))
}

/// Jumps from where it is now.
fn jump(i: &Input, session: &str, by: i64) -> Res<()> {
    let all = get(i, "/Sessions?activeWithinSeconds=600")?;
    let s = all.as_array().into_iter().flatten().find(|s| s["Id"] == session).ok_or("That player is closed")?;
    let to = s["PlayState"]["PositionTicks"].as_i64().unwrap_or(0).saturating_add(by * 10_000_000).max(0);
    call(i, "POST", &format!("/Sessions/{session}/Playing/Seek?seekPositionTicks={to}")).map(|_| ())
}

#[plugin_fn]
pub fn action(Json(i): Json<Input>) -> FnResult<Json<Value>> {
    let press = |cmd: &str| {
        let s = id(&i.args["session"]).ok_or("Unknown player")?;
        call(&i, "POST", &format!("/Sessions/{s}/Playing/{cmd}")).map(|_| String::new())
    };
    let jump = |by| jump(&i, id(&i.args["session"]).ok_or("Unknown player")?, by).map(|_| String::new());
    let r = match i.action.as_str() {
        "pause" => press("PlayPause"),
        "stop" => press("Stop"),
        "next" => press("NextTrack"),
        "previous" => press("PreviousTrack"),
        "back" => jump(-10),
        "forward" => jump(30),
        "play" => play(&i),
        _ => Err("Unknown action".into()),
    };
    Ok(Json(match r {
        Ok(m) if m.is_empty() => json!({}),
        Ok(m) | Err(m) => json!({ "message": m }),
    }))
}
