//! KDE Plasma windows through KWin scripting. KWin lists windows only to
//! its own scripts, so Mira loads one (over `org.kde.kwin.Scripting`) that
//! sends the list back over D-Bus to an object on Mira's own connection
//! whenever it changes (windows opened, closed, retitled, focused,
//! minimized, moved to another desktop or screen). Window operations are
//! short one-shot scripts, unloaded right after. Scripts live in
//! `$XDG_RUNTIME_DIR/mira/`; nothing is written to the user's KWin config,
//! and the watcher is unloaded and loaded again when mirad restarts.
//!
//! Works with Plasma 6 (`windowList`, `activeWindow`) and Plasma 5
//! (`clientList`, `activeClient`).

use crate::desktop::{Snap, Win, WinOp};
use crate::{PlatformError, Result};
use mira_proto::FocusInfo;
use serde_json::Value;
use std::sync::{LazyLock, Mutex};
use tokio::sync::watch;
use tracing::{debug, info};

const KWIN: &str = "org.kde.KWin";
const SCRIPTING: &str = "org.kde.kwin.Scripting";
const SCRIPT: &str = "org.kde.kwin.Script";
const PATH: &str = "/io/mira/KWin";
const WATCHER: &str = "mira-windows";

/// The watcher script. `%SERVICE%` becomes Mira's unique bus name.
const WATCH_JS: &str = r#"
const SERVICE = "%SERVICE%", PATH = "/io/mira/KWin", IFACE = "io.mira.KWin";
const ws = workspace;
const P6 = typeof ws.windowList === "function";
function all() { return P6 ? ws.windowList() : ws.clientList(); }
function active() { return P6 ? ws.activeWindow : ws.activeClient; }
function desks(w) {
  if (w.onAllDesktops) return [];
  if (P6 && w.desktops) return w.desktops.map(d => String(d.id));
  return [String(w.desktop)];
}
function deskIndex(w) {
  if (w.onAllDesktops) return 0;
  if (P6 && w.desktops && w.desktops.length) return ws.desktops.indexOf(w.desktops[0]) + 1;
  return w.desktop | 0;
}
function push(gone) {
  const a = active();
  const out = [];
  for (const w of all()) {
    if (w === gone || !w.normalWindow || w.skipTaskbar) continue;
    const g = w.frameGeometry || w.geometry;
    out.push({
      id: String(w.internalId), app: String(w.resourceClass || ""), title: String(w.caption || ""),
      pid: w.pid | 0, minimized: !!w.minimized, focused: w === a, fullscreen: !!w.fullScreen,
      desktops: desks(w), desktop: deskIndex(w),
      x: Math.round(g.x), y: Math.round(g.y), w: Math.round(g.width), h: Math.round(g.height),
      output: w.output ? String(w.output.name) : String(w.screen)
    });
  }
  callDBus(SERVICE, PATH, IFACE, "Windows", JSON.stringify(out));
}
const SIGNALS = ["captionChanged", "minimizedChanged", "desktopsChanged", "desktopChanged", "outputChanged",
  "screenChanged", "fullScreenChanged", "maximizedChanged", "interactiveMoveResizeFinished", "clientFinishUserMovedResized"];
function follow(w) {
  for (const s of SIGNALS) if (w[s] && typeof w[s].connect === "function") w[s].connect(() => push());
}
for (const w of all()) follow(w);
(P6 ? ws.windowAdded : ws.clientAdded).connect(w => { follow(w); push(); });
(P6 ? ws.windowRemoved : ws.clientRemoved).connect(w => push(w));
(P6 ? ws.windowActivated : ws.clientActivated).connect(() => push());
push();
"#;

/// What the watcher last sent.
#[derive(Default)]
struct State {
    wins: Vec<Win>,
    /// The script is loaded and has reported at least once.
    live: bool,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));

/// The window list (empty until the watcher reports).
pub fn windows() -> Vec<Win> {
    STATE.lock().unwrap().wins.clone()
}

/// The watcher is running.
pub fn live() -> bool {
    STATE.lock().unwrap().live
}

/// A KWin window id: `{8-4-4-4-12}` hex (KWin's `internalId`).
pub(crate) fn valid_id(id: &str) -> bool {
    let inner = id.strip_prefix('{').and_then(|s| s.strip_suffix('}')).unwrap_or(id);
    let parts: Vec<&str> = inner.split('-').collect();
    parts.len() == 5 && parts.iter().zip([8, 4, 4, 4, 12]).all(|(p, n)| p.len() == n && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The watcher's JSON as windows, in a steady order (by desktop, then id).
/// `monitor_of` maps an output name to its monitor id.
pub(crate) fn parse(json: &str, monitor_of: impl Fn(&str) -> i64) -> Vec<Win> {
    let v: Value = serde_json::from_str(json).unwrap_or_default();
    let mut out: Vec<Win> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| {
            let id = w["id"].as_str()?.to_string();
            if !valid_id(&id) {
                return None;
            }
            let n = |k: &str| w[k].as_f64().unwrap_or(0.0).round() as i32;
            let desk = w["desktops"].as_array().and_then(|d| d.first()).and_then(|d| d.as_str()).unwrap_or_default().to_string();
            Some(Win {
                id,
                app: w["app"].as_str().unwrap_or_default().to_lowercase(),
                title: w["title"].as_str().unwrap_or_default().to_string(),
                space: desk,
                space_id: w["desktop"].as_i64().unwrap_or(0),
                focused: w["focused"].as_bool() == Some(true),
                minimized: w["minimized"].as_bool() == Some(true),
                floating: true,
                pid: w["pid"].as_i64().unwrap_or(0).max(0) as u32,
                at: (n("x"), n("y")),
                size: (n("w"), n("h")),
                monitor: monitor_of(w["output"].as_str().unwrap_or_default()),
            })
        })
        .collect();
    out.sort_by(|a, b| {
        let k = |w: &Win| if w.minimized { i64::MAX } else { w.space_id };
        k(a).cmp(&k(b)).then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// Output name → monitor id (kscreen's), filled by `desktop::monitors`.
pub(crate) static OUTPUT_IDS: LazyLock<Mutex<Vec<(String, i64)>>> = LazyLock::new(|| Mutex::new(Vec::new()));

fn monitor_of(name: &str) -> i64 {
    OUTPUT_IDS.lock().unwrap().iter().find(|(n, _)| n == name).map_or(0, |(_, i)| *i)
}

/// Receives the watcher's reports. Only KWin may send them.
struct Bridge {
    kwin: Option<String>,
    focus: watch::Sender<Option<FocusInfo>>,
}

#[zbus::interface(name = "io.mira.KWin")]
impl Bridge {
    fn windows(&self, #[zbus(header)] hdr: zbus::message::Header<'_>, json: String) {
        let sender = hdr.sender().map(|s| s.to_string());
        if self.kwin.is_some() && sender != self.kwin {
            debug!(?sender, "kwin bridge: ignored a report from someone else");
            return;
        }
        let wins = parse(&json, monitor_of);
        let focus = wins.iter().find(|w| w.focused).map(|w| FocusInfo { app: w.app.clone(), title: w.title.clone() });
        let changed = {
            let mut st = STATE.lock().unwrap();
            st.live = true;
            let changed = st.wins != wins;
            st.wins = wins;
            changed
        };
        if changed {
            super::focus::windows_changed();
            super::focus::desktop_changed();
        }
        self.focus.send_if_modified(|cur| {
            let c = *cur != focus;
            *cur = focus;
            c
        });
    }
}

fn script_dir() -> Option<std::path::PathBuf> {
    let d = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("mira");
    std::fs::create_dir_all(&d).ok()?;
    Some(d)
}

/// Loads and runs a script file under `name` (Plasma 6 and 5 paths).
async fn load_and_run(c: &zbus::Connection, path: &str, name: &str) -> Result<()> {
    let _ = c.call_method(Some(KWIN), "/Scripting", Some(SCRIPTING), "unloadScript", &(name,)).await;
    let r = c.call_method(Some(KWIN), "/Scripting", Some(SCRIPTING), "loadScript", &(path, name)).await.map_err(PlatformError::other)?;
    let id: i32 = r.body().deserialize().map_err(PlatformError::other)?;
    if id < 0 {
        return Err(PlatformError::Other("KWin refused the script".into()));
    }
    for p in [format!("/Scripting/Script{id}"), format!("/{id}")] {
        if c.call_method(Some(KWIN), p.as_str(), Some(SCRIPT), "run", &()).await.is_ok() {
            return Ok(());
        }
    }
    // Older KWin: start every loaded script.
    c.call_method(Some(KWIN), "/Scripting", Some(SCRIPTING), "start", &()).await.map_err(PlatformError::other)?;
    Ok(())
}

/// Serves the bridge, loads the watcher and follows virtual-desktop
/// signals. Returns when the session bus or KWin can't be reached.
pub async fn run(focus: watch::Sender<Option<FocusInfo>>) {
    use futures::StreamExt;
    let Ok(c) = zbus::Connection::session().await else { return };
    let kwin = c
        .call_method(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", Some("org.freedesktop.DBus"), "GetNameOwner", &(KWIN,))
        .await
        .ok()
        .and_then(|r| r.body().deserialize::<String>().ok());
    if kwin.is_none() {
        info!("KDE: KWin isn't on the session bus; no window list");
        return;
    }
    if let Err(e) = c.object_server().at(PATH, Bridge { kwin: kwin.clone(), focus }).await {
        debug!(%e, "kwin bridge");
        return;
    }
    let Some(me) = c.unique_name().map(|n| n.to_string()) else { return };
    let Some(dir) = script_dir() else { return };
    let file = dir.join("kwin-windows.js");
    if std::fs::write(&file, WATCH_JS.replace("%SERVICE%", &me)).is_err() {
        return;
    }
    match load_and_run(&c, &file.to_string_lossy(), WATCHER).await {
        Ok(()) => info!("KDE: following windows through a KWin script"),
        Err(e) => {
            info!(%e, "KDE: KWin scripting unavailable; no window list");
            return;
        }
    }
    // Desktop switches, adds, removes and renames.
    let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).path("/VirtualDesktopManager").map(|b| b.build());
    let mut vdm = match rule {
        Ok(r) => zbus::MessageStream::for_match_rule(r, &c, Some(16)).await.ok(),
        Err(_) => None,
    };
    super::focus::desktop_changed();
    loop {
        match vdm.as_mut() {
            Some(s) => match s.next().await {
                Some(_) => super::focus::desktop_changed(),
                None => vdm = None,
            },
            None => std::future::pending::<()>().await,
        }
    }
}

// ---- operations ----------------------------------------------------------------------

/// A one-shot script doing `body` to the window `id` (bound as `w`).
pub(crate) fn op_script(id: &str, body: &str) -> String {
    format!(
        "(function () {{\n  const ws = workspace;\n  const P6 = typeof ws.windowList === \"function\";\n  const list = P6 ? ws.windowList() : ws.clientList();\n  const w = list.find(x => String(x.internalId) === {});\n  if (!w) return;\n  {body}\n}})();\n",
        serde_json::to_string(id).unwrap_or_default()
    )
}

const FOCUS: &str = "if (w.minimized) w.minimized = false;\n  if (P6) ws.activeWindow = w; else ws.activeClient = w;";

/// Frame `w` over a fraction of its screen's usable area.
fn place(x: f32, y: f32, fw: f32, fh: f32) -> String {
    let c = |v: f32| v.clamp(0.0, 1.0);
    format!(
        "if (w.fullScreen) w.fullScreen = false;\n  if (w.setMaximize) w.setMaximize(false, false);\n  const a = ws.clientArea(KWin.MaximizeArea, w);\n  const r = {{ x: Math.round(a.x + {} * a.width), y: Math.round(a.y + {} * a.height), width: Math.max(50, Math.round({} * a.width)), height: Math.max(50, Math.round({} * a.height)) }};\n  if (P6) w.frameGeometry = r; else w.geometry = r;\n  {FOCUS}",
        c(x),
        c(y),
        c(fw),
        c(fh)
    )
}

/// The script body for `op`. `desk` is the target desktop's (id, 1-based
/// index) for [WinOp::ToSpace].
pub(crate) fn op_body(op: &WinOp, desk: Option<(&str, usize)>) -> Result<String> {
    Ok(match op {
        WinOp::Focus => FOCUS.to_string(),
        WinOp::Close => "w.closeWindow();".into(),
        WinOp::Minimize => "w.minimized = true;".into(),
        WinOp::ToSpace(_) => {
            let (id, n) = desk.ok_or_else(|| PlatformError::Other("no such desktop".into()))?;
            let id = serde_json::to_string(id).unwrap_or_default();
            format!("if (P6) {{ const d = ws.desktops.find(d => String(d.id) === {id}); if (d) w.desktops = [d]; }} else {{ w.desktop = {n}; }}")
        }
        WinOp::Place { x, y, w, h } => place(*x, *y, *w, *h),
        WinOp::Snap(s) => match s {
            Snap::Maximize => "const a = ws.clientArea(KWin.MaximizeArea, w);\n  const g = w.frameGeometry || w.geometry;\n  const full = g.width >= a.width && g.height >= a.height;\n  w.setMaximize(!full, !full);".into(),
            Snap::Fullscreen => "w.fullScreen = !w.fullScreen;".into(),
            Snap::Float | Snap::Tile => return Err(PlatformError::Unsupported("tiling on KDE")),
            other => {
                let (x, y, fw, fh) = other.area().expect("halves have an area");
                place(x, y, fw, fh)
            }
        },
    })
}

static OPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Runs `op` on window `id` with a one-shot script.
pub async fn window_op(id: &str, op: &WinOp, desk: Option<(&str, usize)>) -> Result<()> {
    if !valid_id(id) {
        return Err(PlatformError::Other("bad window id".into()));
    }
    let body = op_body(op, desk)?;
    let c = zbus::Connection::session().await.map_err(PlatformError::other)?;
    let dir = script_dir().ok_or_else(|| PlatformError::Other("no runtime dir".into()))?;
    let n = OPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("mira-op-{}-{n}", std::process::id());
    let file = dir.join(format!("{name}.js"));
    std::fs::write(&file, op_script(id, &body))?;
    let res = load_and_run(&c, &file.to_string_lossy(), &name).await;
    // The script runs from KWin's event loop: give it a moment.
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let _ = c.call_method(Some(KWIN), "/Scripting", Some(SCRIPTING), "unloadScript", &(name.as_str(),)).await;
    let _ = std::fs::remove_file(&file);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the watcher sends on Plasma 6 (two desktops; one window on all).
    const REPORT: &str = r#"[
      {"id":"{0f6a7e3c-2b1d-4c8e-9a51-6d2f3e4b5a69}","app":"org.kde.dolphin","title":"Home — Dolphin","pid":2101,"minimized":false,"focused":true,"fullscreen":false,"desktops":["a1b2c3d4-0000-4000-8000-000000000001"],"desktop":1,"x":0,"y":0,"w":1280,"h":1400,"output":"DP-1"},
      {"id":"{9d1e2f3a-4b5c-4d6e-8f70-81a2b3c4d5e6}","app":"firefox","title":"Mozilla Firefox","pid":2200,"minimized":true,"focused":false,"fullscreen":false,"desktops":["a1b2c3d4-0000-4000-8000-000000000002"],"desktop":2,"x":10.4,"y":20,"w":800,"h":600,"output":"HDMI-A-1"},
      {"id":"{11111111-2222-4333-8444-555555555555}","app":"org.kde.konsole","title":"~ : fish","pid":2300,"minimized":false,"focused":false,"fullscreen":false,"desktops":[],"desktop":0,"x":5,"y":5,"w":600,"h":400,"output":"DP-1"},
      {"id":"bogus; rm","app":"x","title":"y"}
    ]"#;

    #[test]
    fn watcher_report_parses() {
        let w = parse(REPORT, |o| if o == "HDMI-A-1" { 2 } else { 1 });
        let apps: Vec<&str> = w.iter().map(|w| w.app.as_str()).collect();
        assert_eq!(apps, ["org.kde.konsole", "org.kde.dolphin", "firefox"]);
        assert_eq!(w[0].space, ""); // on every desktop
        assert!(w[1].focused && w[2].minimized);
        assert_eq!((w[2].at, w[2].size, w[2].monitor, w[2].pid), ((10, 20), (800, 600), 2, 2200));
        assert_eq!(w[1].space, "a1b2c3d4-0000-4000-8000-000000000001");
    }

    #[test]
    fn ids_are_checked() {
        assert!(valid_id("{0f6a7e3c-2b1d-4c8e-9a51-6d2f3e4b5a69}"));
        assert!(valid_id("0f6a7e3c-2b1d-4c8e-9a51-6d2f3e4b5a69"));
        assert!(!valid_id("{0f6a7e3c-2b1d-4c8e-9a51-6d2f3e4b5a6\"}"));
        assert!(!valid_id("\"); workspace.activeWindow = null; (\""));
    }

    #[test]
    fn op_scripts() {
        let s = op_script("{0f6a7e3c-2b1d-4c8e-9a51-6d2f3e4b5a69}", &op_body(&WinOp::Close, None).unwrap());
        assert!(s.contains("String(x.internalId) === \"{0f6a7e3c-2b1d-4c8e-9a51-6d2f3e4b5a69}\""));
        assert!(s.contains("w.closeWindow();"));
        let left = op_body(&WinOp::Snap(Snap::Left), None).unwrap();
        assert!(left.contains("a.x + 0 * a.width") && left.contains("Math.round(0.5 * a.width)"));
        let to = op_body(&WinOp::ToSpace("x".into()), Some(("a1b2\"c", 2))).unwrap();
        assert!(to.contains("=== \"a1b2\\\"c\"") && to.contains("w.desktop = 2"));
        assert!(op_body(&WinOp::ToSpace("x".into()), None).is_err());
        assert!(matches!(op_body(&WinOp::Snap(Snap::Tile), None), Err(PlatformError::Unsupported(_))));
    }

    #[test]
    fn watcher_script_has_the_service() {
        let s = WATCH_JS.replace("%SERVICE%", ":1.42");
        assert!(s.contains("const SERVICE = \":1.42\""));
        assert!(!s.contains('%'));
    }
}
