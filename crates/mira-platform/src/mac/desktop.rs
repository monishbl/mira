//! Windows, monitors, screenshots and the clipboard on macOS.
//!
//! - **Window list**: `CGWindowListCopyWindowInfo` (on-screen, normal
//!   layer), front to back, so the first is the focused one. Titles of
//!   other apps' windows need the Screen Recording permission; without it
//!   the app name stands in.
//! - **Window control** (focus, close, minimize, halves, place, fullscreen):
//!   System Events (Accessibility) through `osascript`. No workspaces:
//!   macOS has no public Spaces API.
//! - **Monitors**: CoreGraphics; the menu bar and Dock come from
//!   `NSScreen.visibleFrame` (asked once per call through JXA).
//! - **Screenshots**: `screencapture`.
//! - **Clipboard watch**: `NSPasteboard.changeCount`, read in-process twice a
//!   second; copies marked concealed or transient (password managers) are
//!   skipped.

use super::{cf, jxa, osascript, quote};
use crate::desktop::{Monitor, Shot, Snap, Win, WinOp};
use crate::{PlatformError, Result};
use core_graphics::display::CGDisplay;
use core_graphics::window::{copy_window_info, kCGNullWindowID, kCGWindowListExcludeDesktopElements, kCGWindowListOptionOnScreenOnly};
use std::time::Duration;
use tokio::sync::watch;

/// A window as CoreGraphics lists it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CgWin {
    pub number: i64,
    pub pid: i32,
    pub owner: String,
    pub title: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Normal on-screen windows, front to back.
pub(crate) fn cg_windows() -> Vec<CgWin> {
    let Some(arr) = copy_window_info(kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID) else {
        return vec![];
    };
    let me = std::process::id() as i64;
    arr.get_all_values()
        .into_iter()
        .filter_map(|p| {
            // SAFETY: the array holds dictionaries and outlives this borrow.
            let d = unsafe { cf::dict_get_rule(p as _) };
            if cf::int(&d, "kCGWindowLayer")? != 0 {
                return None;
            }
            if cf::float(&d, "kCGWindowAlpha").unwrap_or(1.0) <= 0.0 {
                return None;
            }
            let b = cf::dict(&d, "kCGWindowBounds")?;
            let (w, h) = (cf::float(&b, "Width")?, cf::float(&b, "Height")?);
            if w < 60.0 || h < 40.0 {
                return None; // status items, tooltips, invisible helpers
            }
            let pid = cf::int(&d, "kCGWindowOwnerPID")?;
            if pid == me {
                return None;
            }
            Some(CgWin {
                number: cf::int(&d, "kCGWindowNumber")?,
                pid: pid as i32,
                owner: cf::string(&d, "kCGWindowOwnerName").unwrap_or_default(),
                title: cf::string(&d, "kCGWindowName").unwrap_or_default(),
                x: cf::float(&b, "X").unwrap_or(0.0),
                y: cf::float(&b, "Y").unwrap_or(0.0),
                w,
                h,
            })
        })
        .filter(|w| !matches!(w.owner.as_str(), "Window Server" | "Dock" | "Control Center" | "Notification Center"))
        .collect()
}

/// Display bounds in global points, in [`monitors`] order.
fn display_rects() -> Vec<(u32, f64, f64, f64, f64)> {
    CGDisplay::active_displays()
        .unwrap_or_default()
        .into_iter()
        .map(|id| {
            let b = CGDisplay::new(id).bounds();
            (id, b.origin.x, b.origin.y, b.size.width, b.size.height)
        })
        .collect()
}

fn monitor_of(rects: &[(u32, f64, f64, f64, f64)], x: f64, y: f64, w: f64, h: f64) -> i64 {
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    rects
        .iter()
        .position(|&(_, rx, ry, rw, rh)| cx >= rx && cx < rx + rw && cy >= ry && cy < ry + rh)
        .unwrap_or(0) as i64
}

pub fn windows() -> Vec<Win> {
    let rects = display_rects();
    cg_windows()
        .into_iter()
        .enumerate()
        .map(|(i, w)| Win {
            id: w.number.to_string(),
            app: w.owner.to_lowercase(),
            title: w.title.clone(),
            space: String::new(),
            space_id: 0,
            focused: i == 0,
            minimized: false,
            floating: true,
            pid: w.pid as u32,
            at: (w.x as i32, w.y as i32),
            size: (w.w as i32, w.h as i32),
            monitor: monitor_of(&rects, w.x, w.y, w.w, w.h),
        })
        .collect()
}

/// Bumped when the window list changes (polled once a second while the
/// receiver lives: one in-process CoreGraphics call).
pub fn changes() -> watch::Receiver<u64> {
    let (tx, rx) = watch::channel(0u64);
    tokio::spawn(async move {
        let mut last = Vec::new();
        while !tx.is_closed() {
            let now = tokio::task::spawn_blocking(|| {
                cg_windows().into_iter().map(|w| (w.number, w.title, w.x as i32, w.y as i32)).collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            if now != last {
                last = now;
                tx.send_modify(|n| *n += 1);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    rx
}

/// `NSScreen` usable areas by display id: (left, top, right, bottom) taken
/// by the menu bar and the Dock.
async fn reserved() -> Vec<(u32, [i32; 4])> {
    const SCRIPT: &str = r#"ObjC.import('AppKit');
var out = [];
var s = $.NSScreen.screens;
for (var i = 0; i < s.count; i++) {
  var x = s.objectAtIndex(i), f = x.frame, v = x.visibleFrame;
  var id = ObjC.unwrap(x.deviceDescription.objectForKey('NSScreenNumber'));
  out.push([id, v.origin.x - f.origin.x, (f.origin.y + f.size.height) - (v.origin.y + v.size.height),
            (f.origin.x + f.size.width) - (v.origin.x + v.size.width), v.origin.y - f.origin.y]);
}
JSON.stringify(out);"#;
    let Ok(out) = jxa(SCRIPT).await else { return vec![] };
    serde_json::from_str::<Vec<Vec<f64>>>(&out)
        .unwrap_or_default()
        .into_iter()
        .filter(|v| v.len() == 5)
        .map(|v| (v[0] as u32, [v[1] as i32, v[2] as i32, v[3] as i32, v[4] as i32]))
        .collect()
}

pub async fn monitors() -> Vec<Monitor> {
    let res = reserved().await;
    let front = tokio::task::spawn_blocking(|| cg_windows().into_iter().next()).await.ok().flatten();
    let rects = display_rects();
    let focused = front.map(|w| monitor_of(&rects, w.x, w.y, w.w, w.h));
    rects
        .iter()
        .enumerate()
        .map(|(i, &(id, x, y, w, h))| {
            let d = CGDisplay::new(id);
            let mode = d.display_mode();
            let (pw, ph) = mode.as_ref().map(|m| (m.pixel_width() as u32, m.pixel_height() as u32)).unwrap_or((w as u32, h as u32));
            let scale = if w > 0.0 { pw as f32 / w as f32 } else { 1.0 };
            Monitor {
                id: i as i64,
                name: format!("display-{id}"),
                description: if d.is_builtin() { "Built-in display".into() } else { format!("Display {}-{}", d.vendor_number(), d.model_number()) },
                width: pw,
                height: ph,
                refresh: mode.map(|m| m.refresh_rate() as f32).unwrap_or(60.0),
                x: x as i32,
                y: y as i32,
                scale,
                transform: 0,
                enabled: true,
                focused: focused == Some(i as i64) || (focused.is_none() && d.is_main()),
                reserved: res.iter().find(|(r, _)| *r == id).map(|(_, r)| *r).unwrap_or(if d.is_main() { [0, 25, 0, 0] } else { [0; 4] }),
            }
        })
        .collect()
}

/// The AppleScript that finds window `id` (a CoreGraphics window number) as
/// `w` in its process `p`: by title, else by position, else its first.
/// None: the frontmost app's focused window.
fn find_window(id: Option<&str>) -> Result<String> {
    let Some(id) = id else {
        return Ok("set p to first process whose frontmost is true\nset w to value of attribute \"AXFocusedWindow\" of p".into());
    };
    let n: i64 = id.parse().map_err(|_| PlatformError::Other(format!("bad window id `{id}`")))?;
    let w = cg_windows().into_iter().find(|w| w.number == n).ok_or_else(|| PlatformError::Other("that window is gone".into()))?;
    Ok(format!(
        r#"set p to first process whose unix id is {pid}
set w to missing value
repeat with x in windows of p
  try
    set {{px, py}} to position of x
    if ({t} is not "" and name of x is {t}) or (px = {x} and py = {y}) then
      set w to contents of x
      exit repeat
    end if
  end try
end repeat
if w is missing value then set w to window 1 of p"#,
        pid = w.pid,
        t = quote(&w.title),
        x = w.x as i64,
        y = w.y as i64,
    ))
}

/// The usable area (points) of the monitor a window is on.
async fn area_for(id: Option<&str>) -> Result<(i32, i32, i32, i32)> {
    let wins = tokio::task::spawn_blocking(cg_windows).await.unwrap_or_default();
    let w = match id.and_then(|i| i.parse::<i64>().ok()) {
        Some(n) => wins.into_iter().find(|w| w.number == n),
        None => wins.into_iter().next(),
    };
    let mons = monitors().await;
    let rects = display_rects();
    let i = w.map(|w| monitor_of(&rects, w.x, w.y, w.w, w.h)).unwrap_or(0) as usize;
    let m = mons.get(i).or(mons.first()).ok_or_else(|| PlatformError::Other("no displays".into()))?;
    Ok(m.usable())
}

pub async fn window_op(id: Option<&str>, op: WinOp) -> Result<()> {
    let owned = id.map(str::to_string);
    let find = tokio::task::spawn_blocking(move || find_window(owned.as_deref())).await.map_err(PlatformError::other)??;
    let place = |(ax, ay, aw, ah): (i32, i32, i32, i32), (fx, fy, fw, fh): (f32, f32, f32, f32)| {
        let (x, y) = (ax + (aw as f32 * fx).round() as i32, ay + (ah as f32 * fy).round() as i32);
        let (w, h) = ((aw as f32 * fw).round() as i32, (ah as f32 * fh).round() as i32);
        format!("set position of w to {{{x}, {y}}}\nset size of w to {{{w}, {h}}}")
    };
    let action = match op {
        WinOp::Focus => "set frontmost of p to true\nperform action \"AXRaise\" of w".to_string(),
        WinOp::Close => "click (first button of w whose subrole is \"AXCloseButton\")".into(),
        WinOp::Minimize => "set value of attribute \"AXMinimized\" of w to true".into(),
        WinOp::Snap(Snap::Fullscreen) => "set value of attribute \"AXFullScreen\" of w to not (value of attribute \"AXFullScreen\" of w)".into(),
        WinOp::Snap(Snap::Maximize) => place(area_for(id).await?, (0.0, 0.0, 1.0, 1.0)),
        WinOp::Snap(s) => match s.area() {
            Some(a) => place(area_for(id).await?, a),
            None => return Err(PlatformError::Unsupported("tiling on macOS")),
        },
        WinOp::Place { x, y, w, h } => place(area_for(id).await?, (x, y, w, h)),
        WinOp::ToSpace(_) => return Err(PlatformError::Unsupported("moving windows between Spaces (macOS has no API for it)")),
    };
    osascript(&format!("tell application \"System Events\"\n{find}\n{action}\nend tell")).await.map_err(|e| {
        PlatformError::Other(format!("window control needs Accessibility for mirad (System Settings → Privacy & Security): {e}"))
    })?;
    Ok(())
}

/// Brings window `id` to the front (blocking; for `focus::focus_window`).
pub fn focus_blocking(id: &str) -> bool {
    let Ok(find) = find_window(Some(id)) else { return false };
    std::process::Command::new("osascript")
        .args(["-e", &format!("tell application \"System Events\"\n{find}\nset frontmost of p to true\nperform action \"AXRaise\" of w\nend tell")])
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Brings the app running `pid` (or its parent app, for a CLI in a
/// terminal) to the front.
pub fn focus_pid(pid: u32) -> bool {
    let wins = cg_windows();
    let mut p = pid as i32;
    for _ in 0..8 {
        if let Some(w) = wins.iter().find(|w| w.pid == p) {
            return focus_blocking(&w.number.to_string());
        }
        match parent(p) {
            Some(pp) if pp > 1 => p = pp,
            _ => return false,
        }
    }
    false
}

fn parent(pid: i32) -> Option<i32> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: a correctly sized, zeroed struct.
    let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size) };
    (n == size).then_some(info.pbi_ppid as i32)
}

pub async fn screenshot(path: &std::path::Path, what: Shot) -> Result<()> {
    let mut cmd = tokio::process::Command::new("screencapture");
    cmd.arg("-x"); // no sound
    match what {
        Shot::Screen => {}
        Shot::Window => {
            let front = tokio::task::spawn_blocking(|| cg_windows().into_iter().next()).await.ok().flatten();
            let w = front.ok_or_else(|| PlatformError::Other("no window to capture".into()))?;
            cmd.args(["-o", "-l", &w.number.to_string()]);
        }
        Shot::Area => {
            cmd.arg("-i");
        }
    }
    let st = cmd.arg(path).status().await?;
    if !st.success() || !path.exists() {
        return Err(PlatformError::Other(
            "screencapture failed (cancelled, or mirad needs Screen Recording in System Settings → Privacy & Security)".into(),
        ));
    }
    Ok(())
}

/// Text copied on the Mac, as it happens.
pub fn clipboard_watch() -> Option<tokio::sync::mpsc::Receiver<String>> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    use objc2_foundation::NSString;
    let (tx, rx) = tokio::sync::mpsc::channel(16);
    std::thread::Builder::new()
        .name("mira-clipboard".into())
        .spawn(move || {
            let pb = NSPasteboard::generalPasteboard();
            let mut seen = pb.changeCount();
            let secret = [
                NSString::from_str("org.nspasteboard.ConcealedType"),
                NSString::from_str("org.nspasteboard.TransientType"),
                NSString::from_str("com.agilebits.onepassword"),
            ];
            while !tx.is_closed() {
                std::thread::sleep(Duration::from_millis(500));
                let n = pb.changeCount();
                if n == seen {
                    continue;
                }
                seen = n;
                let types = pb.types();
                let hidden = types.as_ref().is_some_and(|t| t.iter().any(|ty| secret.iter().any(|s| **s == *ty)));
                if hidden {
                    continue;
                }
                // SAFETY: a framework-provided constant.
                let text = pb.stringForType(unsafe { NSPasteboardTypeString }).map(|s| s.to_string());
                if let Some(t) = text.filter(|t| !t.trim().is_empty())
                    && tx.blocking_send(t).is_err()
                {
                    return;
                }
            }
        })
        .ok()?;
    Some(rx)
}

// ---- app icons and names -------------------------------------------------------

/// The `.app` bundle of a running app called `app` (its window-list owner
/// name, any case), from the process table.
fn bundle_of(app: &str) -> Option<std::path::PathBuf> {
    let want = app.to_lowercase();
    super::process_paths().into_iter().find_map(|(_, exe)| {
        let i = exe.find(".app/Contents/MacOS/")?;
        let bundle = &exe[..i + 4];
        let name = std::path::Path::new(bundle).file_stem()?.to_string_lossy().to_lowercase();
        let bin = std::path::Path::new(&exe).file_name()?.to_string_lossy().to_lowercase();
        (name == want || bin == want).then(|| std::path::PathBuf::from(bundle))
    })
}

fn bundle_info(bundle: &std::path::Path) -> Option<cf::Dict> {
    let url = core_foundation::url::CFURL::from_path(bundle, true)?;
    Some(core_foundation::bundle::CFBundle::new(url)?.info_dictionary())
}

/// The app's name as Finder shows it.
pub fn app_name(app: &str) -> Option<String> {
    let info = bundle_info(&bundle_of(app)?)?;
    cf::string(&info, "CFBundleDisplayName").or_else(|| cf::string(&info, "CFBundleName")).filter(|n| !n.trim().is_empty())
}

/// The app's icon as a 128 px PNG (its `.icns` converted by `sips`), cached.
pub fn app_icon(app: &str) -> Option<Vec<u8>> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Vec<u8>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = app.to_lowercase();
    if let Some(v) = cache.lock().unwrap().get(&key) {
        return v.clone();
    }
    let png = (|| {
        let bundle = bundle_of(app)?;
        let info = bundle_info(&bundle)?;
        let file = cf::string(&info, "CFBundleIconFile").unwrap_or_else(|| "AppIcon".into());
        let res = bundle.join("Contents/Resources");
        let icns = [res.join(&file), res.join(format!("{file}.icns"))].into_iter().find(|p| p.is_file())?;
        let out = std::env::temp_dir().join(format!("mira-icon-{}.png", std::process::id()));
        let ok = std::process::Command::new("sips")
            .args(["-Z", "128", "-s", "format", "png"])
            .arg(&icns)
            .arg("--out")
            .arg(&out)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let bytes = if ok { std::fs::read(&out).ok() } else { None };
        let _ = std::fs::remove_file(&out);
        bytes
    })();
    cache.lock().unwrap().insert(key, png.clone());
    png
}
