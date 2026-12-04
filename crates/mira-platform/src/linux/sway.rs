//! Sway (and i3) over their IPC socket: a 14-byte header ("i3-ipc", payload
//! length, message type; native endian) and a JSON payload. Windows,
//! focus, workspaces and outputs are read from it, window operations are
//! commands with `[con_id=…]` criteria, and the event subscription drives
//! the change signals (no polling). Nothing here edits the user's config:
//! binds are added at runtime and are gone after a reload or restart.

use crate::desktop::{Monitor, MonitorSetup, Snap, Space, Win, WinOp};
use crate::{PlatformError, Result};
use mira_proto::FocusInfo;
use serde_json::Value;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

const MAGIC: &[u8; 6] = b"i3-ipc";
pub const RUN_COMMAND: u32 = 0;
pub const GET_WORKSPACES: u32 = 1;
pub const SUBSCRIBE: u32 = 2;
pub const GET_OUTPUTS: u32 = 3;
pub const GET_TREE: u32 = 4;
pub const GET_CONFIG: u32 = 9;
/// Events have the high bit set.
const EVENT: u32 = 0x8000_0000;
const EV_WORKSPACE: u32 = EVENT;
const EV_OUTPUT: u32 = EVENT | 1;
const EV_WINDOW: u32 = EVENT | 3;
const EV_SHUTDOWN: u32 = EVENT | 6;
/// The scratchpad: where "minimized" windows go.
pub const SCRATCH: &str = "__i3_scratch";

pub(crate) fn encode(kind: u32, payload: &str) -> Vec<u8> {
    let mut b = Vec::with_capacity(14 + payload.len());
    b.extend_from_slice(MAGIC);
    b.extend_from_slice(&(payload.len() as u32).to_ne_bytes());
    b.extend_from_slice(&kind.to_ne_bytes());
    b.extend_from_slice(payload.as_bytes());
    b
}

/// (payload length, message type) from a header.
pub(crate) fn header(h: &[u8; 14]) -> Option<(usize, u32)> {
    if &h[..6] != MAGIC {
        return None;
    }
    let len = u32::from_ne_bytes(h[6..10].try_into().ok()?) as usize;
    let kind = u32::from_ne_bytes(h[10..14].try_into().ok()?);
    // A sane bound: trees of hundreds of windows are well under this.
    (len < 64 << 20).then_some((len, kind))
}

fn socket() -> Option<std::path::PathBuf> {
    super::session::ipc_socket()
}

/// One request on a fresh connection (blocking, 2 s timeout).
pub fn request(kind: u32, payload: &str) -> Option<Value> {
    request_at(&socket()?, kind, payload)
}

fn request_at(path: &Path, kind: u32, payload: &str) -> Option<Value> {
    let mut s = std::os::unix::net::UnixStream::connect(path).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    s.write_all(&encode(kind, payload)).ok()?;
    let mut h = [0u8; 14];
    s.read_exact(&mut h).ok()?;
    let (len, _) = header(&h)?;
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

/// Runs a command; Err with sway's message when any part failed.
pub fn command(cmd: &str) -> Result<()> {
    let reply = request(RUN_COMMAND, cmd).ok_or_else(|| PlatformError::Other("no Sway / i3 IPC socket".into()))?;
    command_result(&reply)
}

pub(crate) fn command_result(reply: &Value) -> Result<()> {
    let arr = reply.as_array().cloned().unwrap_or_default();
    if arr.is_empty() {
        return Err(PlatformError::Other("empty reply".into()));
    }
    for r in arr {
        if r["success"].as_bool() != Some(true) {
            let e = r["error"].as_str().unwrap_or("refused");
            return Err(PlatformError::Other(format!("Sway: {e}")));
        }
    }
    Ok(())
}

// ---- reading ---------------------------------------------------------------------

fn rect(v: &Value) -> (i32, i32, i32, i32) {
    let n = |k: &str| v[k].as_i64().unwrap_or(0) as i32;
    (n("x"), n("y"), n("width"), n("height"))
}

/// A leaf container that holds a window (Wayland: `app_id`; X: `window`).
fn is_window(n: &Value) -> bool {
    let empty = |k: &str| n[k].as_array().is_none_or(|a| a.is_empty());
    let kind = n["type"].as_str().unwrap_or_default();
    (kind == "con" || kind == "floating_con") && empty("nodes") && (n["pid"].as_i64().is_some_and(|p| p > 0) || !n["app_id"].is_null() || n["window"].as_i64().is_some())
}

fn app_of(n: &Value) -> String {
    n["app_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or(n["window_properties"]["class"].as_str())
        .or(n["window_properties"]["instance"].as_str())
        .unwrap_or_default()
        .to_lowercase()
}

/// Every window in a `get_tree` reply. `outputs` are the output names in
/// [`monitors`] order (a window's `monitor` is its index there).
pub fn parse_tree(tree: &Value, outputs: &[String]) -> Vec<Win> {
    fn walk(n: &Value, out: &str, ws: Option<(&str, i64)>, floating: bool, outputs: &[String], acc: &mut Vec<Win>) {
        let kind = n["type"].as_str().unwrap_or_default();
        let out = if kind == "output" { n["name"].as_str().unwrap_or_default() } else { out };
        let name = n["name"].as_str().unwrap_or_default();
        let ws = if kind == "workspace" { Some((name, n["num"].as_i64().unwrap_or(-1))) } else { ws };
        if is_window(n)
            && let Some((space, num)) = ws
        {
            let (x, y, w, h) = rect(&n["rect"]);
            let minimized = space == SCRATCH;
            acc.push(Win {
                id: n["id"].as_i64().unwrap_or(0).to_string(),
                app: app_of(n),
                title: name.to_string(),
                space: space.to_string(),
                space_id: if minimized { -1 } else { num },
                focused: n["focused"].as_bool() == Some(true),
                minimized,
                floating: floating || kind == "floating_con",
                pid: n["pid"].as_i64().unwrap_or(0).max(0) as u32,
                at: (x, y),
                size: (w, h),
                monitor: outputs.iter().position(|o| o == out).unwrap_or(0) as i64,
            });
            return;
        }
        for c in n["nodes"].as_array().into_iter().flatten() {
            walk(c, out, ws, floating, outputs, acc);
        }
        for c in n["floating_nodes"].as_array().into_iter().flatten() {
            walk(c, out, ws, true, outputs, acc);
        }
    }
    let mut acc = Vec::new();
    walk(tree, "", None, false, outputs, &mut acc);
    // Workspaces in order, the scratchpad last; then as opened.
    acc.sort_by(|a, b| {
        let k = |w: &Win| if w.minimized { i64::MAX } else if w.space_id < 0 { i64::MAX - 1 } else { w.space_id };
        k(a).cmp(&k(b)).then_with(|| a.space.cmp(&b.space)).then_with(|| a.id.parse::<i64>().unwrap_or(0).cmp(&b.id.parse::<i64>().unwrap_or(0)))
    });
    acc
}

fn transform(t: &str) -> u8 {
    match t {
        "90" => 1,
        "180" => 2,
        "270" => 3,
        "flipped" => 4,
        "flipped-90" => 5,
        "flipped-180" => 6,
        "flipped-270" => 7,
        _ => 0,
    }
}

/// `get_outputs` (+ `get_workspaces`, whose rects leave out the bars) as
/// monitors, in the compositor's order; disabled ones too.
pub fn parse_outputs(outputs: &Value, workspaces: &Value) -> Vec<Monitor> {
    outputs
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, o)| {
            let name = o["name"].as_str().unwrap_or_default().to_string();
            let (x, y, lw, lh) = rect(&o["rect"]);
            let scale = o["scale"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0) as f32;
            let t = transform(o["transform"].as_str().unwrap_or("normal"));
            let mode = &o["current_mode"];
            // i3 has no modes: its rect is the size.
            let (mut w, mut h) = (mode["width"].as_u64().unwrap_or(0) as u32, mode["height"].as_u64().unwrap_or(0) as u32);
            if w == 0 || h == 0 {
                (w, h) = ((lw as f32 * scale).round() as u32, (lh as f32 * scale).round() as u32);
                if t % 2 == 1 {
                    std::mem::swap(&mut w, &mut h);
                }
            }
            // The visible workspace's area: the output minus its bars.
            let cur = o["current_workspace"].as_str().unwrap_or_default();
            let reserved = workspaces
                .as_array()
                .into_iter()
                .flatten()
                .find(|ws| ws["output"].as_str() == Some(name.as_str()) && ws["name"].as_str() == Some(cur))
                .map(|ws| {
                    let (wx, wy, ww, wh) = rect(&ws["rect"]);
                    [(wx - x).max(0), (wy - y).max(0), ((x + lw) - (wx + ww)).max(0), ((y + lh) - (wy + wh)).max(0)]
                })
                .unwrap_or([0; 4]);
            Monitor {
                id: i as i64,
                description: [o["make"].as_str(), o["model"].as_str()].into_iter().flatten().filter(|s| !s.is_empty() && *s != "Unknown").collect::<Vec<_>>().join(" "),
                name,
                width: w,
                height: h,
                refresh: mode["refresh"].as_f64().map(|mhz| (mhz / 1000.0) as f32).unwrap_or(60.0),
                x,
                y,
                scale,
                transform: t,
                enabled: o["active"].as_bool() != Some(false),
                focused: o["focused"].as_bool() == Some(true) || (o["focused"].is_null() && o["primary"].as_bool() == Some(true)),
                reserved,
            }
        })
        .collect()
}

/// Every display off: `power` (sway 1.8+) or `dpms` false on all active
/// outputs. None when the outputs don't say (i3).
pub fn all_off(outputs: &Value) -> Option<bool> {
    let active: Vec<&Value> = outputs.as_array()?.iter().filter(|o| o["active"].as_bool() != Some(false)).collect();
    if active.is_empty() {
        return None;
    }
    let mut known = false;
    for o in &active {
        let on = o["power"].as_bool().or(o["dpms"].as_bool());
        match on {
            Some(true) => return Some(false),
            Some(false) => known = true,
            None => {}
        }
    }
    known.then_some(true)
}

/// Workspaces from `get_workspaces`, with their window counts.
pub fn parse_spaces(ws: &Value, wins: &[Win]) -> Vec<Space> {
    let mut v: Vec<(i64, Space)> = ws
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| {
            let name = w["name"].as_str()?.to_string();
            let num = w["num"].as_i64().unwrap_or(-1);
            Some((
                if num < 0 { i64::MAX } else { num },
                Space {
                    id: name.clone(),
                    windows: wins.iter().filter(|x| x.space == name).count() as u32,
                    active: w["focused"].as_bool() == Some(true),
                    name,
                },
            ))
        })
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    v.into_iter().map(|(_, s)| s).collect()
}

pub fn windows() -> Vec<Win> {
    let Some(tree) = request(GET_TREE, "") else { return Vec::new() };
    let names: Vec<String> = request(GET_OUTPUTS, "")
        .and_then(|o| o.as_array().map(|a| a.iter().filter_map(|o| o["name"].as_str().map(String::from)).collect()))
        .unwrap_or_default();
    parse_tree(&tree, &names)
}

pub fn monitors() -> Vec<Monitor> {
    let (Some(o), ws) = (request(GET_OUTPUTS, ""), request(GET_WORKSPACES, "").unwrap_or_default()) else { return Vec::new() };
    parse_outputs(&o, &ws)
}

pub fn spaces() -> Vec<Space> {
    let Some(ws) = request(GET_WORKSPACES, "") else { return Vec::new() };
    parse_spaces(&ws, &windows())
}

pub fn displays_off() -> Option<bool> {
    all_off(&request(GET_OUTPUTS, "")?)
}

// ---- commands --------------------------------------------------------------------

/// A container id: digits only (it goes into a command).
pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() < 20 && id.bytes().all(|b| b.is_ascii_digit())
}

/// A workspace name for a command, quoted. Only plain names (no quotes,
/// `;` or `,`, which would start another command).
pub(crate) fn quote_space(ws: &str) -> Result<String> {
    let ok = !ws.is_empty() && ws.len() < 64 && ws.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '+' | '-' | ':' | '_' | '.'));
    if ok { Ok(format!("\"{ws}\"")) } else { Err(PlatformError::Other(format!("bad workspace `{ws}`"))) }
}

/// The command for `op` on container `id`. `mon` is the monitor it's on
/// (for halves / placement), in layout pixels like sway's rects.
pub(crate) fn plan(id: &str, win: Option<&Win>, op: &WinOp, mon: Option<&Monitor>) -> Result<String> {
    if !valid_id(id) {
        return Err(PlatformError::Other("bad window id".into()));
    }
    let c = format!("[con_id={id}]");
    let place = |x: f32, y: f32, fw: f32, fh: f32| -> Result<String> {
        let m = mon.ok_or_else(|| PlatformError::Other("no monitor for that window".into()))?;
        let (ux, uy, uw, uh) = m.usable();
        let px = |f: f32, len: i32| (f.clamp(0.0, 1.0) * len as f32).round() as i32;
        let (nx, ny, nw, nh) = (ux + px(x, uw), uy + px(y, uh), px(fw, uw).max(50), px(fh, uh).max(50));
        Ok(format!("{c} fullscreen disable, {c} floating enable, {c} resize set width {nw} px height {nh} px, {c} move absolute position {nx} px {ny} px, {c} focus"))
    };
    Ok(match op {
        // From the scratchpad: back onto the current workspace, tiled.
        WinOp::Focus if win.is_some_and(|w| w.minimized) => format!("{c} move container to workspace current, {c} floating disable, {c} focus"),
        WinOp::Focus => format!("{c} focus"),
        WinOp::Close => format!("{c} kill"),
        WinOp::Minimize => format!("{c} move scratchpad"),
        WinOp::ToSpace(ws) => format!("{c} move container to workspace {}", quote_space(ws)?),
        WinOp::Place { x, y, w, h } => place(*x, *y, *w, *h)?,
        WinOp::Snap(s) => match s {
            // Sway has no "maximized": fullscreen is the closest.
            Snap::Maximize | Snap::Fullscreen => format!("{c} fullscreen toggle"),
            Snap::Float => format!("{c} floating toggle"),
            Snap::Tile => format!("{c} floating disable"),
            other => {
                let (x, y, fw, fh) = other.area().expect("halves have an area");
                place(x, y, fw, fh)?
            }
        },
    })
}

pub fn window_op(id: Option<&str>, op: WinOp) -> Result<()> {
    let wins = windows();
    let id = match id {
        Some(i) => i.to_string(),
        None => wins.iter().find(|w| w.focused).map(|w| w.id.clone()).ok_or_else(|| PlatformError::Other("no window is focused".into()))?,
    };
    let win = wins.iter().find(|w| w.id == id);
    if win.is_none() {
        return Err(PlatformError::Other("that window is gone".into()));
    }
    let mons = monitors();
    let mon = win.filter(|w| !w.minimized).and_then(|w| mons.iter().find(|m| m.id == w.monitor)).or_else(|| mons.iter().find(|m| m.focused));
    command(&plan(&id, win, &op, mon)?)
}

pub fn switch_space(target: &str) -> Result<()> {
    command(&match target {
        "+1" => "workspace next_on_output".to_string(),
        "-1" => "workspace prev_on_output".to_string(),
        t => format!("workspace {}", quote_space(t)?),
    })
}

/// Output names, modes and positions that are safe inside a command.
fn safe(s: &str) -> bool {
    !s.is_empty() && s.len() < 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | 'x'))
}

/// One `output …` command (Sway; runtime only, until a reload).
pub(crate) fn output_command(m: &MonitorSetup) -> Result<String> {
    if !safe(&m.output) {
        return Err(PlatformError::Other(format!("odd output name `{}`", m.output)));
    }
    let o = &m.output;
    if m.disabled {
        return Ok(format!("output {o} disable"));
    }
    let mut c = format!("output {o} enable");
    if m.mode != "preferred" && safe(&m.mode) {
        let mode = if m.mode.contains('@') && !m.mode.ends_with("Hz") { format!("{}Hz", m.mode) } else { m.mode.clone() };
        c.push_str(&format!(" mode {mode}"));
    }
    if let Some((x, y)) = m.position.split_once('x')
        && let (Ok(x), Ok(y)) = (x.parse::<i32>(), y.parse::<i32>())
    {
        c.push_str(&format!(" position {x} {y}"));
    }
    c.push_str(&format!(" scale {}", if m.scale > 0.0 { m.scale } else { 1.0 }));
    c.push_str(&format!(" transform {}", ["normal", "90", "180", "270"][(m.transform % 4) as usize]));
    Ok(c)
}

pub fn apply_monitors(setup: &[MonitorSetup]) -> Result<()> {
    let cmds: Vec<String> = setup.iter().map(output_command).collect::<Result<_>>()?;
    for c in cmds {
        command(&c)?;
    }
    Ok(())
}

/// The focused window from a `window` event (`change: focus` or a title
/// change of the focused one).
pub(crate) fn focus_from_event(ev: &Value) -> Option<Option<FocusInfo>> {
    let change = ev["change"].as_str()?;
    let c = &ev["container"];
    match change {
        "focus" => Some(Some(FocusInfo { app: app_of(c), title: c["name"].as_str().unwrap_or_default().to_string() }).filter(|f| !f.app.is_empty())),
        "title" if c["focused"].as_bool() == Some(true) => Some(Some(FocusInfo { app: app_of(c), title: c["name"].as_str().unwrap_or_default().to_string() })),
        "close" if c["focused"].as_bool() == Some(true) => Some(None),
        _ => None,
    }
}

/// The focused window right now.
fn focused_now() -> Option<FocusInfo> {
    let w = windows().into_iter().find(|w| w.focused)?;
    Some(FocusInfo { app: w.app, title: w.title })
}

/// Follows the event subscription: focus into `tx`, and the shared change
/// counters (windows, desktop views, config reloads). Returns when the
/// socket goes away (sway exited or restarts).
pub async fn follow(tx: &tokio::sync::watch::Sender<Option<FocusInfo>>, bump: impl Fn(Change)) -> bool {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Some(path) = socket() else { return false };
    let Ok(mut s) = tokio::net::UnixStream::connect(&path).await else { return false };
    if s.write_all(&encode(SUBSCRIBE, r#"["window","workspace","output","shutdown"]"#)).await.is_err() {
        return false;
    }
    if let Some(f) = tokio::task::spawn_blocking(focused_now).await.ok().flatten() {
        tx.send_replace(Some(f));
    }
    bump(Change::Windows);
    bump(Change::Desktop);
    loop {
        let mut h = [0u8; 14];
        if s.read_exact(&mut h).await.is_err() {
            return true;
        }
        let Some((len, kind)) = header(&h) else { return true };
        let mut body = vec![0u8; len];
        if s.read_exact(&mut body).await.is_err() {
            return true;
        }
        let v: Value = serde_json::from_slice(&body).unwrap_or_default();
        match kind {
            EV_WINDOW => {
                let change = v["change"].as_str().unwrap_or_default();
                if matches!(change, "new" | "close" | "title" | "move" | "floating") {
                    bump(Change::Windows);
                }
                bump(Change::Desktop);
                if let Some(f) = focus_from_event(&v) {
                    tx.send_if_modified(|cur| {
                        let changed = *cur != f;
                        *cur = f;
                        changed
                    });
                }
            }
            EV_WORKSPACE => {
                if v["change"].as_str() == Some("reload") {
                    bump(Change::Reload);
                }
                bump(Change::Desktop);
            }
            EV_OUTPUT => bump(Change::Desktop),
            EV_SHUTDOWN => return true,
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    Windows,
    Desktop,
    Reload,
}

// ---- runtime binds (soundboard hotkeys) -------------------------------------------

/// `bindsym` / `unbindsym` for a combo like `Ctrl+Mod1+1` and an argv run
/// with `exec`. The argv is quoted for sway's command parser (which splits
/// on `;` and `,` outside quotes) and for the shell it hands `exec` to.
pub(crate) fn bind_commands(combo: &str, argv: &[String]) -> Option<(String, String)> {
    if !combo.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '_') || combo.is_empty() {
        return None;
    }
    // Each word single-quoted for sh; the whole thing double-quoted for sway.
    let mut words = Vec::new();
    for a in argv {
        if a.contains(['\'', '"', '\\', '\n']) {
            return None;
        }
        words.push(format!("'{a}'"));
    }
    Some((format!("bindsym --no-repeat {combo} exec \"{}\"", words.join(" ")), format!("unbindsym {combo}")))
}

/// Modifier + key names as sway writes them, normalised for comparing:
/// lowercase, modifiers sorted, aliases folded (Ctrl/Control, Alt/Mod1,
/// Super/Mod4/Logo).
pub(crate) fn norm_combo(combo: &str, vars: &[(String, String)]) -> String {
    let mut mods = Vec::new();
    let mut key = String::new();
    for part in combo.split('+') {
        let mut p = part.trim().to_string();
        for (k, v) in vars {
            if p == *k {
                p = v.clone();
            }
        }
        // A variable may expand to "Mod4" or to "Mod4+Shift".
        for q in p.split('+') {
            let l = q.trim().to_lowercase();
            let m = match l.as_str() {
                "ctrl" | "control" => "ctrl",
                "alt" | "mod1" => "alt",
                "super" | "mod4" | "logo" => "super",
                "shift" => "shift",
                "mod2" | "mod3" | "mod5" => "other",
                _ => {
                    key = l;
                    continue;
                }
            };
            mods.push(m);
        }
    }
    mods.sort();
    mods.dedup();
    mods.push(&key);
    mods.join("+")
}

/// The combos bound in a config (`get_config`'s text), normalised: what
/// the user bound themselves. `set $var value` lines are expanded;
/// included files aren't read.
pub(crate) fn config_binds(config: &str) -> Vec<(String, String)> {
    let mut vars: Vec<(String, String)> = Vec::new();
    let mut out = Vec::new();
    for line in config.lines() {
        let l = line.trim();
        let mut it = l.split_whitespace();
        match it.next() {
            Some("set") => {
                if let (Some(k), Some(v)) = (it.next(), it.next())
                    && k.starts_with('$')
                {
                    vars.push((k.to_string(), v.to_string()));
                }
            }
            Some("bindsym") => {
                let rest: Vec<&str> = it.collect();
                let Some(i) = rest.iter().position(|w| !w.starts_with("--")) else { continue };
                let what = rest[i + 1..].join(" ");
                out.push((norm_combo(rest[i], &vars), what));
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Trimmed from a real `swaymsg -t get_tree` (sway 1.9): one output,
    /// two workspaces, a floating window and one in the scratchpad.
    fn tree() -> Value {
        serde_json::from_str(
            r#"{
          "id": 1, "type": "root", "name": "root", "rect": {"x":0,"y":0,"width":2560,"height":1440},
          "nodes": [
            {"id": 2, "type": "output", "name": "__i3", "nodes": [
              {"id": 3, "type": "workspace", "name": "__i3_scratch", "num": -1, "nodes": [], "floating_nodes": [
                {"id": 40, "type": "floating_con", "name": "Cider", "app_id": "cider", "pid": 900, "focused": false,
                 "rect": {"x":0,"y":0,"width":800,"height":600}, "nodes": [], "floating_nodes": []}
              ]}
            ]},
            {"id": 4, "type": "output", "name": "DP-1", "rect": {"x":0,"y":0,"width":2560,"height":1440}, "nodes": [
              {"id": 5, "type": "workspace", "name": "1", "num": 1, "nodes": [
                {"id": 6, "type": "con", "name": null, "layout": "splith", "nodes": [
                  {"id": 10, "type": "con", "name": "~ — fish", "app_id": "foot", "pid": 1000, "focused": true,
                   "rect": {"x":0,"y":30,"width":1280,"height":1410}, "nodes": [], "floating_nodes": []},
                  {"id": 11, "type": "con", "name": "Mozilla Firefox", "app_id": null, "pid": 1001, "window": 4194307,
                   "window_properties": {"class": "firefox", "instance": "Navigator", "title": "Mozilla Firefox"},
                   "focused": false, "rect": {"x":1280,"y":30,"width":1280,"height":1410}, "nodes": [], "floating_nodes": []}
                ], "floating_nodes": []}
              ], "floating_nodes": [
                {"id": 12, "type": "floating_con", "name": "Calculator", "app_id": "org.gnome.Calculator", "pid": 1002, "focused": false,
                 "rect": {"x":900,"y":400,"width":400,"height":500}, "nodes": [], "floating_nodes": []}
              ]},
              {"id": 7, "type": "workspace", "name": "3:mail", "num": 3, "nodes": [
                {"id": 20, "type": "con", "name": "Inbox", "app_id": "thunderbird", "pid": 1003, "focused": false,
                 "rect": {"x":0,"y":30,"width":2560,"height":1410}, "nodes": [], "floating_nodes": []}
              ], "floating_nodes": []}
            ]}
          ]
        }"#,
        )
        .unwrap()
    }

    fn outputs() -> Value {
        json!([
          {"name": "DP-1", "make": "Dell Inc.", "model": "U2719D", "active": true, "power": true, "primary": false, "focused": true,
           "scale": 1.0, "transform": "normal", "current_workspace": "1",
           "current_mode": {"width": 2560, "height": 1440, "refresh": 59951}, "rect": {"x":0,"y":0,"width":2560,"height":1440}},
          {"name": "eDP-1", "make": "Unknown", "model": "0x0BCA", "active": true, "power": true, "focused": false,
           "scale": 2.0, "transform": "90", "current_workspace": "9",
           "current_mode": {"width": 2880, "height": 1800, "refresh": 60000}, "rect": {"x":2560,"y":0,"width":900,"height":1440}},
          {"name": "HDMI-A-1", "active": false, "power": false, "scale": -1.0, "transform": "normal", "rect": {"x":0,"y":0,"width":0,"height":0}}
        ])
    }

    fn workspaces() -> Value {
        json!([
          {"id": 5, "num": 1, "name": "1", "visible": true, "focused": true, "output": "DP-1", "rect": {"x":0,"y":30,"width":2560,"height":1410}},
          {"id": 7, "num": 3, "name": "3:mail", "visible": false, "focused": false, "output": "DP-1", "rect": {"x":0,"y":30,"width":2560,"height":1410}},
          {"id": 8, "num": 9, "name": "9", "visible": true, "focused": false, "output": "eDP-1", "rect": {"x":2560,"y":0,"width":900,"height":1440}}
        ])
    }

    #[test]
    fn tree_lists_windows_with_scratchpad_last() {
        let names = vec!["DP-1".to_string(), "eDP-1".into()];
        let w = parse_tree(&tree(), &names);
        let ids: Vec<&str> = w.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, ["10", "11", "12", "20", "40"]);
        assert_eq!((w[0].app.as_str(), w[0].focused, w[0].space.as_str(), w[0].at, w[0].size), ("foot", true, "1", (0, 30), (1280, 1410)));
        assert_eq!(w[1].app, "firefox"); // XWayland: its class
        assert!(w[2].floating && !w[0].floating);
        assert_eq!((w[3].space.as_str(), w[3].space_id), ("3:mail", 3));
        assert!(w[4].minimized && w[4].floating);
        assert_eq!(w[0].monitor, 0);
        assert_eq!(w[0].pid, 1000);
    }

    #[test]
    fn outputs_parse_with_bars_and_scale() {
        let m = parse_outputs(&outputs(), &workspaces());
        assert_eq!(m.len(), 3);
        assert_eq!((m[0].name.as_str(), m[0].description.as_str(), m[0].reserved, m[0].focused), ("DP-1", "Dell Inc. U2719D", [0, 30, 0, 0], true));
        assert!((m[0].refresh - 59.951).abs() < 0.01);
        assert_eq!(m[0].usable(), (0, 30, 2560, 1410));
        assert_eq!((m[1].scale, m[1].transform, m[1].x), (2.0, 1, 2560));
        assert_eq!(m[1].usable(), (2560, 0, 900, 1440));
        assert!(!m[2].enabled);
    }

    #[test]
    fn i3_outputs_without_modes() {
        let o = json!([{"name": "HDMI-1", "active": true, "primary": true, "current_workspace": "1", "rect": {"x":0,"y":0,"width":1920,"height":1080}}]);
        let m = parse_outputs(&o, &json!([]));
        assert_eq!((m[0].width, m[0].height, m[0].scale, m[0].focused), (1920, 1080, 1.0, true));
        assert_eq!(all_off(&o), None);
    }

    #[test]
    fn display_power() {
        assert_eq!(all_off(&outputs()), Some(false));
        let off = json!([{"name":"DP-1","active":true,"power":false},{"name":"X","active":false,"power":true}]);
        assert_eq!(all_off(&off), Some(true));
        let old = json!([{"name":"DP-1","active":true,"dpms":false}]);
        assert_eq!(all_off(&old), Some(true));
    }

    #[test]
    fn spaces_in_order_with_counts() {
        let w = parse_tree(&tree(), &["DP-1".into()]);
        let s = parse_spaces(&workspaces(), &w);
        let v: Vec<(&str, bool, u32)> = s.iter().map(|s| (s.id.as_str(), s.active, s.windows)).collect();
        assert_eq!(v, [("1", true, 3), ("3:mail", false, 1), ("9", false, 0)]);
    }

    #[test]
    fn window_commands() {
        let w = parse_tree(&tree(), &["DP-1".into()]);
        let m = parse_outputs(&outputs(), &workspaces());
        assert_eq!(plan("10", w.first(), &WinOp::Focus, None).unwrap(), "[con_id=10] focus");
        assert_eq!(plan("40", w.last(), &WinOp::Focus, None).unwrap(), "[con_id=40] move container to workspace current, [con_id=40] floating disable, [con_id=40] focus");
        assert_eq!(plan("10", None, &WinOp::Minimize, None).unwrap(), "[con_id=10] move scratchpad");
        assert_eq!(plan("10", None, &WinOp::ToSpace("3:mail".into()), None).unwrap(), "[con_id=10] move container to workspace \"3:mail\"");
        assert_eq!(
            plan("10", None, &WinOp::Snap(Snap::Left), Some(&m[0])).unwrap(),
            "[con_id=10] fullscreen disable, [con_id=10] floating enable, [con_id=10] resize set width 1280 px height 1410 px, [con_id=10] move absolute position 0 px 30 px, [con_id=10] focus"
        );
        assert_eq!(plan("10", None, &WinOp::Snap(Snap::Maximize), None).unwrap(), "[con_id=10] fullscreen toggle");
        // Nothing can be smuggled in.
        assert!(plan("10; exec rm", None, &WinOp::Close, None).is_err());
        assert!(plan("10", None, &WinOp::ToSpace("1\"; exec x".into()), None).is_err());
        assert!(plan("10", None, &WinOp::ToSpace("1, kill".into()), None).is_err());
        assert!(plan("10", None, &WinOp::Snap(Snap::Left), None).is_err());
    }

    #[test]
    fn output_commands() {
        let m = MonitorSetup { output: "DP-1".into(), mode: "2560x1440@144".into(), position: "-1920x0".into(), scale: 1.25, transform: 1, disabled: false };
        assert_eq!(output_command(&m).unwrap(), "output DP-1 enable mode 2560x1440@144Hz position -1920 0 scale 1.25 transform 90");
        let p = MonitorSetup { mode: "preferred".into(), position: "auto".into(), transform: 0, scale: 1.0, ..m.clone() };
        assert_eq!(output_command(&p).unwrap(), "output DP-1 enable scale 1 transform normal");
        assert_eq!(output_command(&MonitorSetup { disabled: true, ..m.clone() }).unwrap(), "output DP-1 disable");
        assert!(output_command(&MonitorSetup { output: "DP-1, exec x".into(), ..m }).is_err());
    }

    #[test]
    fn header_round_trip() {
        let b = encode(GET_TREE, "");
        assert_eq!(b.len(), 14);
        let h: [u8; 14] = b[..14].try_into().unwrap();
        assert_eq!(header(&h), Some((0, GET_TREE)));
        let mut bad = h;
        bad[0] = b'x';
        assert_eq!(header(&bad), None);
        let b = encode(RUN_COMMAND, "focus");
        assert_eq!(&b[14..], b"focus");
    }

    #[test]
    fn command_replies() {
        assert!(command_result(&json!([{"success": true}])).is_ok());
        let e = command_result(&json!([{"success": true}, {"success": false, "parse_error": true, "error": "Unknown command"}])).unwrap_err();
        assert!(e.to_string().contains("Unknown command"));
        assert!(command_result(&json!({})).is_err());
    }

    #[test]
    fn focus_events() {
        let ev = json!({"change": "focus", "container": {"app_id": "foot", "name": "~", "focused": true}});
        assert_eq!(focus_from_event(&ev), Some(Some(FocusInfo { app: "foot".into(), title: "~".into() })));
        let x = json!({"change": "focus", "container": {"app_id": null, "window_properties": {"class": "Code"}, "name": "main.rs"}});
        assert_eq!(focus_from_event(&x).unwrap().unwrap().app, "code");
        let other = json!({"change": "title", "container": {"app_id": "foot", "name": "x", "focused": false}});
        assert_eq!(focus_from_event(&other), None);
        let closed = json!({"change": "close", "container": {"app_id": "foot", "focused": true}});
        assert_eq!(focus_from_event(&closed), Some(None));
    }

    #[test]
    fn binds_are_quoted_and_checked() {
        let argv = vec!["/usr/bin/mirad".to_string(), "--admin".into(), "127.0.0.1:7700".into(), "sound".into(), "horn".into()];
        let (b, u) = bind_commands("Ctrl+Mod1+1", &argv).unwrap();
        assert_eq!(b, "bindsym --no-repeat Ctrl+Mod1+1 exec \"'/usr/bin/mirad' '--admin' '127.0.0.1:7700' 'sound' 'horn'\"");
        assert_eq!(u, "unbindsym Ctrl+Mod1+1");
        assert!(bind_commands("Ctrl+1; exec x", &argv).is_none());
        assert!(bind_commands("Ctrl+1", &["a\"; exec x".into()]).is_none());
    }

    #[test]
    fn user_binds_from_the_config() {
        let cfg = "set $mod Mod4\nset $alt Mod1\nbindsym $mod+Return exec foot\nbindsym --to-code $mod+Shift+q kill\nbindsym Ctrl+$alt+1 workspace 1\n# bindsym $mod+x nothing\n";
        let b = config_binds(cfg);
        assert_eq!(b.len(), 3);
        assert_eq!(b[0], ("super+return".into(), "exec foot".into()));
        assert_eq!(b[1].0, "shift+super+q");
        assert_eq!(b[2].0, "alt+ctrl+1");
        assert_eq!(norm_combo("Control+Mod1+1", &[]), norm_combo("Ctrl+Alt+1", &[]));
    }
}
