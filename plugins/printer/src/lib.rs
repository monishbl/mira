//! A 3D printer on the home network: Klipper's Moonraker API, or
//! OctoPrint's. Which one it is shows from what it answers.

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
}

/// What both kinds of printer tell.
#[derive(Default)]
struct Print {
    /// "Printing", "Paused", "Ready"…
    state: String,
    printing: bool,
    paused: bool,
    failed: bool,
    file: String,
    pct: f64,
    left_s: Option<f64>,
    /// (now, wanted)
    nozzle: Option<(f64, f64)>,
    bed: Option<(f64, f64)>,
    camera: String,
}

fn base(i: &Input) -> Result<String, String> {
    let a = i.settings.get("address").map(|a| a.trim().trim_end_matches('/')).unwrap_or_default();
    if a.is_empty() {
        return Err("Set its address in the panel".into());
    }
    Ok(if a.contains("://") { a.to_string() } else { format!("http://{a}") })
}

/// The answer's status and JSON (Null when it has none).
fn call(i: &Input, method: &str, path: &str, body: Option<Value>) -> Result<(u16, Value), String> {
    let mut req = HttpRequest::new(format!("{}{path}", base(i)?)).with_method(method).with_header("Content-Type", "application/json");
    if let Some(k) = i.settings.get("key").map(|k| k.trim()).filter(|k| !k.is_empty()) {
        req = req.with_header("X-Api-Key", k);
    }
    let res = http::request(&req, body.map(|b| b.to_string())).map_err(|_| "Not reachable".to_string())?;
    Ok((res.status_code(), res.json().unwrap_or(Value::Null)))
}

fn ok(r: (u16, Value)) -> Result<Value, String> {
    match r.0 {
        200..=299 => Ok(r.1),
        401 | 403 => Err("It wants an API key: add it in the panel".into()),
        s => Err(format!("The printer answered {s}")),
    }
}

fn is_moonraker(i: &Input) -> Result<bool, String> {
    let (s, v) = call(i, "GET", "/server/info", None)?;
    if s == 401 {
        return ok((s, v)).map(|_| true);
    }
    Ok(v["result"]["klippy_state"].is_string())
}

fn temps(v: &Value, now: &str, want: &str) -> Option<(f64, f64)> {
    Some((v[now].as_f64()?, v[want].as_f64().unwrap_or(0.0)))
}

/// The camera page's link as this PC can reach it: printers often name
/// themselves "localhost", or give only a path.
fn camera(base: &str, url: &str) -> String {
    let path = match url.split_once("://") {
        None => url,
        Some((_, rest)) => {
            let host = rest.split(['/', ':']).next().unwrap_or("");
            if host != "localhost" && !host.starts_with("127.") {
                return url.to_string();
            }
            // The page its web server passes on.
            "/webcam/?action=snapshot"
        }
    };
    if path.is_empty() {
        return String::new();
    }
    // Moonraker's own port doesn't serve the camera; the web page's does.
    let (scheme, rest) = base.split_once("://").unwrap_or(("http", base));
    let host = rest.split('/').next().unwrap_or(rest);
    let host = host.strip_suffix(":7125").unwrap_or(host);
    format!("{scheme}://{host}/{}", path.trim_start_matches('/'))
}

fn moonraker(i: &Input) -> Result<Print, String> {
    let v = ok(call(i, "GET", "/printer/objects/query?print_stats&virtual_sdcard&display_status&extruder&heater_bed", None)?)?;
    let s = &v["result"]["status"];
    let st = s["print_stats"]["state"].as_str().unwrap_or("standby");
    let share = s["display_status"]["progress"].as_f64().filter(|p| *p > 0.0).or(s["virtual_sdcard"]["progress"].as_f64()).unwrap_or(0.0).clamp(0.0, 1.0);
    let spent = s["print_stats"]["print_duration"].as_f64().unwrap_or(0.0);
    let cams = if i.widget == "status" { call(i, "GET", "/server/webcams/list", None).map(|r| r.1).unwrap_or_default() } else { Value::Null };
    let cam = cams["result"]["webcams"].as_array().into_iter().flatten().find(|c| c["enabled"] != false).and_then(|c| c["snapshot_url"].as_str());
    Ok(Print {
        state: match st {
            "printing" => "Printing",
            "paused" => "Paused",
            "complete" => "Finished",
            "cancelled" => "Cancelled",
            "error" => "Stopped with an error",
            _ => "Ready",
        }
        .into(),
        printing: st == "printing",
        paused: st == "paused",
        failed: st == "error",
        file: s["print_stats"]["filename"].as_str().unwrap_or_default().into(),
        pct: share * 100.0,
        // The first percent says little about the rest.
        left_s: (share > 0.01 && spent > 0.0).then(|| spent / share - spent),
        nozzle: temps(&s["extruder"], "temperature", "target"),
        bed: temps(&s["heater_bed"], "temperature", "target"),
        camera: cam.map(|u| camera(&base(i).unwrap_or_default(), u)).unwrap_or_default(),
    })
}

fn octoprint(i: &Input) -> Result<Print, String> {
    let j = ok(call(i, "GET", "/api/job", None)?)?;
    let state = j["state"].as_str().ok_or("That's neither Klipper nor OctoPrint")?;
    // 409 while no printer is connected to OctoPrint.
    let t = call(i, "GET", "/api/printer?exclude=sd", None).map(|r| r.1).unwrap_or_default();
    let cam = if i.widget == "status" { call(i, "GET", "/api/settings", None).map(|r| r.1).unwrap_or_default() } else { Value::Null };
    Ok(Print {
        printing: state.starts_with("Printing"),
        paused: state.starts_with("Paus"),
        failed: state.contains("rror"),
        state: if state == "Operational" { "Ready".into() } else { state.into() },
        file: j["job"]["file"]["name"].as_str().unwrap_or_default().into(),
        pct: j["progress"]["completion"].as_f64().unwrap_or(0.0),
        left_s: j["progress"]["printTimeLeft"].as_f64(),
        nozzle: temps(&t["temperature"]["tool0"], "actual", "target"),
        bed: temps(&t["temperature"]["bed"], "actual", "target"),
        camera: cam["webcam"]["snapshotUrl"].as_str().map(|u| camera(&base(i).unwrap_or_default(), u)).unwrap_or_default(),
    })
}

fn time(s: f64) -> String {
    let m = (s / 60.0).ceil() as u64;
    if m >= 60 { format!("{} h {:02} min left", m / 60, m % 60) } else { format!("{m} min left") }
}

fn rows(p: &Print) -> Vec<Value> {
    let mut v = Vec::new();
    let active = p.printing || p.paused;
    if !p.camera.is_empty() {
        v.push(json!({ "title": "Camera", "image": p.camera }));
    }
    if !p.file.is_empty() {
        v.push(json!({
            "title": p.file, "sub": p.left_s.filter(|_| active).map(time).unwrap_or_default(),
            "trailing": if active { format!("{:.0}%", p.pct) } else { String::new() },
            "accent": if p.failed { "red" } else if p.paused { "orange" } else { "green" },
        }));
    }
    if active {
        let (t, a) = if p.paused { ("Resume", "resume") } else { ("Pause", "pause") };
        v.push(json!({ "title": t, "sub": "Tap", "accent": "blue", "action": a }));
    }
    for (name, t) in [("Nozzle", p.nozzle), ("Bed", p.bed)] {
        if let Some((now, want)) = t {
            v.push(json!({ "title": name, "trailing": if want > 0.0 { format!("{now:.0} / {want:.0} °C") } else { format!("{now:.0} °C") } }));
        }
    }
    v
}

#[plugin_fn]
pub fn widget(Json(i): Json<Input>) -> FnResult<Json<Value>> {
    let got = is_moonraker(&i).and_then(|m| if m { moonraker(&i) } else { octoprint(&i) });
    Ok(Json(match (got, i.widget.as_str()) {
        (Err(e), "status") => json!({ "title": "3D printer", "sub": e }),
        (Err(e), _) => json!({ "title": "3D printer", "value": "—", "sub": e }),
        (Ok(p), "status") => json!({ "title": "3D printer", "sub": p.state, "items": rows(&p) }),
        (Ok(p), _) => json!({
            "title": "3D printer",
            "value": if p.printing || p.paused { format!("{:.0}%", p.pct) } else { p.state.clone() },
            "sub": if p.paused { "Paused".into() } else { p.left_s.filter(|_| p.printing).map(time).unwrap_or_default() },
        }),
    }))
}

fn act(i: &Input) -> Result<(), String> {
    if !matches!(i.action.as_str(), "pause" | "resume") {
        return Err(format!("Unknown action {}", i.action));
    }
    let r = if is_moonraker(i)? {
        call(i, "POST", &format!("/printer/print/{}", i.action), None)?
    } else {
        call(i, "POST", "/api/job", Some(json!({ "command": "pause", "action": i.action })))?
    };
    // OctoPrint's way of saying nothing is printing.
    if r.0 == 409 {
        return Err("Nothing is printing".into());
    }
    ok(r).map(|_| ())
}

#[plugin_fn]
pub fn action(Json(i): Json<Input>) -> FnResult<Json<Value>> {
    Ok(Json(act(&i).err().map_or(json!({}), |e| json!({ "message": e }))))
}
