//! Windows, workspaces and monitors: Hyprland over its sockets, KDE Plasma
//! over KWin's D-Bus API. See `crate::desktop`.

use super::focus::{config_call, dispatch, hypr_request, valid_address};
use crate::desktop::{Compositor, Monitor, MonitorSetup, Shot, Snap, Space, Win, WinOp, compositor};
use crate::{PlatformError, Result};
use serde_json::Value;
use tokio::sync::watch;

const MINIMIZED: &str = "special:minimized";

fn json(cmd: &str) -> Value {
    hypr_request(cmd).and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default()
}

fn pair(v: &Value) -> (i32, i32) {
    (v[0].as_i64().unwrap_or(0) as i32, v[1].as_i64().unwrap_or(0) as i32)
}

pub fn windows() -> Vec<Win> {
    if compositor() != Compositor::Hyprland {
        return Vec::new();
    }
    let active = json("j/activewindow")["address"].as_str().unwrap_or_default().to_string();
    parse_clients(&json("j/clients"), &active)
}

pub(crate) fn parse_clients(v: &Value, active: &str) -> Vec<Win> {
    let mut out: Vec<Win> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["mapped"].as_bool() != Some(false))
        .filter_map(|c| {
            let id = c["address"].as_str()?.to_string();
            let space = c["workspace"]["name"].as_str().unwrap_or_default().to_string();
            let space_id = c["workspace"]["id"].as_i64().unwrap_or(0);
            // Scratchpads other than "minimized" aren't apps you switch to.
            if space_id < 0 && space != MINIMIZED {
                return None;
            }
            Some(Win {
                focused: id == active,
                minimized: space == MINIMIZED,
                id,
                app: c["class"].as_str().or(c["initialClass"].as_str()).unwrap_or_default().to_lowercase(),
                title: c["title"].as_str().unwrap_or_default().to_string(),
                space,
                space_id,
                floating: c["floating"].as_bool().unwrap_or(false),
                pid: c["pid"].as_i64().unwrap_or(0).max(0) as u32,
                at: pair(&c["at"]),
                size: pair(&c["size"]),
                monitor: c["monitor"].as_i64().unwrap_or(0),
            })
        })
        .collect();
    // A steady order (by workspace, then as opened) so rows don't jump.
    out.sort_by(|a, b| {
        let ka = if a.minimized { i64::MAX } else { a.space_id };
        let kb = if b.minimized { i64::MAX } else { b.space_id };
        ka.cmp(&kb).then_with(|| a.id.cmp(&b.id))
    });
    out
}

pub async fn spaces() -> Vec<Space> {
    match compositor() {
        Compositor::Hyprland => tokio::task::spawn_blocking(|| parse_spaces(&json("j/workspaces"), &json("j/monitors"))).await.unwrap_or_default(),
        Compositor::Kde => kde::spaces().await.unwrap_or_default(),
        _ => Vec::new(),
    }
}

pub(crate) fn parse_spaces(ws: &Value, mons: &Value) -> Vec<Space> {
    let focused = mons
        .as_array()
        .into_iter()
        .flatten()
        .find(|m| m["focused"].as_bool() == Some(true))
        .and_then(|m| m["activeWorkspace"]["id"].as_i64());
    let mut out: Vec<(i64, Space)> = ws
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| {
            let id = w["id"].as_i64()?;
            (id > 0).then(|| {
                (
                    id,
                    Space {
                        id: id.to_string(),
                        name: w["name"].as_str().unwrap_or_default().to_string(),
                        active: Some(id) == focused,
                        windows: w["windows"].as_u64().unwrap_or(0) as u32,
                    },
                )
            })
        })
        .collect();
    out.sort_by_key(|(id, _)| *id);
    out.into_iter().map(|(_, s)| s).collect()
}

pub async fn monitors() -> Vec<Monitor> {
    match compositor() {
        Compositor::Hyprland => tokio::task::spawn_blocking(|| parse_monitors(&json("j/monitors all"))).await.unwrap_or_default(),
        Compositor::Kde => kde::monitors().await,
        _ => Vec::new(),
    }
}

pub(crate) fn parse_monitors(v: &Value) -> Vec<Monitor> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let r = &m["reserved"];
            Monitor {
                id: m["id"].as_i64().unwrap_or(0),
                name: m["name"].as_str().unwrap_or_default().to_string(),
                description: m["description"].as_str().unwrap_or_default().to_string(),
                width: m["width"].as_u64().unwrap_or(0) as u32,
                height: m["height"].as_u64().unwrap_or(0) as u32,
                refresh: m["refreshRate"].as_f64().unwrap_or(60.0) as f32,
                x: m["x"].as_i64().unwrap_or(0) as i32,
                y: m["y"].as_i64().unwrap_or(0) as i32,
                scale: m["scale"].as_f64().unwrap_or(1.0) as f32,
                transform: m["transform"].as_u64().unwrap_or(0) as u8,
                enabled: m["disabled"].as_bool() != Some(true),
                focused: m["focused"].as_bool() == Some(true),
                reserved: [0, 1, 2, 3].map(|i| r[i].as_i64().unwrap_or(0) as i32),
            }
        })
        .collect()
}

pub async fn changes() -> Option<watch::Receiver<u64>> {
    match compositor() {
        Compositor::Hyprland => super::focus::desktop_changes(),
        Compositor::Kde => kde::changes().await,
        _ => None,
    }
}

// ---- Hyprland commands ---------------------------------------------------------

/// One step of a window operation, in both syntaxes.
#[derive(Debug, PartialEq)]
pub(crate) struct Step {
    pub lua: String,
    pub legacy: String,
}

fn step(lua: String, legacy: String) -> Step {
    Step { lua, legacy }
}

/// The dispatches for `op` on window `a` (an address, checked). Every
/// step names the window: Lua dispatchers quietly act on the focused
/// window when they don't understand a target, so the plan starts by
/// focusing `a` too (then even that fallback hits the right window).
pub(crate) fn plan(a: &str, win: Option<&Win>, op: &WinOp, mon: Option<&Monitor>, active_space: i64) -> Result<Vec<Step>> {
    let w = format!("window = \"address:{a}\"");
    let focus = step(format!("hl.dsp.focus({{ {w} }})"), format!("focuswindow address:{a}"));
    let float = |action: &str, legacy: &str| step(format!("hl.dsp.window.float({{ action = \"{action}\", {w} }})"), format!("{legacy} address:{a}"));
    let to_space = |ws: &str| {
        let lua_ws = if ws.parse::<i64>().is_ok() { ws.to_string() } else { format!("\"{ws}\"") };
        step(
            format!("hl.dsp.window.move({{ workspace = {lua_ws}, follow = false, {w} }})"),
            format!("movetoworkspacesilent {ws},address:{a}"),
        )
    };
    let place = |x: f32, y: f32, fw: f32, fh: f32| -> Result<Vec<Step>> {
        let m = mon.ok_or_else(|| PlatformError::Other("no monitor for that window".into()))?;
        let (ux, uy, uw, uh) = m.usable();
        let px = |f: f32, len: i32| (f.clamp(0.0, 1.0) * len as f32).round() as i32;
        let (nx, ny, nw, nh) = (ux + px(x, uw), uy + px(y, uh), px(fw, uw).max(50), px(fh, uh).max(50));
        let mut v = vec![focus_step(a)];
        if !win.is_some_and(|w| w.floating) {
            v.push(float("set", "setfloating"));
        }
        v.push(step(format!("hl.dsp.window.resize({{ x = {nw}, y = {nh}, {w} }})"), format!("resizewindowpixel exact {nw} {nh},address:{a}")));
        v.push(step(format!("hl.dsp.window.move({{ x = {nx}, y = {ny}, {w} }})"), format!("movewindowpixel exact {nx} {ny},address:{a}")));
        Ok(v)
    };
    Ok(match op {
        WinOp::Focus => {
            let mut v = Vec::new();
            // Minimized: bring it back to where you are first.
            if win.is_some_and(|w| w.minimized) && active_space > 0 {
                v.push(to_space(&active_space.to_string()));
            }
            v.push(focus);
            v
        }
        WinOp::Close => vec![focus, step(format!("hl.dsp.window.close({{ {w} }})"), format!("closewindow address:{a}"))],
        WinOp::Minimize => vec![focus, to_space(MINIMIZED)],
        WinOp::ToSpace(ws) => {
            check_space(ws)?;
            vec![focus, to_space(ws)]
        }
        WinOp::Place { x, y, w: fw, h: fh } => place(*x, *y, *fw, *fh)?,
        WinOp::Snap(s) => match s {
            Snap::Maximize | Snap::Fullscreen => {
                let (mode, legacy) = if *s == Snap::Maximize { ("maximized", "fullscreen 1") } else { ("fullscreen", "fullscreen 0") };
                vec![focus, step(format!("hl.dsp.window.fullscreen({{ mode = \"{mode}\", action = \"toggle\", {w} }})"), legacy.to_string())]
            }
            Snap::Float => vec![focus, float("toggle", "togglefloating")],
            Snap::Tile => vec![focus, float("unset", "settiled")],
            other => {
                let (x, y, fw, fh) = other.area().expect("halves have an area");
                place(x, y, fw, fh)?
            }
        },
    })
}

fn focus_step(a: &str) -> Step {
    step(format!("hl.dsp.focus({{ window = \"address:{a}\" }})"), format!("focuswindow address:{a}"))
}

/// Workspace targets that can't smuggle anything into a command.
fn check_space(ws: &str) -> Result<()> {
    let ok = !ws.is_empty() && ws.len() < 64 && ws.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | ':' | '_'));
    if ok { Ok(()) } else { Err(PlatformError::Other(format!("bad workspace `{ws}`"))) }
}

pub async fn window_op(id: Option<&str>, op: WinOp) -> Result<()> {
    match compositor() {
        Compositor::Hyprland => {
            let id = id.map(str::to_string);
            tokio::task::spawn_blocking(move || hypr_window_op(id, op)).await.map_err(PlatformError::other)?
        }
        Compositor::Kde if id.is_none() => kde::window_op(op).await,
        Compositor::Kde => Err(PlatformError::Unsupported("picking a window on KDE (only the focused one)")),
        _ => Err(PlatformError::Unsupported("window control on this desktop")),
    }
}

fn hypr_window_op(id: Option<String>, op: WinOp) -> Result<()> {
    let wins = windows();
    let a = match id {
        Some(a) => a,
        None => wins.iter().find(|w| w.focused).map(|w| w.id.clone()).ok_or_else(|| PlatformError::Other("no window is focused".into()))?,
    };
    if !valid_address(&a) {
        return Err(PlatformError::Other("bad window id".into()));
    }
    let win = wins.iter().find(|w| w.id == a);
    if win.is_none() {
        return Err(PlatformError::Other("that window is gone".into()));
    }
    let mons = parse_monitors(&json("j/monitors"));
    let active_space = mons.iter().find(|m| m.focused).map(|_| json("j/activeworkspace")["id"].as_i64().unwrap_or(0)).unwrap_or(0);
    // Placement is on the window's own monitor (the focused one if parked).
    let mon = win
        .filter(|w| !w.minimized)
        .and_then(|w| mons.iter().find(|m| m.id == w.monitor))
        .or_else(|| mons.iter().find(|m| m.focused));
    for s in plan(&a, win, &op, mon, active_space)? {
        if !dispatch(&s.lua, &s.legacy) {
            return Err(PlatformError::Other(format!("Hyprland refused: {}", s.legacy)));
        }
    }
    Ok(())
}

pub async fn switch_space(target: &str) -> Result<()> {
    match compositor() {
        Compositor::Hyprland => {
            let t = match target {
                "+1" => "e+1".to_string(),
                "-1" => "e-1".to_string(),
                t => t.to_string(),
            };
            check_space(&t)?;
            let lua_ws = if t.parse::<i64>().is_ok() { t.clone() } else { format!("\"{t}\"") };
            let ok = tokio::task::spawn_blocking(move || dispatch(&format!("hl.dsp.focus({{ workspace = {lua_ws} }})"), &format!("workspace {t}")))
                .await
                .unwrap_or(false);
            if ok { Ok(()) } else { Err(PlatformError::Other("Hyprland refused the workspace switch".into())) }
        }
        Compositor::Kde => kde::switch_space(target).await,
        _ => Err(PlatformError::Unsupported("workspaces on this desktop")),
    }
}

/// Values that go inside a Lua string / keyword unquoted-safe.
fn safe(s: &str) -> bool {
    !s.is_empty() && s.len() < 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | 'x' | ':'))
}

/// (Lua, classic keyword) for one output of a setup.
pub(crate) fn monitor_rule(m: &MonitorSetup) -> Result<(String, String)> {
    if !safe(&m.output) || !safe(&m.mode) || !(m.position == "auto" || safe(&m.position.replace('-', ""))) {
        return Err(PlatformError::Other(format!("odd monitor setting for `{}`", m.output)));
    }
    if m.disabled {
        return Ok((format!("hl.monitor({{ output = \"{}\", disabled = true }})", m.output), format!("monitor {},disable", m.output)));
    }
    let scale = if m.scale > 0.0 { m.scale } else { 1.0 };
    Ok((
        format!(
            "hl.monitor({{ output = \"{}\", mode = \"{}\", position = \"{}\", scale = {}, transform = {} }})",
            m.output, m.mode, m.position, scale, m.transform
        ),
        format!("monitor {},{},{},{},transform,{}", m.output, m.mode, m.position, scale, m.transform),
    ))
}

pub async fn apply_monitors(setup: &[MonitorSetup]) -> Result<()> {
    match compositor() {
        Compositor::Hyprland => {
            let rules: Vec<(String, String)> = setup.iter().map(monitor_rule).collect::<Result<_>>()?;
            tokio::task::spawn_blocking(move || {
                for (lua, kw) in rules {
                    if !config_call(&lua, &kw) {
                        return Err(PlatformError::Other(format!("Hyprland refused: {kw}")));
                    }
                }
                Ok(())
            })
            .await
            .map_err(PlatformError::other)?
        }
        Compositor::Kde => kde::apply_monitors(setup).await,
        _ => Err(PlatformError::Unsupported("display setups on this desktop")),
    }
}

// ---- screenshots -------------------------------------------------------------------

pub async fn screenshot(path: &std::path::Path, what: Shot) -> Result<()> {
    use crate::desktop::which;
    let out = path.to_string_lossy().to_string();
    let run = |argv: Vec<String>| async move {
        let st = tokio::process::Command::new(&argv[0]).args(&argv[1..]).stdin(std::process::Stdio::null()).status().await?;
        if st.success() { Ok(()) } else { Err(PlatformError::Other(format!("{} failed", argv[0]))) }
    };
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    // Wayland compositors with screencopy (Hyprland, sway…): grim.
    if compositor() != Compositor::Kde && compositor() != Compositor::Gnome && which("grim") {
        let mut argv = s(&["grim"]);
        match what {
            Shot::Screen => {
                // The focused monitor only (a multi-monitor grab is huge).
                if let Some(m) = monitors().await.into_iter().find(|m| m.focused && m.enabled) {
                    argv.extend(s(&["-o", &m.name]));
                }
            }
            Shot::Window => {
                let w = windows().into_iter().find(|w| w.focused).ok_or_else(|| PlatformError::Other("no window is focused".into()))?;
                argv.extend(s(&["-g", &format!("{},{} {}x{}", w.at.0, w.at.1, w.size.0, w.size.1)]));
            }
            Shot::Area => {
                if !which("slurp") {
                    return Err(PlatformError::Other("picking an area needs slurp".into()));
                }
                let o = tokio::process::Command::new("slurp").output().await?;
                if !o.status.success() {
                    return Err(PlatformError::Other("cancelled".into()));
                }
                argv.extend(s(&["-g", String::from_utf8_lossy(&o.stdout).trim()]));
            }
        }
        argv.push(out);
        return run(argv).await;
    }
    if which("spectacle") {
        let mode = match what {
            Shot::Screen => "-m",
            Shot::Window => "-a",
            Shot::Area => "-r",
        };
        return run(s(&["spectacle", "-b", "-n", mode, "-o", &out])).await;
    }
    if which("gnome-screenshot") {
        let mut argv = s(&["gnome-screenshot", "-f", &out]);
        match what {
            Shot::Window => argv.push("-w".into()),
            Shot::Area => argv.push("-a".into()),
            Shot::Screen => {}
        }
        return run(argv).await;
    }
    if which("grim") {
        return run(s(&["grim", &out])).await;
    }
    if which("scrot") {
        return run(s(&["scrot", &out])).await;
    }
    Err(PlatformError::Other("no screenshot tool (grim, spectacle or gnome-screenshot)".into()))
}

// ---- KDE Plasma ------------------------------------------------------------------

mod kde {
    use super::*;
    use futures::StreamExt;

    const KWIN: &str = "org.kde.KWin";
    const VDM_PATH: &str = "/VirtualDesktopManager";
    const VDM: &str = "org.kde.KWin.VirtualDesktopManager";

    async fn conn() -> Result<zbus::Connection> {
        zbus::Connection::session().await.map_err(PlatformError::other)
    }

    async fn vdm(c: &zbus::Connection) -> Result<zbus::Proxy<'static>> {
        zbus::Proxy::new(c, KWIN, VDM_PATH, VDM).await.map_err(PlatformError::other)
    }

    /// (id, name) of each desktop, in order, and the current one's id.
    async fn desktops() -> Result<(Vec<(String, String)>, String)> {
        let c = conn().await?;
        let p = vdm(&c).await?;
        let list: Vec<(u32, String, String)> = p.get_property("desktops").await.map_err(PlatformError::other)?;
        let cur: String = p.get_property("current").await.map_err(PlatformError::other)?;
        let mut list = list;
        list.sort_by_key(|d| d.0);
        Ok((list.into_iter().map(|(_, id, name)| (id, name)).collect(), cur))
    }

    pub async fn spaces() -> Result<Vec<Space>> {
        let (list, cur) = desktops().await?;
        Ok(list
            .into_iter()
            .map(|(id, name)| Space { active: id == cur, id, name, windows: 0 })
            .collect())
    }

    pub async fn switch_space(target: &str) -> Result<()> {
        let (list, cur) = desktops().await?;
        let i = list.iter().position(|d| d.0 == cur).unwrap_or(0) as i64;
        let id = match target {
            "+1" | "-1" => {
                let n = list.len() as i64;
                let j = (i + if target == "+1" { 1 } else { -1 }).rem_euclid(n.max(1));
                list.get(j as usize).map(|d| d.0.clone())
            }
            t => list.iter().find(|d| d.0 == t || d.1 == t).map(|d| d.0.clone()),
        }
        .ok_or_else(|| PlatformError::Other(format!("no desktop `{target}`")))?;
        let c = conn().await?;
        vdm(&c).await?.set_property("current", id).await.map_err(PlatformError::other)?;
        Ok(())
    }

    /// Bumped on KWin's desktop signals (switches, adds, removes, renames).
    pub async fn changes() -> Option<watch::Receiver<u64>> {
        let c = conn().await.ok()?;
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .path(VDM_PATH)
            .ok()?
            .build();
        let mut s = zbus::MessageStream::for_match_rule(rule, &c, Some(16)).await.ok()?;
        let tx = watch::Sender::new(0u64);
        let rx = tx.subscribe();
        tokio::spawn(async move {
            let _keep = c;
            while s.next().await.is_some() {
                tx.send_modify(|n| *n = n.wrapping_add(1));
                if tx.is_closed() {
                    return;
                }
            }
        });
        Some(rx)
    }

    /// KWin's own shortcut for `op` (acts on the focused window).
    pub(crate) fn shortcut(op: &WinOp) -> Option<&'static str> {
        Some(match op {
            WinOp::Close => "Window Close",
            WinOp::Minimize => "Window Minimize",
            WinOp::Snap(s) => match s {
                Snap::Left => "Window Quick Tile Left",
                Snap::Right => "Window Quick Tile Right",
                Snap::Top => "Window Quick Tile Top",
                Snap::Bottom => "Window Quick Tile Bottom",
                Snap::TopLeft => "Window Quick Tile Top Left",
                Snap::TopRight => "Window Quick Tile Top Right",
                Snap::BottomLeft => "Window Quick Tile Bottom Left",
                Snap::BottomRight => "Window Quick Tile Bottom Right",
                Snap::Maximize => "Window Maximize",
                Snap::Fullscreen => "Window Fullscreen",
                Snap::Center => "Window Move Center",
                Snap::Float | Snap::Tile => return None,
            },
            _ => return None,
        })
    }

    pub async fn window_op(op: WinOp) -> Result<()> {
        let name = shortcut(&op).ok_or(PlatformError::Unsupported("that window action on KDE"))?;
        let c = conn().await?;
        c.call_method(Some("org.kde.kglobalaccel"), "/component/kwin", Some("org.kde.kglobalaccel.Component"), "invokeShortcut", &(name,))
            .await
            .map_err(PlatformError::other)?;
        Ok(())
    }

    /// From `kscreen-doctor -j`.
    pub async fn monitors() -> Vec<Monitor> {
        let Ok(o) = tokio::process::Command::new("kscreen-doctor").arg("-j").output().await else { return Vec::new() };
        let v: Value = serde_json::from_slice(&o.stdout).unwrap_or_default();
        parse_kscreen(&v)
    }

    pub(crate) fn parse_kscreen(v: &Value) -> Vec<Monitor> {
        v["outputs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|o| o["connected"].as_bool() != Some(false))
            .map(|o| {
                let cur = o["currentModeId"].as_str().unwrap_or_default();
                let mode = o["modes"].as_array().into_iter().flatten().find(|m| m["id"].as_str() == Some(cur));
                let rot = match o["rotation"].as_i64().unwrap_or(1) {
                    2 => 1,
                    4 => 2,
                    8 => 3,
                    _ => 0,
                };
                Monitor {
                    id: o["id"].as_i64().unwrap_or(0),
                    name: o["name"].as_str().unwrap_or_default().to_string(),
                    description: o["name"].as_str().unwrap_or_default().to_string(),
                    width: mode.and_then(|m| m["size"]["width"].as_u64()).unwrap_or(0) as u32,
                    height: mode.and_then(|m| m["size"]["height"].as_u64()).unwrap_or(0) as u32,
                    refresh: mode.and_then(|m| m["refreshRate"].as_f64()).unwrap_or(60.0) as f32,
                    x: o["pos"]["x"].as_i64().unwrap_or(0) as i32,
                    y: o["pos"]["y"].as_i64().unwrap_or(0) as i32,
                    scale: o["scale"].as_f64().unwrap_or(1.0) as f32,
                    transform: rot,
                    enabled: o["enabled"].as_bool().unwrap_or(true),
                    focused: o["priority"].as_i64() == Some(1),
                    reserved: [0; 4],
                }
            })
            .collect()
    }

    /// `kscreen-doctor` arguments for a setup.
    pub(crate) fn kscreen_args(setup: &[MonitorSetup]) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for m in setup {
            if !super::safe(&m.output) {
                return Err(PlatformError::Other(format!("odd output name `{}`", m.output)));
            }
            let o = &m.output;
            if m.disabled {
                out.push(format!("output.{o}.disable"));
                continue;
            }
            out.push(format!("output.{o}.enable"));
            if m.mode != "preferred" && super::safe(&m.mode) {
                out.push(format!("output.{o}.mode.{}", m.mode));
            }
            if let Some((x, y)) = m.position.split_once('x')
                && x.parse::<i32>().is_ok()
                && y.parse::<i32>().is_ok()
            {
                out.push(format!("output.{o}.position.{x},{y}"));
            }
            out.push(format!("output.{o}.scale.{}", if m.scale > 0.0 { m.scale } else { 1.0 }));
            let rot = ["normal", "right", "inverted", "left"][(m.transform % 4) as usize];
            out.push(format!("output.{o}.rotation.{rot}"));
        }
        Ok(out)
    }

    pub async fn apply_monitors(setup: &[MonitorSetup]) -> Result<()> {
        let args = kscreen_args(setup)?;
        let st = tokio::process::Command::new("kscreen-doctor").args(&args).status().await?;
        if st.success() { Ok(()) } else { Err(PlatformError::Other("kscreen-doctor failed".into())) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn clients() -> Value {
        json!([
            {"address":"0xa1","mapped":true,"class":"Firefox","title":"Docs","workspace":{"id":2,"name":"2"},"floating":false,"pid":10,"at":[0,30],"size":[960,1050],"monitor":0},
            {"address":"0xb2","mapped":true,"class":"kitty","title":"~","workspace":{"id":1,"name":"1"},"floating":true,"pid":11,"at":[5,35],"size":[800,600],"monitor":0},
            {"address":"0xc3","mapped":true,"class":"cider","title":"Cider","workspace":{"id":-98,"name":"special:minimized"},"floating":false,"pid":12,"at":[0,0],"size":[1,1],"monitor":0},
            {"address":"0xd4","mapped":true,"class":"scratch","title":"S","workspace":{"id":-99,"name":"special:magic"},"pid":13},
            {"address":"0xe5","mapped":false,"class":"hidden","title":"H","workspace":{"id":1,"name":"1"},"pid":14}
        ])
    }

    #[test]
    fn clients_parse_sorted_with_minimized_last() {
        let w = parse_clients(&clients(), "0xa1");
        let ids: Vec<&str> = w.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, ["0xb2", "0xa1", "0xc3"]);
        assert!(w[1].focused && w[2].minimized && w[0].floating);
        assert_eq!(w[1].app, "firefox");
    }

    #[test]
    fn spaces_parse() {
        let ws = json!([{"id":3,"name":"3","windows":1},{"id":1,"name":"1","windows":2},{"id":-98,"name":"special:minimized","windows":1}]);
        let mons = json!([{"focused":true,"activeWorkspace":{"id":3}}]);
        let s = parse_spaces(&ws, &mons);
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].id.as_str(), s[0].active, s[0].windows), ("1", false, 2));
        assert!(s[1].active);
    }

    fn mon() -> Monitor {
        Monitor { id: 0, width: 1920, height: 1080, scale: 1.0, reserved: [0, 30, 0, 0], focused: true, enabled: true, ..Default::default() }
    }

    #[test]
    fn every_step_names_the_window_and_starts_by_focusing_it() {
        let w = parse_clients(&clients(), "0xa1");
        for op in [
            WinOp::Close,
            WinOp::Minimize,
            WinOp::Snap(Snap::Left),
            WinOp::Snap(Snap::Maximize),
            WinOp::Snap(Snap::Tile),
            WinOp::ToSpace("3".into()),
        ] {
            let p = plan("0xa1", w.iter().find(|w| w.id == "0xa1"), &op, Some(&mon()), 2).unwrap();
            assert_eq!(p[0], focus_step("0xa1"), "{op:?}");
            for s in &p {
                assert!(s.lua.contains("address:0xa1"), "{op:?}: {}", s.lua);
                assert!(s.legacy.contains("address:0xa1") || s.legacy.starts_with("fullscreen"), "{op:?}: {}", s.legacy);
            }
        }
    }

    #[test]
    fn left_half_is_placed_in_the_usable_area() {
        let w = parse_clients(&clients(), "0xa1");
        let p = plan("0xa1", w.iter().find(|w| w.id == "0xa1"), &WinOp::Snap(Snap::Left), Some(&mon()), 2).unwrap();
        let legacy: Vec<&str> = p.iter().map(|s| s.legacy.as_str()).collect();
        assert_eq!(
            legacy,
            [
                "focuswindow address:0xa1",
                "setfloating address:0xa1",
                "resizewindowpixel exact 960 1050,address:0xa1",
                "movewindowpixel exact 0 30,address:0xa1"
            ]
        );
        assert_eq!(p[2].lua, "hl.dsp.window.resize({ x = 960, y = 1050, window = \"address:0xa1\" })");
    }

    #[test]
    fn minimized_window_comes_back_to_the_current_workspace() {
        let w = parse_clients(&clients(), "0xa1");
        let p = plan("0xc3", w.iter().find(|w| w.id == "0xc3"), &WinOp::Focus, Some(&mon()), 4).unwrap();
        assert_eq!(p[0].legacy, "movetoworkspacesilent 4,address:0xc3");
        assert_eq!(p[0].lua, "hl.dsp.window.move({ workspace = 4, follow = false, window = \"address:0xc3\" })");
        let m = plan("0xa1", None, &WinOp::Minimize, None, 4).unwrap();
        assert_eq!(m[1].lua, "hl.dsp.window.move({ workspace = \"special:minimized\", follow = false, window = \"address:0xa1\" })");
    }

    #[test]
    fn workspace_targets_are_checked() {
        assert!(check_space("e+1").is_ok());
        assert!(check_space("3").is_ok());
        assert!(check_space("3; exit").is_err());
        assert!(check_space("\" }) hl.dsp.exit() --").is_err());
    }

    #[test]
    fn monitor_rules() {
        let m = MonitorSetup { output: "DP-1".into(), mode: "2560x1440@144".into(), position: "1920x0".into(), scale: 1.25, transform: 0, disabled: false };
        let (lua, kw) = monitor_rule(&m).unwrap();
        assert_eq!(kw, "monitor DP-1,2560x1440@144,1920x0,1.25,transform,0");
        assert_eq!(lua, "hl.monitor({ output = \"DP-1\", mode = \"2560x1440@144\", position = \"1920x0\", scale = 1.25, transform = 0 })");
        let off = MonitorSetup { disabled: true, ..m.clone() };
        assert_eq!(monitor_rule(&off).unwrap().1, "monitor DP-1,disable");
        let bad = MonitorSetup { output: "DP-1\" }) hl.dsp.exit() --".into(), ..m.clone() };
        assert!(monitor_rule(&bad).is_err());
        let neg = MonitorSetup { position: "-1920x0".into(), ..m };
        assert!(monitor_rule(&neg).is_ok());
        assert_eq!(kde::kscreen_args(&[neg]).unwrap()[2], "output.DP-1.position.-1920,0");
    }

    #[test]
    fn monitors_parse() {
        let v = json!([{"id":0,"name":"eDP-1","description":"AU","width":1920,"height":1080,"refreshRate":60.049,"x":0,"y":0,"scale":1.0,"transform":0,"reserved":[0,30,0,0],"focused":true,"disabled":false}]);
        let m = &parse_monitors(&v)[0];
        assert_eq!((m.name.as_str(), m.reserved, m.focused, m.enabled), ("eDP-1", [0, 30, 0, 0], true, true));
    }

    /// Reads only (nothing is changed): `cargo test -p mira-platform live_read_only -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn live_read_only() {
        println!("compositor: {:?} {:?}", compositor(), crate::desktop::abilities());
        for w in windows() {
            let icon = crate::desktop::app_icon(&w.app).map(|b| b.len());
            println!("win {} {:?} {:?} ws={} focused={} min={} icon={icon:?} name={:?}", w.id, w.app, w.title, w.space, w.focused, w.minimized, crate::desktop::app_name(&w.app));
        }
        println!("spaces {:?}", spaces().await);
        println!("monitors {:?}", monitors().await);
        println!("setup {:?}", crate::desktop::current_setup().await);
        println!("backlights {:?}", crate::power::backlights());
        println!("ddc {:?}", crate::power::ddc_setup());
        let p = crate::power::power_profiles().await;
        println!("profiles {:?}", p.map(|r| r.borrow().clone()));
        let mut c = crate::desktop::clipboard_watch().expect("clipboard watch");
        let first = tokio::time::timeout(std::time::Duration::from_secs(2), c.recv()).await;
        println!("clipboard now: {:?}", first.ok().flatten().map(|t| t.chars().take(20).collect::<String>()));
    }

    #[test]
    fn kde_shortcuts() {
        assert_eq!(kde::shortcut(&WinOp::Snap(Snap::Left)), Some("Window Quick Tile Left"));
        assert_eq!(kde::shortcut(&WinOp::Focus), None);
    }
}
