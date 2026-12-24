//! Philips Hue rooms and scenes, over the bridge's own API on the home
//! network (version 1, plain HTTP).
//!
//! Connecting: the user presses the round button on the bridge, then taps
//! "Connect"; the bridge hands out a key, which Mira saves as a setting.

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

fn setting<'a>(i: &'a Input, key: &str) -> &'a str {
    i.settings.get(key).map(|a| a.trim().trim_end_matches('/')).unwrap_or_default()
}

/// The bridge says what's wrong in a 200 answer: `[{"error": {…}}]`.
fn call(i: &Input, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    let a = setting(i, "address");
    if a.is_empty() {
        return Err("Set the bridge's address in the panel".into());
    }
    let base = if a.contains("://") { a.to_string() } else { format!("http://{a}") };
    let req = HttpRequest::new(format!("{base}/api{path}")).with_method(method).with_header("Content-Type", "application/json");
    let res = http::request(&req, body.map(|b| b.to_string())).map_err(|_| "Not reachable. (A Hue Bridge Pro only takes encrypted connections, which this add-on can't make yet.)".to_string())?;
    if res.status_code() != 200 {
        return Err(format!("The bridge answered {}", res.status_code()));
    }
    let v: Value = res.json().map_err(|_| "That isn't a Hue bridge".to_string())?;
    match v[0]["error"]["type"].as_u64() {
        None => Ok(v),
        Some(1) => Err("The bridge forgot Mira. Connect it again.".into()),
        Some(101) => Err("Press the round button on the bridge, then tap again.".into()),
        Some(_) => Err(v[0]["error"]["description"].as_str().unwrap_or("The bridge refused").to_string()),
    }
}

fn keyed(i: &Input, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    call(i, method, &format!("/{}{path}", setting(i, "key")), body)
}

/// Rooms and zones by name: (id, group).
fn groups(v: &Value) -> Vec<(&String, &Value)> {
    let mut l: Vec<_> = v.as_object().into_iter().flatten().filter(|(_, g)| g["type"] == "Room" || g["type"] == "Zone").collect();
    l.sort_by_key(|(_, g)| g["name"].as_str().unwrap_or_default().to_lowercase());
    l
}

fn rooms(v: &Value) -> Vec<Value> {
    groups(v)
        .into_iter()
        .map(|(id, g)| {
            let on = g["state"]["any_on"] == true;
            let some = on && g["state"]["all_on"] != true;
            let pct = (g["action"]["bri"].as_u64().unwrap_or(0) * 100).div_ceil(254);
            json!({
                "title": g["name"], "sub": if some { "some lights on" } else { "" },
                "trailing": if !on { "off".to_string() } else if pct > 0 { format!("{pct}%") } else { "on".into() },
                "accent": if on { "orange" } else { "" },
                "action": "room", "args": { "id": id, "on": !on },
            })
        })
        .collect()
}

fn scenes(scenes: &Value, gs: &Value) -> Vec<Value> {
    let mut l: Vec<(String, String, String, String)> = scenes
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(id, s)| {
            let g = s["group"].as_str()?;
            Some((gs[g]["name"].as_str()?.to_string(), s["name"].as_str()?.to_string(), id.clone(), g.to_string()))
        })
        .collect();
    l.sort();
    l.into_iter().map(|(room, name, id, g)| json!({ "title": name, "sub": room, "action": "scene", "args": { "id": id, "group": g } })).collect()
}

#[plugin_fn]
pub fn widget(Json(i): Json<Input>) -> FnResult<Json<Value>> {
    let title = if i.widget == "scenes" { "Hue scenes" } else { "Hue" };
    let pair = |sub: &str| json!({ "title": title, "items": [{ "title": "Connect the bridge", "sub": sub, "accent": "blue", "action": "pair" }] });
    if setting(&i, "address").is_empty() {
        return Ok(Json(json!({ "title": title, "sub": "Set the bridge's address in the panel" })));
    }
    if setting(&i, "key").is_empty() {
        return Ok(Json(pair("Press the round button on it, then tap here")));
    }
    let out = keyed(&i, "GET", "/groups", None).and_then(|gs| {
        Ok(if i.widget == "scenes" { scenes(&keyed(&i, "GET", "/scenes", None)?, &gs) } else { rooms(&gs) })
    });
    Ok(Json(match out {
        Ok(items) => json!({ "title": title, "items": items }),
        Err(e) if e.starts_with("The bridge forgot") => pair(&e),
        Err(e) => json!({ "title": title, "sub": e }),
    }))
}

/// Ids come back from our own rows, and go into a path.
fn id(v: &Value) -> Result<&str, String> {
    v.as_str().filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')).ok_or("Unknown room or scene".into())
}

fn act(i: &Input) -> Result<Value, String> {
    match i.action.as_str() {
        "pair" => {
            let v = call(i, "POST", "", Some(json!({ "devicetype": "mira#pc" })))?;
            let key = v[0]["success"]["username"].as_str().ok_or("The bridge gave no key")?;
            return Ok(json!({ "message": "Hue bridge connected", "settings": { "key": key } }));
        }
        "off" => keyed(i, "PUT", "/groups/0/action", Some(json!({ "on": false })))?,
        "room" => keyed(i, "PUT", &format!("/groups/{}/action", id(&i.args["id"])?), Some(json!({ "on": i.args["on"] == true })))?,
        "scene" => keyed(i, "PUT", &format!("/groups/{}/action", id(&i.args["group"])?), Some(json!({ "scene": id(&i.args["id"])? })))?,
        a => return Err(format!("Unknown action {a}")),
    };
    Ok(json!({}))
}

#[plugin_fn]
pub fn action(Json(i): Json<Input>) -> FnResult<Json<Value>> {
    Ok(Json(act(&i).unwrap_or_else(|e| json!({ "message": e }))))
}
