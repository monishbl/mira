//! Desktop control for the phone's desktop widgets: the window list (app
//! dock), workspaces, window placement, monitor setups, app icons, the
//! clipboard and screenshots.
//!
//! Linux, by compositor:
//! - **Hyprland** (first): everything, over its IPC sockets; events from
//!   the event socket (no polling). Hyprland 0.55+ Lua configs and the
//!   classic syntax are both spoken.
//! - **Sway / i3**: their IPC socket (tree, workspaces, outputs, commands,
//!   event subscription).
//! - **KDE Plasma**: a KWin script Mira loads reports the window list;
//!   virtual desktops over KWin's D-Bus API, `kscreen-doctor` for monitors.
//! - **GNOME**: Mutter's D-Bus API; windows and workspaces only with the
//!   optional Mira Shell extension.
//! - **X11** (XFCE, Cinnamon…): EWMH through wmctrl / xprop / xdotool /
//!   xrandr, each feature only where its tool is installed.
//! - **Other Wayland**: clipboard and screenshots only.
//!
//! macOS: the window list from CoreGraphics (polled once a second while a
//! dock tile is placed), focus / close / minimize / halves / placing through
//! System Events (Accessibility), monitors, `screencapture`, and a
//! pasteboard watch. No workspaces (no public Spaces API) and no display
//! setups.
//!
//! Windows: everything (see `windows/desktop.rs`): the alt-tab window list
//! with WinEvent hooks, placement on the monitor's work area, virtual
//! desktops (listed from Explorer's registry, switched with Ctrl+Win+arrows;
//! moving another app's window between desktops isn't allowed by Windows),
//! display setups (`ChangeDisplaySettingsEx`), GDI screenshots, exe icons and
//! the native clipboard.
//!
//! Other OSes: not supported yet (everything reports so).

use crate::{PlatformError, Result};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compositor {
    Hyprland,
    /// Sway: its i3-style IPC socket.
    Sway,
    /// i3 (X11): the same IPC as Sway (but no runtime binds).
    I3,
    Kde,
    Gnome,
    /// macOS (Quartz / Aqua).
    MacOs,
    /// Windows' own shell.
    Windows,
    /// Another Wayland compositor (river, labwc, niri, Wayfire, COSMIC…):
    /// only what works on every Wayland desktop.
    Wayland,
    /// An X11 desktop (XFCE, Cinnamon, MATE, LXQt, Openbox…): EWMH through
    /// `wmctrl` / `xprop` / `xdotool` where they're installed.
    X11,
    Other,
}

impl Compositor {
    pub fn name(self) -> &'static str {
        match self {
            Compositor::Hyprland => "Hyprland",
            Compositor::Sway => "Sway",
            Compositor::I3 => "i3",
            Compositor::Kde => "KDE Plasma",
            Compositor::Gnome => "GNOME",
            Compositor::MacOs => "macOS",
            Compositor::Windows => "Windows",
            Compositor::Wayland => "Wayland (other)",
            Compositor::X11 => "X11",
            Compositor::Other => "other",
        }
    }

    /// Short id for the admin panel ("hyprland", "sway", "x11"…).
    pub fn id(self) -> &'static str {
        match self {
            Compositor::Hyprland => "hyprland",
            Compositor::Sway => "sway",
            Compositor::I3 => "i3",
            Compositor::Kde => "kde",
            Compositor::Gnome => "gnome",
            Compositor::Wayland => "wayland",
            Compositor::X11 => "x11",
            Compositor::MacOs => "macos",
            Compositor::Windows => "windows",
            Compositor::Other => "other",
        }
    }

    /// Speaks the i3 / Sway IPC.
    pub fn is_sway_ipc(self) -> bool {
        matches!(self, Compositor::Sway | Compositor::I3)
    }
}

/// What the session's environment says, for [detect].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionEnv {
    /// `HYPRLAND_INSTANCE_SIGNATURE` is set.
    pub hyprland: bool,
    /// A live Sway IPC socket (`$SWAYSOCK`, or found in the runtime dir).
    pub sway_socket: bool,
    /// A live i3 IPC socket (`$I3SOCK`, or found in the runtime dir).
    pub i3_socket: bool,
    /// `XDG_CURRENT_DESKTOP` (else `XDG_SESSION_DESKTOP`).
    pub desktop: String,
    /// `KDE_FULL_SESSION` or `KDE_SESSION_VERSION` is set.
    pub kde: bool,
    /// `WAYLAND_DISPLAY` is set (or a Wayland socket was found).
    pub wayland: bool,
    /// `DISPLAY` is set.
    pub x11: bool,
}

/// Which backend runs this session. The order matters: Hyprland and Sway
/// set `DISPLAY` too (XWayland), and Plasma / GNOME have their own D-Bus
/// APIs on Wayland and X11 alike.
pub fn detect(env: &SessionEnv) -> Compositor {
    let de = env.desktop.to_uppercase();
    let has = |name: &str| de.split([':', ';']).any(|d| d.trim() == name);
    if env.hyprland {
        Compositor::Hyprland
    } else if env.sway_socket && env.wayland {
        Compositor::Sway
    } else if has("KDE") || env.kde {
        Compositor::Kde
    } else if (has("GNOME") || has("GNOME-CLASSIC")) && !has("BUDGIE") {
        // Ubuntu ("ubuntu:GNOME"), Pop ("pop:GNOME"), Flashback ("GNOME-Flashback:GNOME").
        Compositor::Gnome
    } else if has("SWAY") && env.wayland {
        Compositor::Sway
    } else if env.i3_socket || (has("I3") && !env.wayland) {
        Compositor::I3
    } else if env.wayland {
        Compositor::Wayland
    } else if env.x11 {
        Compositor::X11
    } else {
        Compositor::Other
    }
}

/// The desktop this session runs (from the environment; looked up once).
pub fn compositor() -> Compositor {
    #[cfg(target_os = "linux")]
    return crate::linux::session::compositor();
    #[cfg(target_os = "macos")]
    return Compositor::MacOs;
    #[cfg(windows)]
    return Compositor::Windows;
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    Compositor::Other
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
    #[cfg(target_os = "macos")]
    return crate::mac::desktop::windows();
    #[cfg(windows)]
    return crate::windows::desktop::windows();
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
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
    #[cfg(target_os = "macos")]
    return crate::mac::desktop::monitors().await;
    #[cfg(windows)]
    return crate::windows::desktop::monitors().await;
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    Vec::new()
}

/// Bumped when windows, focus or workspaces may have changed. None where
/// there are no such events.
pub async fn changes() -> Option<watch::Receiver<u64>> {
    #[cfg(target_os = "linux")]
    return crate::linux::desktop::changes().await;
    #[cfg(target_os = "macos")]
    return Some(crate::mac::desktop::changes());
    #[cfg(windows)]
    return crate::windows::desktop::changes().await;
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    None
}

/// Does `op` to window `id` (None: the focused one).
pub async fn window_op(id: Option<&str>, op: WinOp) -> Result<()> {
    #[cfg(target_os = "linux")]
    return crate::linux::desktop::window_op(id, op).await;
    #[cfg(target_os = "macos")]
    return crate::mac::desktop::window_op(id, op).await;
    #[cfg(windows)]
    return crate::windows::desktop::window_op(id, op).await;
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Abilities {
    pub window_list: bool,
    pub spaces: bool,
    /// Halves, maximize… of the focused window.
    pub snap: bool,
    /// Saved multi-window layouts.
    pub layouts: bool,
    pub display_setups: bool,
    /// "Back into the tiling layout" / float toggles (tiling desktops).
    pub tiling: bool,
    /// The focused app is followed (screens that follow the app, rules).
    pub focus_tracking: bool,
    pub screenshot: bool,
    pub screenshot_window: bool,
    /// Clipboard history (text copied on the PC, as it happens).
    pub clipboard_watch: bool,
    /// Soundboard hotkeys can be bound here (GNOME: when allowed).
    pub hotkeys: bool,
}

/// What the desktop can do right now. KDE's and GNOME's window features
/// turn on once the KWin script / the GNOME extension answer.
pub fn abilities() -> Abilities {
    #[cfg(target_os = "linux")]
    return linux_abilities(compositor(), &which);
    #[cfg(target_os = "macos")]
    return Abilities {
        window_list: true,
        snap: true,
        layouts: true,
        focus_tracking: true,
        screenshot: true,
        screenshot_window: true,
        clipboard_watch: true,
        ..Default::default()
    };
    #[cfg(windows)]
    return Abilities {
        window_list: true,
        spaces: true,
        snap: true,
        layouts: true,
        display_setups: true,
        tiling: false,
        focus_tracking: true,
        screenshot: true,
        screenshot_window: true,
        clipboard_watch: true,
        hotkeys: true,
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    Abilities::default()
}

#[cfg(target_os = "linux")]
fn linux_abilities(c: Compositor, has: &dyn Fn(&str) -> bool) -> Abilities {
    use crate::linux::{gnome, kwin, session};
    let shot = |w: Shot| crate::linux::desktop::shot_tool(c, w, has).is_some();
    let base = Abilities {
        screenshot: shot(Shot::Screen),
        screenshot_window: shot(Shot::Window),
        clipboard_watch: crate::linux::clip::can_watch(c, has),
        hotkeys: crate::hotkeys::host() != crate::hotkeys::Host::None,
        ..Default::default()
    };
    match c {
        Compositor::Hyprland => Abilities { window_list: true, spaces: true, snap: true, layouts: true, display_setups: true, tiling: true, focus_tracking: true, ..base },
        Compositor::Sway | Compositor::I3 => {
            let ipc = session::ipc_socket().is_some();
            Abilities {
                window_list: ipc,
                spaces: ipc,
                snap: ipc,
                layouts: ipc,
                display_setups: if c == Compositor::Sway { ipc } else { has("xrandr") },
                tiling: ipc,
                focus_tracking: ipc,
                ..base
            }
        }
        Compositor::Kde => {
            let script = kwin::live();
            Abilities { window_list: script, spaces: true, snap: true, layouts: script, display_setups: has("kscreen-doctor"), focus_tracking: script, ..base }
        }
        Compositor::Gnome => {
            let ext = gnome::extension_live();
            Abilities { window_list: ext, spaces: ext, snap: ext, layouts: ext, focus_tracking: ext, ..base }
        }
        Compositor::X11 => {
            let wm = has("wmctrl");
            Abilities { window_list: wm, spaces: wm, snap: wm, layouts: wm, display_setups: has("xrandr"), focus_tracking: wm && has("xprop"), ..base }
        }
        Compositor::Wayland | Compositor::MacOs | Compositor::Windows | Compositor::Other => base,
    }
}

/// The optional GNOME Shell extension that shares windows and workspaces.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GnomeExtension {
    pub uuid: &'static str,
    /// In the user's extensions folder.
    pub installed: bool,
    /// Loaded and answering.
    pub live: bool,
    /// Older than the one this Mira brings.
    pub outdated: bool,
}

/// Its state on GNOME; None elsewhere.
pub fn gnome_extension() -> Option<GnomeExtension> {
    #[cfg(target_os = "linux")]
    if compositor() == Compositor::Gnome {
        use crate::linux::gnome;
        return Some(GnomeExtension { uuid: gnome::EXT_UUID, installed: gnome::extension_installed(), live: gnome::extension_live(), outdated: gnome::extension_outdated() });
    }
    None
}

/// Installs and switches on the extension (only on the user's request,
/// from the admin panel). Returns what happens next, for the user.
pub async fn install_gnome_extension() -> Result<String> {
    #[cfg(target_os = "linux")]
    if compositor() == Compositor::Gnome {
        return crate::linux::gnome::install_extension().await;
    }
    Err(PlatformError::Unsupported("the GNOME extension outside GNOME"))
}

/// Switches the extension off and removes it.
pub async fn remove_gnome_extension() -> Result<()> {
    #[cfg(target_os = "linux")]
    if compositor() == Compositor::Gnome {
        return crate::linux::gnome::remove_extension().await;
    }
    Err(PlatformError::Unsupported("the GNOME extension outside GNOME"))
}

/// One line of the admin panel's "what works here" list.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Support {
    pub feature: &'static str,
    pub ok: bool,
    /// How it's done, or what's missing.
    pub note: String,
}

/// What works on this desktop and how, or what it would need.
pub fn support() -> Vec<Support> {
    #[cfg(target_os = "linux")]
    return linux_support();
    #[cfg(not(target_os = "linux"))]
    Vec::new()
}

#[cfg(target_os = "linux")]
fn linux_support() -> Vec<Support> {
    let notes = linux_notes(compositor());
    let ab = abilities();
    let row = |feature, ok: bool, yes: &str, no: &str| Support { feature, ok, note: if ok { yes.to_string() } else { no.to_string() } };
    vec![
        row("Window list & app dock", ab.window_list, &notes.windows, &notes.windows_missing),
        row("Focused app (screens follow it, rules)", ab.focus_tracking, &notes.windows, &notes.windows_missing),
        row("Workspaces", ab.spaces, &notes.spaces, &notes.windows_missing),
        row("Window snapping", ab.snap, &notes.snap, &notes.windows_missing),
        row("Saved window layouts", ab.layouts, &notes.windows, &notes.windows_missing),
        row("Display setups", ab.display_setups, &notes.displays, "Not on this desktop"),
        row("Screenshots", ab.screenshot, &notes.screenshot, "Install grim (Wayland), spectacle, maim or scrot"),
        row("Clipboard history", ab.clipboard_watch, &notes.clipboard, &notes.clipboard_missing),
        row("Soundboard hotkeys", ab.hotkeys, &notes.hotkeys, "Bind `mirad sound <clip>` in your desktop's shortcut settings"),
        row("Sleep with the PC (lock, idle, displays)", true, &notes.presence, ""),
    ]
}

#[cfg(target_os = "linux")]
#[derive(Default)]
struct Notes {
    windows: String,
    windows_missing: String,
    spaces: String,
    snap: String,
    displays: String,
    screenshot: String,
    clipboard: String,
    clipboard_missing: String,
    hotkeys: String,
    presence: String,
}

#[cfg(target_os = "linux")]
fn linux_notes(c: Compositor) -> Notes {
    let s = |x: &str| x.to_string();
    let shot = crate::linux::desktop::shot_tool(c, Shot::Screen, which).map(|t| format!("{t:?}").to_lowercase()).unwrap_or_default();
    let shot = if shot == "portal" { s("the desktop's screenshot portal") } else { shot };
    let mut n = Notes {
        screenshot: shot,
        clipboard: if which("wl-paste") && c != Compositor::Gnome { s("wl-clipboard") } else { s("clipnotify + xclip") },
        clipboard_missing: match c {
            Compositor::Gnome => s("GNOME has no clipboard watch for other apps: install clipnotify and xclip (works through XWayland)"),
            Compositor::X11 | Compositor::I3 => s("Install clipnotify and xclip"),
            _ => s("Install wl-clipboard"),
        },
        presence: s("logind and the session's screensaver"),
        ..Default::default()
    };
    match c {
        Compositor::Hyprland => {
            n.windows = s("Hyprland IPC");
            n.spaces = n.windows.clone();
            n.snap = n.windows.clone();
            n.displays = s("Hyprland monitor rules (until a config reload)");
            n.hotkeys = s("runtime Hyprland binds");
            n.presence = s("logind, hypridle / hyprlock, Hyprland DPMS, ext-idle-notify");
        }
        Compositor::Sway | Compositor::I3 => {
            n.windows = s("Sway / i3 IPC");
            n.windows_missing = s("The IPC socket wasn't found ($SWAYSOCK / $I3SOCK)");
            n.spaces = n.windows.clone();
            n.snap = s("floating and resizing over IPC (Maximize is fullscreen)");
            n.displays = if c == Compositor::Sway { s("`output` commands (until a config reload)") } else { s("xrandr") };
            n.hotkeys = s("runtime bindsym (until a config reload; your config file isn't touched)");
            n.presence = s("logind, swaylock / i3lock, output power, ext-idle-notify");
        }
        Compositor::Kde => {
            n.windows = s("a KWin script Mira loads at start (nothing saved)");
            n.windows_missing = s("KWin scripting didn't answer; snapping still works on the focused window");
            n.spaces = s("KWin virtual desktops (D-Bus)");
            n.snap = s("KWin script, or KWin's own shortcuts");
            n.displays = s("kscreen-doctor");
            n.hotkeys = s("KDE global shortcuts (kglobalaccel, shown under \"Mira\")");
            n.presence = s("logind, org.freedesktop.ScreenSaver, ext-idle-notify");
        }
        Compositor::Gnome => {
            n.windows = s("the Mira window bridge GNOME extension");
            n.windows_missing = s("Needs the Mira window bridge extension (install it below)");
            n.spaces = n.windows.clone();
            n.snap = n.windows.clone();
            n.hotkeys = s("GNOME custom shortcuts, once switched on in Audio (they stay in GNOME Settings)");
            n.presence = s("logind, org.gnome.ScreenSaver, Mutter idle monitor and display power");
        }
        Compositor::X11 => {
            n.windows = s("EWMH (wmctrl, xprop)");
            n.windows_missing = s("Install wmctrl (and xprop, xdotool)");
            n.spaces = s("wmctrl");
            n.snap = s("wmctrl");
            n.displays = s("xrandr");
            n.presence = s("logind, the screensaver's D-Bus API, xprintidle, xset (DPMS)");
        }
        Compositor::MacOs => {
            n.windows = s("CoreGraphics window list + System Events");
            n.snap = n.windows.clone();
            n.presence = s("HID idle, session lock flag, display sleep, IOKit sleep notifications");
        }
        Compositor::Wayland | Compositor::Windows | Compositor::Other => {
            n.windows_missing = s("This compositor shares no window list with other apps");
            n.presence = s("logind, the session's screensaver, ext-idle-notify");
        }
    }
    n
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
    #[cfg(target_os = "macos")]
    return crate::mac::desktop::app_icon(app);
    #[cfg(windows)]
    return crate::windows::icons::png(app);
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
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
    #[cfg(target_os = "macos")]
    return crate::mac::desktop::app_name(app);
    #[cfg(windows)]
    return crate::windows::icons::name(app);
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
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
    #[cfg(target_os = "macos")]
    return crate::mac::desktop::clipboard_watch();
    #[cfg(windows)]
    return crate::windows::clip::watch();
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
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
    #[cfg(target_os = "macos")]
    return crate::mac::desktop::screenshot(path, what).await;
    #[cfg(windows)]
    return crate::windows::desktop::screenshot(path, what).await;
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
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
