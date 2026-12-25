//! GNOME (Mutter / GNOME Shell) over D-Bus.
//!
//! Without anything installed: input idle (`org.gnome.Mutter.IdleMonitor`),
//! the lock (`org.gnome.ScreenSaver`), whether the displays are off
//! (`org.gnome.Mutter.DisplayConfig` `PowerSaveMode`) and the monitors
//! (`DisplayConfig.GetCurrentState`). GNOME Shell keeps the window list and
//! workspaces to itself; the optional "Mira window bridge" extension
//! (`gnome-extension/`, installed from the admin panel on request, never
//! automatically) exports them at `/io/mira/Shell` on the Shell's bus name.
//! Without it, window features are reported as unavailable.

use crate::desktop::{Monitor, Snap, Space, Win, WinOp};
use crate::{PlatformError, Result};
use mira_proto::FocusInfo;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use tokio::sync::watch;
use tracing::{debug, info};
use zbus::zvariant::OwnedValue;

const SHELL: &str = "org.gnome.Shell";
const EXT_PATH: &str = "/io/mira/Shell";
const EXT_IFACE: &str = "io.mira.Shell";
pub const EXT_UUID: &str = "mira-windows@mira.app";
const EXT_METADATA: &str = include_str!("../../gnome-extension/mira-windows@mira.app/metadata.json");
const EXT_JS: &str = include_str!("../../gnome-extension/mira-windows@mira.app/extension.js");

static EXT: AtomicBool = AtomicBool::new(false);
static WINS: LazyLock<Mutex<Vec<Win>>> = LazyLock::new(|| Mutex::new(Vec::new()));

/// The window bridge extension answers.
pub fn extension_live() -> bool {
    EXT.load(Ordering::Relaxed)
}

pub fn windows() -> Vec<Win> {
    WINS.lock().unwrap().clone()
}

async fn call<B>(c: &zbus::Connection, method: &str, args: &B) -> Result<zbus::Message>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    c.call_method(Some(SHELL), EXT_PATH, Some(EXT_IFACE), method, args).await.map_err(PlatformError::other)
}

async fn json_call(c: &zbus::Connection, method: &str) -> Result<Value> {
    let r = call(c, method, &()).await?;
    let s: String = r.body().deserialize().map_err(PlatformError::other)?;
    serde_json::from_str(&s).map_err(PlatformError::other)
}

/// The extension's `Windows()` JSON as windows (minimized last).
pub(crate) fn parse_windows(v: &Value) -> Vec<Win> {
    let mut out: Vec<Win> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| {
            let id = w["id"].as_str()?.to_string();
            if !valid_id(&id) {
                return None;
            }
            let n = |k: &str| w[k].as_i64().unwrap_or(0) as i32;
            let ws = w["workspace"].as_i64().unwrap_or(-1);
            Some(Win {
                id,
                app: w["app"].as_str().unwrap_or_default().to_lowercase(),
                title: w["title"].as_str().unwrap_or_default().to_string(),
                space: if ws >= 0 { ws.to_string() } else { String::new() },
                space_id: ws + 1,
                focused: w["focused"].as_bool() == Some(true),
                minimized: w["minimized"].as_bool() == Some(true),
                floating: true,
                pid: w["pid"].as_i64().unwrap_or(0).max(0) as u32,
                at: (n("x"), n("y")),
                size: (n("w"), n("h")),
                monitor: w["monitor"].as_i64().unwrap_or(0),
            })
        })
        .collect();
    out.sort_by(|a, b| {
        let k = |w: &Win| if w.minimized { i64::MAX } else { w.space_id };
        k(a).cmp(&k(b)).then_with(|| a.id.parse::<u64>().unwrap_or(0).cmp(&b.id.parse::<u64>().unwrap_or(0)))
    });
    out
}

/// The extension's `Workspaces()` JSON.
pub(crate) fn parse_spaces(v: &Value) -> Vec<Space> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| {
            let i = w["index"].as_i64()?;
            Some(Space { id: i.to_string(), name: (i + 1).to_string(), active: w["active"].as_bool() == Some(true), windows: w["windows"].as_u64().unwrap_or(0) as u32 })
        })
        .collect()
}

/// Mutter window ids are integers.
pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() < 24 && id.bytes().all(|b| b.is_ascii_digit())
}

async fn refresh(c: &zbus::Connection, focus: &watch::Sender<Option<FocusInfo>>) -> bool {
    let Ok(v) = json_call(c, "Windows").await else {
        if EXT.swap(false, Ordering::Relaxed) {
            *WINS.lock().unwrap() = Vec::new();
            super::focus::windows_changed();
            super::focus::desktop_changed();
        }
        return false;
    };
    let wins = parse_windows(&v);
    if !EXT.swap(true, Ordering::Relaxed) {
        info!("GNOME: the Mira window bridge extension answers");
    }
    let f = wins.iter().find(|w| w.focused).map(|w| FocusInfo { app: w.app.clone(), title: w.title.clone() });
    let changed = {
        let mut cur = WINS.lock().unwrap();
        let changed = *cur != wins;
        *cur = wins;
        changed
    };
    if changed {
        super::focus::windows_changed();
    }
    super::focus::desktop_changed();
    focus.send_if_modified(|cur| {
        let c = *cur != f;
        *cur = f;
        c
    });
    true
}

/// Follows the extension's `Changed` signal (and the Shell restarting or
/// the extension being switched on later: looked for again every minute
/// while it's missing).
pub async fn run(focus: watch::Sender<Option<FocusInfo>>) {
    use futures::StreamExt;
    let Ok(c) = zbus::Connection::session().await else { return };
    let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).path(EXT_PATH).and_then(|b| b.interface(EXT_IFACE)).map(|b| b.member("Changed").map(|b| b.build()));
    let Ok(Ok(rule)) = rule else { return };
    let Ok(mut changes) = zbus::MessageStream::for_match_rule(rule, &c, Some(16)).await else { return };
    let mut live = refresh(&c, &focus).await;
    if !live {
        info!("GNOME: no window list without the Mira window bridge extension (admin panel → Desktop)");
    }
    loop {
        tokio::select! {
            m = changes.next() => {
                if m.is_none() { return }
                live = refresh(&c, &focus).await;
            }
            _ = tokio::time::sleep(std::time::Duration::from_secs(60)), if !live => {
                live = refresh(&c, &focus).await;
            }
        }
        if focus.is_closed() {
            return;
        }
    }
}

pub async fn spaces() -> Vec<Space> {
    let Ok(c) = zbus::Connection::session().await else { return Vec::new() };
    json_call(&c, "Workspaces").await.map(|v| parse_spaces(&v)).unwrap_or_default()
}

pub async fn switch_space(target: &str) -> Result<()> {
    let c = zbus::Connection::session().await.map_err(PlatformError::other)?;
    let list = json_call(&c, "Workspaces").await.map(|v| parse_spaces(&v)).map_err(|_| PlatformError::Unsupported("workspaces on GNOME without the Mira extension"))?;
    let cur = list.iter().position(|s| s.active).unwrap_or(0) as i64;
    let n = list.len() as i64;
    let i = match target {
        "+1" => (cur + 1).min(n - 1),
        "-1" => (cur - 1).max(0),
        t => t.parse::<i64>().map_err(|_| PlatformError::Other(format!("no workspace `{t}`")))?,
    };
    let r = call(&c, "SwitchWorkspace", &(i as i32,)).await?;
    if r.body().deserialize::<bool>().unwrap_or(false) { Ok(()) } else { Err(PlatformError::Other(format!("no workspace `{target}`"))) }
}

/// (op, arg) for the extension's `Op`.
pub(crate) fn op_args(op: &WinOp) -> Result<(&'static str, String)> {
    let place = |x: f32, y: f32, w: f32, h: f32| ("place", format!("{x},{y},{w},{h}"));
    Ok(match op {
        WinOp::Focus => ("focus", String::new()),
        WinOp::Close => ("close", String::new()),
        WinOp::Minimize => ("minimize", String::new()),
        WinOp::ToSpace(ws) => ("space", ws.parse::<u32>().map_err(|_| PlatformError::Other(format!("bad workspace `{ws}`")))?.to_string()),
        WinOp::Place { x, y, w, h } => place(*x, *y, *w, *h),
        WinOp::Snap(s) => match s {
            Snap::Maximize => ("maximize", String::new()),
            Snap::Fullscreen => ("fullscreen", String::new()),
            Snap::Float | Snap::Tile => return Err(PlatformError::Unsupported("tiling on GNOME")),
            other => {
                let (x, y, w, h) = other.area().expect("halves have an area");
                place(x, y, w, h)
            }
        },
    })
}

pub async fn window_op(id: Option<&str>, op: WinOp) -> Result<()> {
    if !extension_live() {
        return Err(PlatformError::Unsupported("window control on GNOME without the Mira extension"));
    }
    let id = match id {
        Some(i) => i.to_string(),
        None => windows().into_iter().find(|w| w.focused).map(|w| w.id).ok_or_else(|| PlatformError::Other("no window is focused".into()))?,
    };
    if !valid_id(&id) {
        return Err(PlatformError::Other("bad window id".into()));
    }
    let (op, arg) = op_args(&op)?;
    let c = zbus::Connection::session().await.map_err(PlatformError::other)?;
    let r = call(&c, "Op", &(id.as_str(), op, arg.as_str())).await?;
    if r.body().deserialize::<bool>().unwrap_or(false) { Ok(()) } else { Err(PlatformError::Other("that window is gone".into())) }
}

// ---- idle, lock, displays ------------------------------------------------------------

/// Milliseconds without input, from Mutter.
pub async fn idle_ms(c: &zbus::Connection) -> Option<u64> {
    let r = c
        .call_method(Some("org.gnome.Mutter.IdleMonitor"), "/org/gnome/Mutter/IdleMonitor/Core", Some("org.gnome.Mutter.IdleMonitor"), "GetIdletime", &())
        .await
        .ok()?;
    r.body().deserialize().ok()
}

/// `PowerSaveMode`: 0 on, 1 standby, 2 suspend, 3 off, -1 unknown.
pub async fn power_save_mode(c: &zbus::Connection) -> Option<i32> {
    let r = c
        .call_method(
            Some("org.gnome.Mutter.DisplayConfig"),
            "/org/gnome/Mutter/DisplayConfig",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.gnome.Mutter.DisplayConfig", "PowerSaveMode"),
        )
        .await
        .ok()?;
    let v: OwnedValue = r.body().deserialize().ok()?;
    i32::try_from(v).ok()
}

/// Displays off, from `PowerSaveMode` (None when unknown).
pub fn displays_off_from(mode: i32) -> Option<bool> {
    match mode {
        0 => Some(false),
        1..=3 => Some(true),
        _ => None,
    }
}

// ---- monitors --------------------------------------------------------------------

/// A mode of a physical monitor (from `GetCurrentState`).
#[derive(Clone, Debug, Default)]
pub(crate) struct GMode {
    pub width: i32,
    pub height: i32,
    pub refresh: f64,
    pub current: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct GPhys {
    pub connector: String,
    pub vendor: String,
    pub product: String,
    pub display_name: String,
    pub modes: Vec<GMode>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct GLogical {
    pub x: i32,
    pub y: i32,
    pub scale: f64,
    pub transform: u32,
    pub primary: bool,
    pub connectors: Vec<String>,
}

/// Physical monitors with their logical placement, in `GetCurrentState`
/// order (a monitor's id is its index there). Monitors without a logical
/// monitor are off.
pub(crate) fn to_monitors(phys: &[GPhys], logical: &[GLogical]) -> Vec<Monitor> {
    phys.iter()
        .enumerate()
        .map(|(i, p)| {
            let l = logical.iter().find(|l| l.connectors.contains(&p.connector));
            let mode = p.modes.iter().find(|m| m.current);
            let desc = if p.display_name.is_empty() { format!("{} {}", p.vendor, p.product).trim().to_string() } else { p.display_name.clone() };
            Monitor {
                id: i as i64,
                name: p.connector.clone(),
                description: desc,
                width: mode.map_or(0, |m| m.width.max(0) as u32),
                height: mode.map_or(0, |m| m.height.max(0) as u32),
                refresh: mode.map_or(60.0, |m| m.refresh as f32),
                x: l.map_or(0, |l| l.x),
                y: l.map_or(0, |l| l.y),
                scale: l.map_or(1.0, |l| l.scale as f32),
                transform: l.map_or(0, |l| (l.transform % 8) as u8),
                enabled: l.is_some() && mode.is_some(),
                focused: l.is_some_and(|l| l.primary),
                reserved: [0; 4],
            }
        })
        .collect()
}

type Props = HashMap<String, OwnedValue>;
type Spec = (String, String, String, String);
type DMode = (String, i32, i32, f64, f64, Vec<f64>, Props);
type DPhys = (Spec, Vec<DMode>, Props);
type DLogical = (i32, i32, f64, u32, bool, Vec<Spec>, Props);

fn prop_bool(p: &Props, k: &str) -> bool {
    p.get(k).and_then(|v| bool::try_from(v).ok()).unwrap_or(false)
}

pub async fn monitors() -> Vec<Monitor> {
    let Ok(c) = zbus::Connection::session().await else { return Vec::new() };
    let r = c
        .call_method(Some("org.gnome.Mutter.DisplayConfig"), "/org/gnome/Mutter/DisplayConfig", Some("org.gnome.Mutter.DisplayConfig"), "GetCurrentState", &())
        .await;
    let Ok(r) = r else { return Vec::new() };
    let state: zbus::Result<(u32, Vec<DPhys>, Vec<DLogical>, Props)> = r.body().deserialize();
    let Ok((_, phys, logical, _)) = state else {
        debug!("GNOME: unexpected GetCurrentState reply");
        return Vec::new();
    };
    let phys: Vec<GPhys> = phys
        .into_iter()
        .map(|(spec, modes, props)| GPhys {
            display_name: props.get("display-name").and_then(|v| String::try_from(v.try_clone().ok()?).ok()).unwrap_or_default(),
            connector: spec.0,
            vendor: spec.1,
            product: spec.2,
            modes: modes.into_iter().map(|(_, w, h, r, _, _, p)| GMode { width: w, height: h, refresh: r, current: prop_bool(&p, "is-current") }).collect(),
        })
        .collect();
    let logical: Vec<GLogical> = logical
        .into_iter()
        .map(|(x, y, scale, transform, primary, specs, _)| GLogical { x, y, scale, transform, primary, connectors: specs.into_iter().map(|s| s.0).collect() })
        .collect();
    to_monitors(&phys, &logical)
}

// ---- notifications ---------------------------------------------------------------

/// The extension's version that can press and dismiss notifications.
const PRESSES: u32 = 2;

/// The extension is there and new enough to press and dismiss.
pub async fn can_press(c: &zbus::Connection) -> bool {
    match call(c, "Version", &()).await {
        Ok(m) => m.body().deserialize::<u32>().is_ok_and(|v| v >= PRESSES),
        Err(_) => false,
    }
}

/// Which of the Shell's buttons `key` is: it keeps them in the app's order,
/// without "default" (the notification itself: -1) and without their keys.
fn nth(key: &str, actions: &[(String, String)]) -> Option<(i32, String)> {
    if key == "default" {
        return actions.iter().any(|(k, _)| k == key).then(|| (-1, String::new()));
    }
    let mut buttons = actions.iter().filter(|(k, _)| k != "default");
    let i = buttons.clone().position(|(k, _)| k == key)?;
    Some((i32::try_from(i).ok()?, buttons.nth(i)?.1.clone()))
}

pub async fn dismiss(c: &zbus::Connection, id: u32) -> std::result::Result<(), String> {
    let m = call(c, "DismissNotification", &(id,)).await.map_err(|e| e.to_string())?;
    if m.body().deserialize::<bool>().unwrap_or(false) { Ok(()) } else { Err("that notification is gone".into()) }
}

pub async fn press(c: &zbus::Connection, id: u32, key: &str, actions: &[(String, String)]) -> std::result::Result<(), String> {
    let gone = || "that notification or button is gone".to_string();
    let (i, label) = nth(key, actions).ok_or_else(gone)?;
    let m = call(c, "PressNotification", &(id, i, label.as_str())).await.map_err(|e| e.to_string())?;
    if m.body().deserialize::<bool>().unwrap_or(false) { Ok(()) } else { Err(gone()) }
}

// ---- the extension ---------------------------------------------------------------

/// Where GNOME Shell looks for the user's extensions.
fn extension_dir() -> Option<std::path::PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".local/share")))?;
    Some(data.join("gnome-shell/extensions").join(EXT_UUID))
}

/// Installed in the user's extensions folder.
pub fn extension_installed() -> bool {
    extension_dir().is_some_and(|d| d.join("metadata.json").is_file())
}

/// Installed, but an older one than this Mira brings (it's never replaced
/// without asking).
pub fn extension_outdated() -> bool {
    extension_dir().and_then(|d| std::fs::read(d.join("extension.js")).ok()).is_some_and(|js| js != EXT_JS.as_bytes())
}

/// Copies the extension into the user's extensions folder and asks GNOME
/// Shell to enable it. Only ever called from the admin panel, at the
/// user's request. On Wayland the Shell picks up a newly installed
/// extension at the next login.
pub async fn install_extension() -> Result<String> {
    let dir = extension_dir().ok_or_else(|| PlatformError::Other("no home directory".into()))?;
    let update = extension_live() && extension_outdated();
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("metadata.json"), EXT_METADATA)?;
    std::fs::write(dir.join("extension.js"), EXT_JS)?;
    // Through the Shell first (no tool needed), then the CLI.
    let mut enabled = false;
    if let Ok(c) = zbus::Connection::session().await {
        enabled = c
            .call_method(Some(SHELL), "/org/gnome/Shell", Some("org.gnome.Shell.Extensions"), "EnableExtension", &(EXT_UUID,))
            .await
            .ok()
            .and_then(|r| r.body().deserialize::<bool>().ok())
            .unwrap_or(false);
    }
    if !enabled && crate::desktop::which("gnome-extensions") {
        enabled = tokio::process::Command::new("gnome-extensions").args(["enable", EXT_UUID]).status().await.is_ok_and(|s| s.success());
    }
    Ok(if update {
        "Updated. Log out and back in to load it.".into()
    } else if extension_live() {
        "The extension is on.".into()
    } else if enabled {
        "Installed and switched on. If windows don't show up in a few seconds, log out and back in (GNOME loads new extensions at login on Wayland).".into()
    } else {
        "Installed. Log out and back in, then switch on \"Mira window bridge\" in the Extensions app.".into()
    })
}

/// Switches the extension off and removes its files (admin panel only).
pub async fn remove_extension() -> Result<()> {
    if let Ok(c) = zbus::Connection::session().await {
        let _ = c.call_method(Some(SHELL), "/org/gnome/Shell", Some("org.gnome.Shell.Extensions"), "DisableExtension", &(EXT_UUID,)).await;
    }
    if let Some(d) = extension_dir()
        && d.join("metadata.json").is_file()
    {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extension_windows_parse() {
        let v = json!([
            {"id":"2874903911","app":"org.gnome.Nautilus","title":"Home","pid":4100,"minimized":false,"focused":true,"maximized":false,"fullscreen":false,"workspace":0,"monitor":0,"x":10,"y":40,"w":900,"h":700},
            {"id":"2874903915","app":"firefox","title":"Mozilla Firefox","pid":4200,"minimized":true,"focused":false,"maximized":true,"fullscreen":false,"workspace":1,"monitor":1,"x":1920,"y":0,"w":1920,"h":1080},
            {"id":"2874903920","app":"org.gnome.Console","title":"~","pid":4300,"minimized":false,"focused":false,"workspace":-1,"monitor":0,"x":0,"y":0,"w":600,"h":400},
            {"id":"12); rm","app":"x"}
        ]);
        let w = parse_windows(&v);
        let ids: Vec<&str> = w.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, ["2874903920", "2874903911", "2874903915"]);
        assert_eq!((w[0].space.as_str(), w[1].space.as_str()), ("", "0"));
        assert!(w[1].focused && w[2].minimized);
        assert_eq!((w[1].app.as_str(), w[2].monitor, w[2].at), ("org.gnome.nautilus", 1, (1920, 0)));
    }

    #[test]
    fn notification_buttons_by_place() {
        let a = [("reply", "Reply"), ("default", "Open"), ("read", "Mark as read")].map(|(k, l)| (k.to_string(), l.to_string()));
        assert_eq!(nth("default", &a), Some((-1, String::new())));
        assert_eq!(nth("reply", &a), Some((0, "Reply".into())));
        assert_eq!(nth("read", &a), Some((1, "Mark as read".into())));
        assert_eq!(nth("delete", &a), None);
        assert_eq!(nth("default", &a[2..]), None, "it can't be clicked");
    }

    #[test]
    fn extension_workspaces_parse() {
        let s = parse_spaces(&json!([{"index":0,"active":false,"windows":2},{"index":1,"active":true,"windows":0}]));
        assert_eq!(s.len(), 2);
        assert_eq!((s[1].id.as_str(), s[1].name.as_str(), s[1].active, s[0].windows), ("1", "2", true, 2));
    }

    #[test]
    fn ops_for_the_extension() {
        assert_eq!(op_args(&WinOp::Snap(Snap::Right)).unwrap(), ("place", "0.5,0,0.5,1".to_string()));
        assert_eq!(op_args(&WinOp::ToSpace("2".into())).unwrap(), ("space", "2".to_string()));
        assert!(op_args(&WinOp::ToSpace("2,1".into())).is_err());
        assert!(matches!(op_args(&WinOp::Snap(Snap::Tile)), Err(PlatformError::Unsupported(_))));
        assert_eq!(op_args(&WinOp::Snap(Snap::Maximize)).unwrap().0, "maximize");
    }

    #[test]
    fn power_save_modes() {
        assert_eq!(displays_off_from(0), Some(false));
        assert_eq!(displays_off_from(3), Some(true));
        assert_eq!(displays_off_from(-1), None);
    }

    #[test]
    fn display_config_monitors() {
        // GetCurrentState of a laptop with an external screen at 1.25x; a
        // third monitor connected but switched off.
        let phys = vec![
            GPhys {
                connector: "eDP-1".into(),
                vendor: "BOE".into(),
                product: "0x0bca".into(),
                display_name: "Built-in display".into(),
                modes: vec![GMode { width: 2880, height: 1800, refresh: 60.001, current: true }, GMode { width: 1920, height: 1200, refresh: 60.0, current: false }],
            },
            GPhys { connector: "DP-2".into(), vendor: "DEL".into(), product: "DELL U2719D".into(), display_name: String::new(), modes: vec![GMode { width: 2560, height: 1440, refresh: 59.951, current: true }] },
            GPhys { connector: "HDMI-1".into(), vendor: "GSM".into(), product: "LG".into(), display_name: "LG".into(), modes: vec![GMode { width: 1920, height: 1080, refresh: 60.0, current: false }] },
        ];
        let logical = vec![
            GLogical { x: 0, y: 0, scale: 2.0, transform: 0, primary: true, connectors: vec!["eDP-1".into()] },
            GLogical { x: 1440, y: 0, scale: 1.25, transform: 1, primary: false, connectors: vec!["DP-2".into()] },
        ];
        let m = to_monitors(&phys, &logical);
        assert_eq!((m[0].name.as_str(), m[0].description.as_str(), m[0].width, m[0].focused, m[0].enabled), ("eDP-1", "Built-in display", 2880, true, true));
        assert_eq!(m[0].usable(), (0, 0, 1440, 900));
        assert_eq!((m[1].description.as_str(), m[1].x, m[1].transform, m[1].scale), ("DEL DELL U2719D", 1440, 1, 1.25));
        assert!(!m[2].enabled);
    }

    #[test]
    fn the_extension_ships_in_the_binary() {
        let meta: Value = serde_json::from_str(EXT_METADATA).unwrap();
        assert_eq!(meta["uuid"], EXT_UUID);
        assert!(EXT_JS.contains("'/io/mira/Shell'") && EXT_JS.contains("io.mira.Shell"));
    }
}
