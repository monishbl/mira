//! A Jellyfin server on the home network: what plays, with controls, and
//! what to watch (continue, next up, latest, every show), played on the
//! player you choose.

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

fn set<'a>(i: &'a Input, k: &str) -> &'a str {
    i.settings.get(k).map(|v| v.trim()).unwrap_or_default()
}

/// What this add-on remembers until Mira restarts or it's reloaded.
fn recall(k: &str) -> Option<Value> {
    serde_json::from_str(&var::get::<String>(k).ok()??).ok()
}

fn remember(k: &str, v: &Value) {
    let _ = var::set(k, v.to_string());
}

fn send(i: &Input, method: &str, path: &str, token: &str, body: Option<Value>) -> Result<HttpResponse, String> {
    let a = set(i, "address").trim_end_matches('/');
    let base = if a.contains("://") { a.to_string() } else { format!("http://{a}") };
    let token = if token.is_empty() { String::new() } else { format!(", Token=\"{token}\"") };
    let mut req = HttpRequest::new(format!("{base}{path}"))
        .with_method(method)
        .with_header("Authorization", format!("MediaBrowser Client=\"Mira\", Device=\"Mira\", DeviceId=\"mira-add-on\", Version=\"{}\"{token}", env!("CARGO_PKG_VERSION")));
    if body.is_some() {
        req = req.with_header("Content-Type", "application/json");
    }
    http::request(&req, body.map(|b| b.to_string())).map_err(|_| "Not reachable".to_string())
}

/// Signs in with name and password: (token, user id), kept for next time.
fn sign_in(i: &Input, again: bool) -> Result<(String, String), String> {
    // (another address, name or password: sign in anew)
    let who = json!([set(i, "address"), set(i, "user"), set(i, "password")]);
    let old = recall("login").filter(|l| l["who"] == who);
    let part = |l: &Value, k: &str| l[k].as_str().unwrap_or_default().to_string();
    if let Some(l) = &old {
        // Refused once: trying on would lock the account.
        if l["refused"] == true {
            return Err("Jellyfin refused that name or password".into());
        }
        if !again {
            return Ok((part(l, "token"), part(l, "user")));
        }
    }
    let res = send(i, "POST", "/Users/AuthenticateByName", "", Some(json!({ "Username": set(i, "user"), "Pw": set(i, "password") })))?;
    match res.status_code() {
        200..=299 => {}
        400 | 401 | 403 => {
            remember("login", &json!({ "who": who, "refused": true }));
            return Err("Jellyfin refused that name or password".into());
        }
        s => return Err(format!("Jellyfin answered {s}")),
    }
    let v = res.json::<Value>().map_err(|_| "That isn't a Jellyfin server".to_string())?;
    let (token, user) = (id(&v["AccessToken"]), id(&v["User"]["Id"]));
    let (Some(token), Some(user)) = (token, user) else { return Err("That isn't a Jellyfin server".into()) };
    remember("login", &json!({ "who": who, "token": token, "user": user }));
    Ok((token.into(), user.into()))
}

fn call(i: &Input, method: &str, path: &str) -> Result<HttpResponse, String> {
    let key = set(i, "key");
    if set(i, "address").is_empty() || (key.is_empty() && set(i, "user").is_empty()) {
        return Err("Set the address, and a user name and password or an API key, in the panel".into());
    }
    let mut res = if key.is_empty() { send(i, method, path, &sign_in(i, false)?.0, None)? } else { send(i, method, path, key, None)? };
    // The sign-in ended (the server was reset, or signed Mira out).
    if key.is_empty() && res.status_code() == 401 {
        res = send(i, method, path, &sign_in(i, true)?.0, None)?;
    }
    match res.status_code() {
        200..=299 => Ok(res),
        401 | 403 if key.is_empty() => Err("Jellyfin doesn't allow this user that".into()),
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
    let can = |c: &str| s["SupportedCommands"].as_array().is_some_and(|l| l.iter().any(|x| x == c));
    if can("VolumeUp") && can("VolumeDown") {
        let now = s["PlayState"]["VolumeLevel"].as_u64().map(|l| format!("{l} %")).unwrap_or_default();
        for (name, action) in [("Volume up", "louder"), ("Volume down", "quieter")] {
            v.push(json!({ "title": name, "trailing": now, "action": action, "args": { "session": session } }));
        }
    }
    if can("ToggleMute") {
        let name = if s["PlayState"]["IsMuted"] == true { "Unmute" } else { "Mute" };
        v.push(json!({ "title": name, "action": "mute", "args": { "session": session } }));
    }
    v
}

const SESSIONS: &str = "/Sessions?activeWithinSeconds=600";

/// This user's players that take commands and show video, the one to use
/// first: the chosen one while it's open, else the one used last.
fn players(all: &Value, user: &str) -> Vec<Value> {
    let video = |s: &&Value| s["UserId"].as_str() == Some(user) && s["SupportsRemoteControl"] == true && s["PlayableMediaTypes"].as_array().is_some_and(|m| m.iter().any(|t| t == "Video"));
    let mut open: Vec<Value> = all.as_array().into_iter().flatten().filter(video).filter(|s| id(&s["Id"]).is_some()).cloned().collect();
    let chosen = recall("player").unwrap_or_default();
    // (times are ISO, so they sort as text)
    open.sort_by_key(|s| std::cmp::Reverse((s["Id"] == chosen, s["LastActivityDate"].as_str().unwrap_or_default().to_string())));
    open
}

fn choose(i: &Input) -> Res<(String, Vec<Value>)> {
    let open = players(&get(i, SESSIONS)?, &user(i)?);
    let rows = open.iter().enumerate().map(|(n, s)| {
        let text = |k: &str| s[k].as_str().unwrap_or_default();
        json!({
            "title": text("DeviceName"),
            "sub": title(&s["NowPlayingItem"]).unwrap_or_else(|| text("Client").to_string()),
            "trailing": if n == 0 { "in use" } else { "" },
            "accent": if n == 0 { "green" } else { "" },
            "action": "choose",
            "args": { "session": s["Id"] },
        })
    });
    let rows: Vec<Value> = rows.collect();
    Ok((if rows.is_empty() { "none open".into() } else { String::new() }, rows))
}

const PAGE: u64 = 40;

/// Shows, a show's seasons, or a season's episodes: where `browse` led.
fn shows(i: &Input) -> Res<(String, Vec<Value>)> {
    let at = recall("at").unwrap_or_default();
    let from = at["from"].as_u64().unwrap_or(0);
    let page = format!("startIndex={from}&limit={PAGE}");
    let u = user(i)?;
    let go = |title: &str, args: Value| json!({ "title": title, "accent": "blue", "action": "browse", "args": args });
    let mut out = Vec::new();
    let (name, list) = match (id(&at["show"]), id(&at["season"])) {
        (Some(show), Some(season)) => {
            out.push(go(&format!("‹ {}", at["name"].as_str().unwrap_or("Seasons")), json!({ "show": show, "name": at["name"] })));
            (at["part"].as_str().unwrap_or("Episodes").to_string(), get(i, &format!("/Shows/{show}/Episodes?userId={u}&seasonId={season}&{page}"))?)
        }
        (Some(show), None) => {
            out.push(go("‹ All shows", json!({})));
            (at["name"].as_str().unwrap_or("Seasons").to_string(), get(i, &format!("/Shows/{show}/Seasons?userId={u}"))?)
        }
        _ => ("Shows".to_string(), get(i, &format!("/Items?userId={u}&recursive=true&includeItemTypes=Series&sortBy=SortName&{page}"))?),
    };
    let turn = |to: u64| {
        let mut a = if at.is_object() { at.clone() } else { json!({}) };
        a["from"] = to.into();
        a
    };
    if from > 0 {
        out.push(go("‹ Earlier ones", turn(from.saturating_sub(PAGE))));
    }
    for item in list["Items"].as_array().into_iter().flatten() {
        let (Some(name), Some(it)) = (item["Name"].as_str(), id(&item["Id"])) else { continue };
        let left = item["UserData"]["UnplayedItemCount"].as_u64().unwrap_or(0);
        let left = if left > 0 { format!("{left} to watch") } else { "watched".into() };
        out.push(match (id(&at["show"]), id(&at["season"])) {
            (Some(_), Some(_)) => match episode(item) {
                Some(row) => row,
                None => continue,
            },
            (Some(show), None) => json!({ "title": name, "trailing": left, "action": "browse", "args": { "show": show, "name": at["name"], "season": it, "part": name } }),
            _ => json!({ "title": name, "sub": year(item), "trailing": left, "action": "browse", "args": { "show": it, "name": name } }),
        });
    }
    // (seasons come all at once)
    if (id(&at["show"]).is_none() || id(&at["season"]).is_some()) && list["TotalRecordCount"].as_u64().is_some_and(|n| n > from + PAGE) {
        out.push(go("More ›", turn(from + PAGE)));
    }
    Ok((name, out))
}

fn year(item: &Value) -> String {
    item["ProductionYear"].as_u64().map(|y| y.to_string()).unwrap_or_default()
}

/// An episode in its season's list: "5. Its name".
fn episode(item: &Value) -> Option<Value> {
    let mut row = watchable(item)?;
    let name = item["Name"].as_str()?;
    row["title"] = item["IndexNumber"].as_u64().map_or(name.to_string(), |n| format!("{n}. {name}")).into();
    row["sub"] = if row["accent"] == "blue" { row["sub"].take() } else { "".into() };
    if item["UserData"]["Played"] == true {
        row["trailing"] = "watched".into();
    }
    Some(row)
}

fn user(i: &Input) -> Res<String> {
    if set(i, "key").is_empty() && !set(i, "user").is_empty() {
        return sign_in(i, false).map(|(_, u)| u);
    }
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
    Ok((name, list.as_array().into_iter().flatten().filter_map(watchable).collect()))
}

/// A film or episode: tapped, it plays from where it was left.
fn watchable(item: &Value) -> Option<Value> {
    let (long, at) = (secs(&item["RunTimeTicks"]), secs(&item["UserData"]["PlaybackPositionTicks"]));
    Some(json!({
        "title": title(item)?,
        "sub": if at > 0 { format!("{} left", minutes(long.saturating_sub(at))) } else { year(item) },
        "trailing": if at > 0 || long == 0 { String::new() } else { minutes(long) },
        "accent": if at > 0 { "blue" } else { "" },
        "action": "play",
        "args": { "item": id(&item["Id"])?, "at": item["UserData"]["PlaybackPositionTicks"].as_u64().unwrap_or(0) },
    }))
}

fn show(title: &str, r: Res<(String, Vec<Value>)>) -> Value {
    match r {
        Ok((value, items)) => json!({ "title": title, "value": value, "items": items }),
        Err(e) => json!({ "title": title, "value": e, "items": [] }),
    }
}

/// What plays, with the buttons of the player in use (or the only one).
fn playing(i: &Input) -> Res<(String, Vec<Value>)> {
    let all = get(i, SESSIONS)?;
    let mut busy: Vec<&Value> = all.as_array().into_iter().flatten().filter(|s| !rows(s).is_empty()).collect();
    let chosen = recall("player").unwrap_or_default();
    busy.sort_by_key(|s| s["Id"] != chosen);
    let whole = busy.len() == 1 || busy.first().is_some_and(|s| s["Id"] == chosen);
    let items = busy.iter().enumerate().flat_map(|(n, s)| rows(s).into_iter().take(if n == 0 && whole { 20 } else { 1 })).collect();
    Ok((if busy.is_empty() { "nothing playing".into() } else { format!("{} playing", busy.len()) }, items))
}

#[plugin_fn]
pub fn widget(Json(i): Json<Input>) -> FnResult<Json<Value>> {
    Ok(Json(match i.widget.as_str() {
        "playing" => show("Jellyfin", playing(&i)),
        "players" => show("Play on", choose(&i)),
        "shows" => match shows(&i) {
            Ok((name, items)) => show(&name, Ok((if items.is_empty() { "nothing here".into() } else { String::new() }, items))),
            // Not stuck in a show that is gone.
            Err(e) if recall("at").is_some_and(|a| a["show"].is_string()) => {
                show("Shows", Ok((e, vec![json!({ "title": "‹ All shows", "accent": "blue", "action": "browse", "args": {} })])))
            }
            Err(e) => show("Shows", Err(e)),
        },
        _ => match library(&i) {
            Ok((name, items)) => show(name, Ok((if items.is_empty() { "nothing here".into() } else { String::new() }, items))),
            Err(e) => show("Jellyfin", Err(e)),
        },
    }))
}

/// Starts an item where it was left, on this user's player in use (never on
/// somebody else's).
fn play(i: &Input) -> Res<String> {
    let item = id(&i.args["item"]).ok_or("Unknown item")?;
    let at = i.args["at"].as_u64().unwrap_or(0);
    let open = players(&get(i, SESSIONS)?, &user(i)?);
    let s = open.first().ok_or("Open Jellyfin on the PC or TV first, then tap again")?;
    let session = id(&s["Id"]).ok_or("Unknown player")?;
    call(i, "POST", &format!("/Sessions/{session}/Playing?playCommand=PlayNow&itemIds={item}&startPositionTicks={at}"))?;
    Ok(format!("Playing on {}", s["DeviceName"].as_str().unwrap_or("your player")))
}

/// Jumps from where it is now.
fn jump(i: &Input, session: &str, by: i64) -> Res<()> {
    let all = get(i, SESSIONS)?;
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
    let command = |cmd: &str| {
        let s = id(&i.args["session"]).ok_or("Unknown player")?;
        call(&i, "POST", &format!("/Sessions/{s}/Command/{cmd}")).map(|_| String::new())
    };
    let jump = |by| jump(&i, id(&i.args["session"]).ok_or("Unknown player")?, by).map(|_| String::new());
    let r = match i.action.as_str() {
        "pause" => press("PlayPause"),
        "stop" => press("Stop"),
        "next" => press("NextTrack"),
        "previous" => press("PreviousTrack"),
        "back" => jump(-10),
        "forward" => jump(30),
        "louder" => command("VolumeUp"),
        "quieter" => command("VolumeDown"),
        "mute" => command("ToggleMute"),
        "play" => play(&i),
        "choose" => id(&i.args["session"]).ok_or("Unknown player".to_string()).map(|s| {
            remember("player", &s.into());
            String::new()
        }),
        // (its ids are checked where they're used)
        "browse" => {
            remember("at", &i.args);
            Ok(String::new())
        }
        _ => Err("Unknown action".into()),
    };
    Ok(Json(match r {
        Ok(m) if m.is_empty() => json!({}),
        Ok(m) | Err(m) => json!({ "message": m }),
    }))
}
