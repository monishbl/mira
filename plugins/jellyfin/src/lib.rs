//! What's playing on a Jellyfin server on the home network.

use extism_pdk::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Input {
    #[serde(default)]
    settings: BTreeMap<String, String>,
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

fn row(s: &Value) -> Option<Value> {
    let item = s.get("NowPlayingItem")?;
    let name = item["Name"].as_str()?;
    let title = item["SeriesName"].as_str().map_or(name.to_string(), |series| format!("{series}: {name}"));
    let paused = s["PlayState"]["IsPaused"] == true;
    let secs = |v: &Value| v.as_u64().unwrap_or(0) / 10_000_000;
    let left = secs(&item["RunTimeTicks"]).saturating_sub(secs(&s["PlayState"]["PositionTicks"])) / 60;
    let text = |k: &str| s[k].as_str().unwrap_or_default();
    Some(json!({
        "title": title,
        "sub": format!("{} · {}", text("UserName"), text("DeviceName")),
        "trailing": if paused { "paused".into() } else { format!("{left} min left") },
        "accent": if paused { "" } else { "green" },
        "action": "pause",
        "args": { "session": text("Id") },
    }))
}

#[plugin_fn]
pub fn widget(Json(i): Json<Input>) -> FnResult<Json<Value>> {
    let list = call(&i, "GET", "/Sessions?activeWithinSeconds=600").and_then(|r| r.json::<Vec<Value>>().map_err(|_| "That isn't a Jellyfin server".to_string()));
    Ok(Json(match list {
        Ok(l) => {
            let items: Vec<Value> = l.iter().filter_map(row).collect();
            let value = if items.is_empty() { "nothing playing".into() } else { format!("{} playing", items.len()) };
            json!({ "title": "Jellyfin", "value": value, "items": items })
        }
        Err(e) => json!({ "title": "Jellyfin", "value": e, "items": [] }),
    }))
}

#[plugin_fn]
pub fn action(Json(i): Json<Input>) -> FnResult<Json<Value>> {
    // Session ids are hex: nothing else goes into the address.
    let id = i.args["session"].as_str().filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()));
    let r = match (i.action.as_str(), id) {
        ("pause", Some(id)) => call(&i, "POST", &format!("/Sessions/{id}/Playing/PlayPause")).map(|_| ()),
        _ => Err("Unknown action".into()),
    };
    Ok(Json(r.map_or_else(|e| json!({ "message": e }), |()| json!({}))))
}
