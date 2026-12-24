//! WLED light strips (https://kno.wled.ge), over their JSON API on the
//! home network.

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

fn call(i: &Input, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    let a = i.settings.get("address").map(|a| a.trim().trim_end_matches('/')).unwrap_or_default();
    if a.is_empty() {
        return Err("Set its address in the panel".into());
    }
    let base = if a.contains("://") { a.to_string() } else { format!("http://{a}") };
    let req = HttpRequest::new(format!("{base}{path}")).with_method(method).with_header("Content-Type", "application/json");
    let res = http::request(&req, body.map(|b| b.to_string())).map_err(|_| "Not reachable".to_string())?;
    if res.status_code() != 200 {
        return Err(format!("WLED answered {}", res.status_code()));
    }
    res.json().map_err(|_| "That isn't a WLED strip".into())
}

/// Presets by number, without WLED's empty number 0.
fn rows(presets: &Value) -> Vec<Value> {
    let mut v: Vec<(u32, String)> = presets
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, p)| Some((k.parse().ok().filter(|n| *n > 0)?, p["n"].as_str()?.to_string())))
        .collect();
    v.sort();
    v.into_iter().map(|(n, name)| json!({ "title": name, "action": "preset", "args": { "id": n } })).collect()
}

#[plugin_fn]
pub fn widget(Json(i): Json<Input>) -> FnResult<Json<Value>> {
    let title = if i.widget == "presets" { "Presets" } else { "WLED" };
    let out = if i.widget == "presets" {
        call(&i, "GET", "/presets.json", None).map(|p| json!({ "title": title, "items": rows(&p) }))
    } else {
        call(&i, "GET", "/json/state", None).map(|s| {
            let pct = s["bri"].as_u64().unwrap_or(0) * 100 / 255;
            let on = s["on"] == true;
            json!({ "title": title, "value": if on { format!("{pct}%") } else { "Off".into() }, "sub": if on { "on" } else { "" } })
        })
    };
    Ok(Json(out.unwrap_or_else(|e| json!({ "title": title, "value": "—", "sub": e }))))
}

#[plugin_fn]
pub fn action(Json(i): Json<Input>) -> FnResult<Json<Value>> {
    let body = match i.action.as_str() {
        "toggle" => json!({ "on": "t" }),
        "brighter" => json!({ "on": true, "bri": "~40" }),
        "dimmer" => json!({ "bri": "~-40" }),
        "preset" => json!({ "ps": i.args["id"] }),
        a => return Ok(Json(json!({ "message": format!("Unknown action {a}") }))),
    };
    Ok(Json(match call(&i, "POST", "/json/state", Some(body)) {
        Ok(_) => json!({}),
        Err(e) => json!({ "message": e }),
    }))
}
