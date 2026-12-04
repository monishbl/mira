//! Desktop control for the phone's desktop widgets: the window list (app
//! dock), workspaces, window placement, monitor setups, app icons, the
//! clipboard and screenshots.
//!
//! Linux, by compositor:
//! - **Hyprland** (first): everything, over its IPC sockets; events from
//!   the event socket (no polling). Hyprland 0.55+ Lua configs and the
//!   classic syntax are both spoken.
//! - **KDE Plasma**: virtual desktops over KWin's D-Bus API (with change
//!   signals), quick tiling / maximize / close of the *focused* window via
//!   KWin's global shortcuts, monitor setups with `kscreen-doctor`. No
//!   window list (KWin only exposes one to scripts).
//! - **Others** (GNOME…): clipboard and screenshots only.
//!
//! Windows: everything (see `windows/desktop.rs`): the alt-tab window list
//! with WinEvent hooks, placement on the monitor's work area, virtual
//! desktops (listed from Explorer's registry, switched with Ctrl+Win+arrows;
//! moving another app's window between desktops isn't allowed by Windows),
//! display setups (`ChangeDisplaySettingsEx`), GDI screenshots, exe icons and
//! the native clipboard.
//!
//! Other OSes: not supported yet (everything reports so).

#[cfg(not(windows))]
use crate::PlatformError;
use crate::Result;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compositor {
    Hyprland,
    Kde,
    Gnome,
    /// Windows' own shell.
    Windows,
    Other,
}

impl Compositor {
    pub fn name(self) -> &'static str {
        match self {
            Compositor::Hyprland => "Hyprland",
            Compositor::Kde => "KDE Plasma",
            Compositor::Gnome => "GNOME",
            Compositor::Windows => "Windows",
            Compositor::Other => "other",
        }
    }
}

/// The desktop this session runs (from the environment).
pub fn compositor() -> Compositor {
    if cfg!(windows) {
        return Compositor::Windows;
    }
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        return Compositor::Hyprland;
    }
    let de = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_uppercase();
    if de.split(':').any(|d| d == "KDE") || std::env::var_os("KDE_FULL_SESSION").is_some() {
        Compositor::Kde
    } else if de.split(':').any(|d| d == "GNOME") {
        Compositor::Gnome
    } else {
        Compositor::Other
    }
}

/// A top-level window, with what the dock shows.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Win {
    /// Opaque handle (Hyprland address).
    pub id: String,
    /// Window class / app id, lowercase.
    pub app: String,
    pub title: String,
    /// The workspace's name ("3", "special:minimized"…) and id.
    pub space: String,
    pub space_id: i64,
    pub focused: bool,
    /// Parked on the minimized workspace.
    pub minimized: bool,
    pub floating: bool,
    pub pid: u32,
    /// Position and size in layout pixels.
    pub at: (i32, i32),
    pub size: (i32, i32),
    /// Index of its monitor in [`monitors`].
    pub monitor: i64,
}

/// A workspace / virtual desktop.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Space {
    /// What [`switch_space`] takes.
    pub id: String,
    pub name: String,
    /// Shown on the focused monitor.
    pub active: bool,
    pub windows: u32,
}

/// A display as the compositor has it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Monitor {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub width: u32,
    pub height: u32,
    pub refresh: f32,
    pub x: i32,
    pub y: i32,
    pub scale: f32,
    pub transform: u8,
    pub enabled: bool,
    pub focused: bool,
    /// Space taken by bars: left, top, right, bottom (layout pixels).
    pub reserved: [i32; 4],
}

impl Monitor {
    /// The usable area in layout pixels: (x, y, w, h).
    pub fn usable(&self) -> (i32, i32, i32, i32) {
        let s = if self.scale > 0.0 { self.scale } else { 1.0 };
        let (mut w, mut h) = ((self.width as f32 / s).round() as i32, (self.height as f32 / s).round() as i32);
        if self.transform % 2 == 1 {
            std::mem::swap(&mut w, &mut h);
        }
        let [l, t, r, b] = self.reserved;
        (self.x + l, self.y + t, (w - l - r).max(1), (h - t - b).max(1))
    }
}

/// One output of a saved display setup.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct MonitorSetup {
    pub output: String,
    /// "2560x1440@144" or "preferred".
    #[serde(default = "preferred")]
    pub mode: String,
    /// "0x0" or "auto".
    #[serde(default = "auto")]
    pub position: String,
    #[serde(default = "one")]
    pub scale: f32,
    #[serde(default)]
    pub transform: u8,
    #[serde(default)]
    pub disabled: bool,
}

fn preferred() -> String {
    "preferred".into()
}
fn auto() -> String {
    "auto".into()
}
fn one() -> f32 {
    1.0
}

/// Where a window goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Snap {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    /// Toggle maximized.
    Maximize,
    /// Toggle fullscreen.
    Fullscreen,
    /// Float it in the middle.
    Center,
    /// Toggle floating.
    Float,
    /// Back into the tiling layout.
    Tile,
}

impl Snap {
    /// The fraction of the usable area (x, y, w, h) a half/quarter takes.
    pub fn area(self) -> Option<(f32, f32, f32, f32)> {
        Some(match self {
            Snap::Left => (0.0, 0.0, 0.5, 1.0),
            Snap::Right => (0.5, 0.0, 0.5, 1.0),
            Snap::Top => (0.0, 0.0, 1.0, 0.5),
            Snap::Bottom => (0.0, 0.5, 1.0, 0.5),
            Snap::TopLeft => (0.0, 0.0, 0.5, 0.5),
            Snap::TopRight => (0.5, 0.0, 0.5, 0.5),
            Snap::BottomLeft => (0.0, 0.5, 0.5, 0.5),
            Snap::BottomRight => (0.5, 0.5, 0.5, 0.5),
            Snap::Center => (0.15, 0.1, 0.7, 0.8),
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum WinOp {
    Focus,
    Close,
    Minimize,
    Snap(Snap),
    /// Float it over this fraction of its monitor's usable area.
    Place { x: f32, y: f32, w: f32, h: f32 },
    /// Move it to a workspace (stays where you are).
    ToSpace(String),
}

/// Every window (empty where the desktop has no window list).
pub fn windows() -> Vec<Win> {
    #[cfg(target_os = "linux")]
    return crate::linux::desktop::windows();
    #[cfg(windows)]
    return crate::windows::desktop::windows();
    #[cfg(not(any(target_os = "linux", windows)))]
    Vec::new()
}

/// Workspaces, in order.
pub async fn spaces() -> Vec<Space> {
    #[cfg(target_os = "linux")]
    return crate::linux::desktop::spaces().await;
    #[cfg(windows)]
    return crate::windows::desktop::spaces().await;
    #[cfg(not(any(target_os = "linux", windows)))]
    Vec::new()
}

pub async fn monitors() -> Vec<Monitor> {
    #[cfg(target_os = "linux")]
    return crate::linux::desktop::monitors().await;
    #[cfg(windows)]
    return crate::windows::desktop::monitors().await;
    #[cfg(not(any(target_os = "linux", windows)))]
    Vec::new()
}

/// Bumped when windows, focus or workspaces may have changed. None where
/// there are no such events.
pub async fn changes() -> Option<watch::Receiver<u64>> {
    #[cfg(target_os = "linux")]
    return crate::linux::desktop::changes().await;
    #[cfg(windows)]
    return crate::windows::desktop::changes().await;
    #[cfg(not(any(target_os = "linux", windows)))]
    None
}

/// Does `op` to window `id` (None: the focused one).
pub async fn window_op(id: Option<&str>, op: WinOp) -> Result<()> {
    #[cfg(target_os = "linux")]
    return crate::linux::desktop::window_op(id, op).await;
    #[cfg(windows)]
    return crate::windows::desktop::window_op(id, op).await;
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (id, op);
        Err(PlatformError::Unsupported("window control"))
    }
}

/// Shows a workspace: an id from [`spaces`], "+1" or "-1" (next / previous).
pub async fn switch_space(target: &str) -> Result<()> {
    #[cfg(target_os = "linux")]
    return crate::linux::desktop::switch_space(target).await;
    #[cfg(windows)]
    return crate::windows::desktop::switch_space(target).await;
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = target;
        Err(PlatformError::Unsupported("workspaces"))
    }
}

/// Applies a saved display setup (until the compositor's config reloads).
pub async fn apply_monitors(setup: &[MonitorSetup]) -> Result<()> {
    #[cfg(target_os = "linux")]
    return crate::linux::desktop::apply_monitors(setup).await;
    #[cfg(windows)]
    return crate::windows::desktop::apply_monitors(setup).await;
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = setup;
        Err(PlatformError::Unsupported("display setups"))
    }
}

/// The current displays as a setup to save.
pub async fn current_setup() -> Vec<MonitorSetup> {
    monitors()
        .await
        .into_iter()
        .map(|m| MonitorSetup {
            output: m.name.clone(),
            mode: format!("{}x{}@{}", m.width, m.height, trim_float(m.refresh)),
            position: format!("{}x{}", m.x, m.y),
            scale: m.scale,
            transform: m.transform,
            disabled: !m.enabled,
        })
        .collect()
}

fn trim_float(v: f32) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// What can be done here, for the admin panel and the gallery.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Abilities {
    pub window_list: bool,
    pub spaces: bool,
    /// Halves, maximize… of the focused window.
    pub snap: bool,
    /// Saved multi-window layouts.
    pub layouts: bool,
    pub display_setups: bool,
}

pub fn abilities() -> Abilities {
    let tool = |t: &str| crate::desktop::which(t);
    match compositor() {
        Compositor::Hyprland => Abilities { window_list: true, spaces: true, snap: true, layouts: true, display_setups: true },
        Compositor::Kde => Abilities {
            window_list: false,
            spaces: true,
            snap: true,
            layouts: false,
            display_setups: tool("kscreen-doctor"),
        },
        Compositor::Windows => Abilities { window_list: true, spaces: true, snap: true, layouts: true, display_setups: true },
        _ => Abilities::default(),
    }
}

/// Is `tool` on the PATH?
pub fn which(tool: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(tool).is_file()))
}

// ---- icons -------------------------------------------------------------------

/// The app's icon as PNG bytes (rendered from SVG if needed), from its
/// `.desktop` entry and the icon theme. Cached.
pub fn app_icon(app: &str) -> Option<Vec<u8>> {
    #[cfg(target_os = "linux")]
    return crate::linux::icons::png(app);
    #[cfg(windows)]
    return crate::windows::icons::png(app);
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = app;
        None
    }
}

/// The app's display name ("Firefox" for "firefox"), if its `.desktop`
/// entry is found.
pub fn app_name(app: &str) -> Option<String> {
    #[cfg(target_os = "linux")]
    return crate::linux::icons::name(app);
    #[cfg(windows)]
    return crate::windows::icons::name(app);
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = app;
        None
    }
}

// ---- clipboard ---------------------------------------------------------------

/// Puts text on the PC's clipboard.
pub async fn copy_text(text: &str) -> Result<()> {
    #[cfg(windows)]
    return crate::windows::clip::copy_text(text).await;
    #[cfg(not(windows))]
    copy_text_tool(text).await
}

#[cfg(not(windows))]
async fn copy_text_tool(text: &str) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let tries: &[&[&str]] = if cfg!(target_os = "linux") {
        &[&["wl-copy"], &["xclip", "-selection", "clipboard"], &["xsel", "--clipboard", "--input"]]
    } else if cfg!(target_os = "macos") {
        &[&["pbcopy"]]
    } else {
        &[&["clip"]]
    };
    for argv in tries {
        let wayland = argv[0] == "wl-copy";
        if wayland && std::env::var_os("WAYLAND_DISPLAY").is_none() {
            continue;
        }
        let Ok(mut child) = tokio::process::Command::new(argv[0])
            .args(&argv[1..])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            continue;
        };
        if let Some(mut i) = child.stdin.take() {
            i.write_all(text.as_bytes()).await?;
        }
        // wl-copy forks a server and returns; xclip too.
        let st = child.wait().await?;
        return if st.success() { Ok(()) } else { Err(PlatformError::Other(format!("{} failed", argv[0]))) };
    }
    Err(PlatformError::Other("no clipboard tool (install wl-clipboard)".into()))
}

/// Text copied on the PC, as it happens (Wayland with wl-clipboard: `wl-paste
/// --watch`, so nothing runs between copies). Password managers' copies
/// (marked `x-kde-passwordManagerHint`) are skipped. Dropping the receiver
/// stops it. None where it can't watch.
pub fn clipboard_watch() -> Option<tokio::sync::mpsc::Receiver<String>> {
    #[cfg(target_os = "linux")]
    return crate::linux::clip::watch();
    #[cfg(windows)]
    return crate::windows::clip::watch();
    #[cfg(not(any(target_os = "linux", windows)))]
    None
}

// ---- screenshots -------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Shot {
    #[default]
    Screen,
    /// The focused window.
    Window,
    /// Pick an area on the PC (slurp / the tool's own picker).
    Area,
}

/// Saves a screenshot to `path` (PNG) with the desktop's own tool.
pub async fn screenshot(path: &std::path::Path, what: Shot) -> Result<()> {
    #[cfg(target_os = "linux")]
    return crate::linux::desktop::screenshot(path, what).await;
    #[cfg(windows)]
    return crate::windows::desktop::screenshot(path, what).await;
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (path, what);
        Err(PlatformError::Unsupported("screenshots"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usable_area_skips_bars_and_scales() {
        let m = Monitor { width: 2880, height: 1800, scale: 2.0, reserved: [0, 30, 0, 0], x: 100, ..Default::default() };
        assert_eq!(m.usable(), (100, 30, 1440, 870));
        let r = Monitor { width: 1920, height: 1080, scale: 1.0, transform: 1, ..Default::default() };
        assert_eq!(r.usable(), (0, 0, 1080, 1920));
    }

    #[test]
    fn halves() {
        assert_eq!(Snap::Right.area(), Some((0.5, 0.0, 0.5, 1.0)));
        assert_eq!(Snap::Maximize.area(), None);
        assert_eq!(trim_float(60.049), "60.049");
        assert_eq!(trim_float(144.0), "144");
    }
}
