//! Desktop widgets: the app dock (live window list), workspaces, window
//! layouts and display setups, brightness, power and focus profiles,
//! snippets, clipboard history, the presentation remote, screenshots and
//! keep-awake.
//!
//! Everything here is lazy: a source (window events, the clipboard watch,
//! power-profile signals, the backlight file) only runs while a tile that
//! shows it is placed on some screen, so an idle daemon does nothing for it.
//! Lists go to phones as feeds (`desktop:windows`, `desktop:spaces`,
//! `desktop:clipboard`, `desktop:snippets`, `desktop:presenter`,
//! `desktop:brightness`) and taps
//! come back as feed taps; on/off and slider values are bound tiles
//! (`power:…`, `focus:…`, `keepawake`, `brightness:…`). No new wire
//! messages.

use crate::catalog::Item;
use crate::config::{Action, TileCfg};
use crate::hub::Hub;
use anyhow::{Context, anyhow, bail};
use mira_platform::desktop::{self as pd, MonitorSetup, Shot, Snap, WinOp};
use mira_platform::power;
use mira_proto::{Feed, FeedItem, TileKind, TileState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tracing::{debug, info, warn};

// ---- config ------------------------------------------------------------------

/// `integrations.desktop` in config.json.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct DesktopCfg {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub snippets: Vec<Snippet>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub focus_profiles: Vec<FocusProfile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layouts: Vec<WindowLayout>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub displays: Vec<DisplayProfile>,
    #[serde(default, skip_serializing_if = "PresenterKeys::is_default")]
    pub presenter: PresenterKeys,
    /// Keep the last 20 copied texts for the phone (on unless false; only
    /// runs while a clipboard tile is placed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clipboard_history: Option<bool>,
    /// Where screenshots go ("" = ~/Pictures/Screenshots).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub screenshot_dir: String,
}

impl DesktopCfg {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Snippet {
    pub id: String,
    pub name: String,
    pub text: String,
    /// Keys that paste where it's used ("" = ctrl+v; terminals want ctrl+shift+v).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub paste_keys: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct FocusProfile {
    pub id: String,
    pub name: String,
    /// Do not disturb while on.
    #[serde(default = "yes")]
    pub dnd: bool,
    /// Windows of these apps are closed when it starts (substring of the
    /// window class, e.g. "discord").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub close_apps: Vec<String>,
    /// "performance" / "power-saver" held while on ("" = leave it).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub power: String,
    #[serde(default)]
    pub keep_awake: bool,
}

fn yes() -> bool {
    true
}

/// Windows put where they belong: each slot takes the first window of its
/// app and floats it over that part of the screen.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct WindowLayout {
    pub id: String,
    pub name: String,
    pub slots: Vec<Slot>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Slot {
    /// Window class (case-insensitive substring), e.g. "firefox".
    pub app: String,
    /// Fractions of the monitor's usable area, 0..1.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Move it to this workspace first ("" = leave it).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub space: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct DisplayProfile {
    pub id: String,
    pub name: String,
    pub outputs: Vec<MonitorSetup>,
}

/// Keys the presentation remote sends (to the focused app).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PresenterKeys {
    #[serde(default = "k_next")]
    pub next: String,
    #[serde(default = "k_prev")]
    pub prev: String,
    /// Black screen (LibreOffice, PowerPoint, most PDF presenters).
    #[serde(default = "k_black")]
    pub black: String,
    #[serde(default = "k_start")]
    pub start: String,
    #[serde(default = "k_end")]
    pub end: String,
}

fn k_next() -> String {
    "right".into()
}
fn k_prev() -> String {
    "left".into()
}
fn k_black() -> String {
    "b".into()
}
fn k_start() -> String {
    "f5".into()
}
fn k_end() -> String {
    "escape".into()
}

impl Default for PresenterKeys {
    fn default() -> Self {
        Self { next: k_next(), prev: k_prev(), black: k_black(), start: k_start(), end: k_end() }
    }
}

impl PresenterKeys {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
    fn key(&self, which: &str) -> Option<&str> {
        Some(match which {
            "next" => &self.next,
            "prev" => &self.prev,
            "black" => &self.black,
            "start" => &self.start,
            "end" => &self.end,
            _ => return None,
        })
    }
}

/// What a desktop tile does. JSON: `{"type":"desktop","cmd":{"op":"snap","to":"left"}}`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DesktopCmd {
    /// Place / maximize / float… the focused window.
    Snap { to: Snap },
    /// Show a workspace: its id, "+1" or "-1".
    Space { to: String },
    /// Apply a saved window layout.
    Layout { id: String },
    /// Apply a saved display setup.
    Display { id: String },
    /// Switch power-profiles-daemon's profile.
    Power { profile: String },
    /// Turn a focus profile on / off (`on` omitted: toggle).
    Focus {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<bool>,
    },
    /// Copy a snippet to the PC's clipboard (and paste it).
    Snippet {
        id: String,
        #[serde(default)]
        paste: bool,
    },
    Screenshot {
        #[serde(default)]
        what: Shot,
    },
    KeepAwake {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<bool>,
    },
    /// Set (0..1) or nudge a display's brightness (`backlight:<name>`,
    /// `ddc:<n>`, or `all`).
    Brightness {
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        set: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<f32>,
    },
    /// next / prev / black / start / end.
    Presenter { key: String },
}

// ---- state -------------------------------------------------------------------

/// What bound tiles show.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct State {
    pub power: Option<power::Profiles>,
    /// The focus profile that's on.
    pub focus: Option<String>,
    pub keep_awake: bool,
    /// Brightness 0..1 by target ("backlight:intel_backlight", "ddc:1").
    pub brightness: BTreeMap<String, f32>,
    /// Displays found (target, name).
    pub displays: Vec<(String, String)>,
    /// Every connected monitor, with or without brightness control (the
    /// brightness widget and "This PC" list them all).
    pub screens: Vec<Screen>,
}

/// A connected monitor and how (or whether) its brightness is set.
#[derive(Clone, Debug, PartialEq, Default, Serialize)]
pub struct Screen {
    pub name: String,
    /// "card1-DP-1" ("" when only ddcutil or the backlight knows it).
    pub connector: String,
    /// "backlight:<name>" / "ddc:<n>"; None: no control.
    pub target: Option<String>,
    /// "backlight", "ddc" or "none".
    pub how: &'static str,
    /// Why there's no control, for people.
    pub why: String,
}

#[derive(Default)]
struct Inner {
    /// Holds of the focus profile that's on (dropped = released).
    focus_holds: Vec<power::Hold>,
    /// DND was already on when the focus profile started (leave it on).
    dnd_before: bool,
    keep_awake: Option<power::Hold>,
    clip: VecDeque<(u64, String, u64)>,
    clip_next: u64,
    /// Latest wanted brightness per target, applied by one worker each.
    bright_tx: HashMap<String, watch::Sender<Option<u32>>>,
    /// DDC monitors' max value.
    ddc_max: HashMap<u32, u32>,
}

pub struct Desktop {
    pub state: watch::Sender<State>,
    inner: Mutex<Inner>,
}

impl Desktop {
    pub fn new() -> Self {
        Self { state: watch::Sender::new(State::default()), inner: Mutex::new(Inner::default()) }
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The tile state for a `bind`, if it's one of ours.
    pub fn bound(&self, kind: &TileKind, bind: &str) -> Option<TileState> {
        let s = self.state.borrow();
        if let Some(p) = bind.strip_prefix("power:") {
            return Some(TileState::On(s.power.as_ref().is_some_and(|x| x.active == p)));
        }
        if let Some(id) = bind.strip_prefix("focus:") {
            return Some(TileState::On(s.focus.as_deref() == Some(id)));
        }
        if bind == "keepawake" {
            return Some(TileState::On(s.keep_awake));
        }
        if let Some(t) = bind.strip_prefix("brightness:") {
            let v = s.brightness.get(t).copied().or_else(|| (t == "all").then(|| s.brightness.values().copied().next()).flatten())?;
            return Some(match kind {
                TileKind::Slider => TileState::Value(v),
                _ => TileState::Text(format!("{}%", (v * 100.0).round())),
            });
        }
        None
    }

    pub fn binds(bind: &str) -> bool {
        ["power:", "focus:", "brightness:"].iter().any(|p| bind.starts_with(p)) || bind == "keepawake"
    }

    fn set_state(&self, hub: &Hub, f: impl FnOnce(&mut State)) {
        let changed = self.state.send_if_modified(|s| {
            let before = s.clone();
            f(s);
            *s != before
        });
        if changed {
            // Sessions push tile states when the toggles change: nudge them.
            hub.toggles.send_modify(|_| {});
        }
    }
}

// ---- what's on screen ----------------------------------------------------------

/// Which sources the placed tiles need.
#[derive(Clone, Debug, Default, PartialEq)]
struct Needs {
    windows: bool,
    spaces: bool,
    clipboard: bool,
    snippets: bool,
    presenter: bool,
    power: bool,
    brightness: bool,
}

fn needs(cfg: &crate::config::Config) -> Needs {
    let mut n = Needs::default();
    for t in cfg.tiles() {
        if let TileKind::Feed { feed } = &t.kind {
            match feed.as_str() {
                "desktop:windows" => n.windows = true,
                "desktop:spaces" => n.spaces = true,
                "desktop:clipboard" => n.clipboard = true,
                "desktop:snippets" => n.snippets = true,
                "desktop:presenter" => n.presenter = true,
                "desktop:brightness" => n.brightness = true,
                _ => {}
            }
        }
        match t.bind.as_deref() {
            Some(b) if b.starts_with("power:") || b.starts_with("focus:") => n.power = true,
            Some(b) if b.starts_with("brightness:") => n.brightness = true,
            _ => {}
        }
    }
    if cfg.integrations.desktop.clipboard_history == Some(false) {
        n.clipboard = false;
    }
    n
}

/// Starts the supervisor: it (re)starts each source as tiles come and go.
pub fn spawn(hub: Arc<Hub>) {
    hub.on_feed_tap(
        "desktop",
        Arc::new({
            let hub = hub.clone();
            move |tap: String| {
                let hub = hub.clone();
                Box::pin(async move { feed_tap(&hub, &tap).await })
            }
        }),
    );
    tokio::spawn(async move {
        // Brightness and power-profile tiles are offered in the gallery
        // from what this PC has: look once (cheap, no polling), and again
        // when a monitor is plugged in or out (kernel hotplug events).
        refresh_displays(&hub).await;
        if let Some(mut hot) = power::hotplug() {
            let h = hub.clone();
            tokio::spawn(async move {
                while hot.recv().await.is_some() {
                    // The link trains and DDC/CI wakes up a moment after
                    // the event; a dock sends a burst.
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    while hot.try_recv().is_ok() {}
                    info!("monitors changed");
                    refresh_displays(&h).await;
                }
            });
        }
        if let Some(rx) = power::power_profiles().await {
            let p = rx.borrow().clone();
            hub.desktop.set_state(&hub, |s| s.power = p);
            hub.config.send_modify(|_| {}); // the gallery has profiles now
        }
        let mut cfg_rx = hub.config.subscribe();
        let mut running: HashMap<&'static str, tokio::task::JoinHandle<()>> = HashMap::new();
        loop {
            let cfg = cfg_rx.borrow_and_update().clone();
            let n = needs(&cfg);
            let want: [(&'static str, bool); 5] = [
                ("windows", n.windows || n.spaces),
                ("clipboard", n.clipboard),
                ("presenter", n.presenter),
                ("power", n.power),
                ("brightness", n.brightness),
            ];
            for (name, on) in want {
                let live = running.get(name).is_some_and(|h| !h.is_finished());
                if on && !live {
                    debug!(name, "desktop source on");
                    let h = hub.clone();
                    running.insert(
                        name,
                        tokio::spawn(async move {
                            match name {
                                "windows" => run_windows(h).await,
                                "clipboard" => run_clipboard(h).await,
                                "presenter" => run_presenter(h).await,
                                "power" => run_power(h).await,
                                _ => run_brightness(h).await,
                            }
                        }),
                    );
                } else if !on && let Some(t) = running.remove(name) {
                    debug!(name, "desktop source off");
                    t.abort();
                }
            }
            if n.snippets {
                hub.set_feed("desktop:snippets", snippets_feed(&cfg.integrations.desktop));
            }
            if cfg_rx.changed().await.is_err() {
                return;
            }
        }
    });
}

/// Why the window list is empty on this desktop (for the dock's status).
fn windows_hint() -> String {
    pd::support()
        .into_iter()
        .find(|s| s.feature.starts_with("Window list") && !s.ok)
        .map(|s| s.note)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Not available on this desktop".into())
}

/// Window list and workspaces, on every compositor event (bursts
/// coalesced); nothing runs between events.
async fn run_windows(hub: Arc<Hub>) {
    let mut rx = pd::changes().await;
    if rx.is_none() {
        let ab = pd::abilities();
        let msg = if ab.spaces { "" } else { "Not available on this desktop" };
        hub.set_feed("desktop:windows", Feed { title: "Apps".into(), status: windows_hint(), items: vec![] });
        hub.set_feed("desktop:spaces", Feed { title: "Desktops".into(), status: msg.into(), items: vec![] });
        return;
    }
    // A dock or desktops tile added later needs its feed now, not at the
    // next window event.
    let mut cfg_rx = hub.config.subscribe();
    let mut last;
    loop {
        let cfg = cfg_rx.borrow_and_update().clone();
        let n = needs(&cfg);
        let (wins, spaces) = (
            if n.windows || n.spaces { tokio::task::spawn_blocking(pd::windows).await.unwrap_or_default() } else { vec![] },
            if n.spaces { pd::spaces().await } else { vec![] },
        );
        if n.windows {
            let mut f = windows_feed(&wins);
            // KDE / GNOME: the KWin script or the extension isn't there (yet).
            if wins.is_empty() && !pd::abilities().window_list {
                f.status = windows_hint();
            }
            hub.set_feed("desktop:windows", f);
        }
        if n.spaces {
            hub.set_feed("desktop:spaces", spaces_feed(&spaces, &wins));
        }
        last = std::time::Instant::now();
        let Some(r) = rx.as_mut() else { return };
        tokio::select! {
            c = r.changed() => {
                if c.is_err() {
                    return;
                }
                // A window opening fires several events at once, and a
                // title that animates (a spinner) fires many a second:
                // at most ~3 refreshes a second, the latest state wins.
                tokio::time::sleep(Duration::from_millis(60)).await;
                let since = last.elapsed();
                if since < Duration::from_millis(300) {
                    tokio::time::sleep(Duration::from_millis(300) - since).await;
                }
                r.borrow_and_update();
            }
            c = cfg_rx.changed() => if c.is_err() { return },
        }
    }
}

fn app_label(app: &str) -> String {
    pd::app_name(app).unwrap_or_else(|| {
        let a = app.rsplit('.').next().unwrap_or(app);
        let mut c = a.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    })
}

fn windows_feed(wins: &[pd::Win]) -> Feed {
    let items = wins
        .iter()
        .map(|w| {
            let name = app_label(&w.app);
            FeedItem {
                title: if w.title.trim().is_empty() { name.clone() } else { w.title.clone() },
                sub: name,
                trailing: if w.minimized { "hidden".into() } else { w.space.clone() },
                accent: if w.focused { "blue".into() } else { String::new() },
                tap: Some(format!("win:focus:{}", w.id)),
                image: (!w.app.is_empty()).then(|| format!("icon:{}", w.app)),
            }
        })
        .collect::<Vec<_>>();
    Feed { title: "Apps".into(), status: format!("{} open", items.len()), items }
}

fn spaces_feed(spaces: &[pd::Space], wins: &[pd::Win]) -> Feed {
    let items = spaces
        .iter()
        .map(|s| {
            let mut apps: Vec<String> = wins.iter().filter(|w| w.space == s.name && !w.minimized).map(|w| app_label(&w.app)).collect();
            apps.dedup();
            FeedItem {
                title: if s.name.parse::<i64>().is_ok() { format!("Desktop {}", s.name) } else { s.name.clone() },
                sub: apps.join(", "),
                trailing: if s.windows > 0 { s.windows.to_string() } else { String::new() },
                accent: if s.active { "blue".into() } else { String::new() },
                tap: Some(format!("ws:{}", s.id)),
                image: None,
            }
        })
        .collect::<Vec<_>>();
    let cur = spaces.iter().find(|s| s.active).map(|s| s.name.clone()).unwrap_or_default();
    Feed { title: "Desktops".into(), status: cur, items }
}

fn snippets_feed(cfg: &DesktopCfg) -> Feed {
    Feed {
        title: "Snippets".into(),
        status: if cfg.snippets.is_empty() { "Add some in the admin panel".into() } else { String::new() },
        items: cfg
            .snippets
            .iter()
            .map(|s| FeedItem {
                title: s.name.clone(),
                sub: one_line(&s.text, 80),
                tap: Some(format!("snip:{}", s.id)),
                ..Default::default()
            })
            .collect(),
    }
}

fn one_line(t: &str, max: usize) -> String {
    let l = t.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    if l.chars().count() > max { l.chars().take(max - 1).collect::<String>() + "…" } else { l.to_string() }
}

/// The presenter's status line: the app that gets the keys.
async fn run_presenter(hub: Arc<Hub>) {
    let mut rx = hub.focus.clone();
    loop {
        let f = rx.borrow_and_update().clone();
        let status = f.map(|f| if f.title.is_empty() { app_label(&f.app) } else { f.title }).unwrap_or_default();
        hub.set_feed("desktop:presenter", Feed { title: "Presenter".into(), status, items: vec![] });
        if rx.changed().await.is_err() {
            return;
        }
    }
}

async fn run_power(hub: Arc<Hub>) {
    let Some(mut rx) = power::power_profiles().await else { return };
    loop {
        let p = rx.borrow_and_update().clone();
        hub.desktop.set_state(&hub, |s| s.power = p);
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// Keeps the backlight's value fresh when something writes it, monitors'
/// DDC values now and then (their own buttons change them, unannounced),
/// and the brightness widget's feed.
async fn run_brightness(hub: Arc<Hub>) {
    let mut w = power::backlight_watch();
    let mut state_rx = hub.desktop.state.subscribe();
    let mut ddc_every = tokio::time::interval(Duration::from_secs(60));
    ddc_every.tick().await;
    read_backlights(&hub);
    publish_brightness(&hub);
    loop {
        tokio::select! {
            r = async { w.as_mut().unwrap().recv().await }, if w.is_some() => {
                if r.is_none() {
                    w = None;
                }
                read_backlights(&hub);
            }
            _ = ddc_every.tick() => read_ddc_values(&hub).await,
            r = state_rx.changed() => {
                if r.is_err() {
                    return;
                }
                state_rx.borrow_and_update();
                publish_brightness(&hub);
            }
        }
    }
}

fn read_backlights(hub: &Hub) {
    let bl = power::backlights();
    hub.desktop.set_state(hub, |s| {
        for b in bl {
            s.brightness.insert(format!("backlight:{}", b.name), b.value as f32 / b.max as f32);
        }
    });
}

/// Re-reads each DDC monitor's brightness (skipped while one is being set).
async fn read_ddc_values(hub: &Arc<Hub>) {
    let targets: Vec<String> = hub.desktop.state.borrow().displays.iter().map(|d| d.0.clone()).filter(|t| t.starts_with("ddc:")).collect();
    for t in targets {
        let Some(n) = t.strip_prefix("ddc:").and_then(|n| n.parse::<u32>().ok()) else { continue };
        if let Ok((v, max)) = power::ddc_get(n).await {
            hub.desktop.inner().ddc_max.insert(n, max.max(1));
            hub.desktop.set_state(hub, |s| {
                s.brightness.insert(t.clone(), v as f32 / max.max(1) as f32);
            });
        }
    }
}

/// The `desktop:brightness` feed: every monitor, with its value. Items:
/// `title` name, `sub` how / why not, `trailing` `value=0.42;how=ddc`,
/// `tap` the target (the phone sends `bright:<target>=<0..1>` while
/// dragging; `bright:all=<v>` sets every one).
pub fn brightness_feed(st: &State) -> Feed {
    let items = st
        .screens
        .iter()
        .map(|sc| {
            let v = sc.target.as_ref().and_then(|t| st.brightness.get(t)).copied();
            FeedItem {
                title: sc.name.clone(),
                sub: match sc.how {
                    "backlight" => "Built-in".into(),
                    "ddc" => "DDC/CI".into(),
                    _ => sc.why.clone(),
                },
                trailing: format!("{}how={}", v.map(|v| format!("value={v:.3};")).unwrap_or_default(), sc.how),
                accent: String::new(),
                tap: sc.target.clone(),
                image: None,
            }
        })
        .collect();
    let n = st.screens.iter().filter(|s| s.target.is_some()).count();
    Feed {
        title: "Brightness".into(),
        status: match n {
            0 if st.screens.is_empty() => "No displays found".into(),
            0 => "No display here can be dimmed".into(),
            _ => String::new(),
        },
        items,
    }
}

fn publish_brightness(hub: &Hub) {
    let f = brightness_feed(&hub.desktop.state.borrow());
    hub.set_feed("desktop:brightness", f);
}

/// Matches monitors (DRM connectors), backlights and DDC/CI monitors into
/// one list. `ddc` is None when DDC/CI can't be used here (with why).
pub fn screens(monitors: &[power::Monitor], backlights: &[power::Backlight], ddc: Result<&power::DdcDetect, &str>) -> Vec<Screen> {
    let mut out: Vec<Screen> = Vec::new();
    let mut used_bl: Vec<&str> = Vec::new();
    let mut used_ddc: Vec<u32> = Vec::new();
    for m in monitors {
        let mut sc = Screen { name: m.name.clone().unwrap_or_else(|| m.output.clone()), connector: m.connector.clone(), target: None, how: "none", why: String::new() };
        if m.internal {
            sc.name = "Built-in display".into();
        }
        if let Some(b) = m.backlight.as_deref().filter(|b| backlights.iter().any(|x| x.name == *b)) {
            sc.target = Some(format!("backlight:{b}"));
            sc.how = "backlight";
            used_bl.push(b);
        } else if let Ok(d) = ddc
            && let Some(x) = d.ok.iter().find(|x| x.connector == m.connector)
        {
            sc.target = Some(format!("ddc:{}", x.display));
            sc.how = "ddc";
            if m.name.is_none() && !x.model.is_empty() {
                sc.name = x.model.clone();
            }
            used_ddc.push(x.display);
        } else {
            sc.why = match ddc {
                _ if m.internal => "No backlight control".into(),
                Err(why) => why.to_string(),
                Ok(d) if d.without.iter().any(|x| x.connector == m.connector) => "Doesn't answer DDC/CI (turn it on in the monitor's menu)".into(),
                Ok(_) => "No DDC/CI".into(),
            };
        }
        out.push(sc);
    }
    // Backlights with no connector to match (older kernels): the one
    // panel there is. Firmware (ACPI) ones only when there's no other.
    let raw_exists = backlights.iter().any(|b| b.kind != "firmware");
    for b in backlights {
        if used_bl.contains(&b.name.as_str()) || (raw_exists && b.kind == "firmware") || !used_bl.is_empty() {
            continue;
        }
        used_bl.push(&b.name);
        let target = format!("backlight:{}", b.name);
        match out.iter_mut().find(|s| s.target.is_none() && s.why == "No backlight control") {
            Some(sc) => {
                sc.target = Some(target);
                sc.how = "backlight";
                sc.why.clear();
            }
            None => out.insert(0, Screen { name: "Built-in display".into(), connector: String::new(), target: Some(target), how: "backlight", why: String::new() }),
        }
    }
    // DDC monitors ddcutil didn't tie to a connector (its older versions,
    // some docks).
    if let Ok(d) = ddc {
        for x in d.ok.iter().filter(|x| !used_ddc.contains(&x.display)) {
            let target = format!("ddc:{}", x.display);
            match out.iter_mut().find(|s| s.target.is_none() && !s.connector.contains("eDP") && s.why != "No backlight control" && x.connector.is_empty()) {
                Some(sc) => {
                    sc.target = Some(target);
                    sc.how = "ddc";
                    sc.why.clear();
                }
                None => out.push(Screen { name: x.model.clone(), connector: x.connector.clone(), target: Some(target), how: "ddc", why: String::new() }),
            }
        }
    }
    // Two "DELL U2720Q": number them.
    let names: Vec<String> = out.iter().map(|s| s.name.clone()).collect();
    for (i, sc) in out.iter_mut().enumerate() {
        if names.iter().filter(|n| **n == names[i]).count() > 1 {
            let k = names[..i].iter().filter(|n| **n == names[i]).count();
            sc.name = format!("{} {}", sc.name, k + 1);
        }
    }
    out
}

/// Finds the displays whose brightness can be set (at start and on every
/// monitor hotplug). DDC/CI detection takes a second or two; it runs in
/// the background and nothing waits on it.
pub async fn refresh_displays(hub: &Arc<Hub>) {
    let monitors = power::monitors();
    let backlights = power::backlights();
    read_backlights(hub);
    let setup = power::ddc_setup();
    let externals = monitors.iter().any(|m| !m.internal) || monitors.is_empty();
    let ddc: Result<power::DdcDetect, String> = if !setup.ddcutil {
        Err("Needs ddcutil for DDC/CI".into())
    } else if !setup.i2c_dev {
        Err("Needs the i2c-dev module for DDC/CI".into())
    } else if !setup.i2c_access {
        Err("No access to /dev/i2c-* (the i2c group)".into())
    } else if !externals {
        Ok(Default::default()) // a laptop on its own: nothing to ask
    } else {
        power::ddc_detect().await.map_err(|e| {
            debug!(%e, "ddc detect");
            format!("DDC/CI: {e}")
        })
    };
    if let Ok(d) = &ddc {
        for x in &d.ok {
            let target = format!("ddc:{}", x.display);
            if let Ok((v, max)) = power::ddc_get(x.display).await {
                hub.desktop.inner().ddc_max.insert(x.display, max.max(1));
                hub.desktop.set_state(hub, |s| {
                    s.brightness.insert(target.clone(), v as f32 / max.max(1) as f32);
                });
            }
        }
    }
    let list = screens(&monitors, &backlights, ddc.as_ref().map_err(String::as_str));
    let displays: Vec<(String, String)> = list.iter().filter_map(|s| Some((s.target.clone()?, s.name.clone()))).collect();
    let changed = hub.desktop.state.borrow().displays != displays;
    hub.desktop.set_state(hub, |s| {
        // Monitors that went away take their values with them.
        s.brightness.retain(|t, _| displays.iter().any(|d| d.0 == *t));
        s.displays = displays;
        s.screens = list;
    });
    if changed {
        hub.config.send_modify(|_| {}); // new gallery entries
    }
}

// ---- clipboard ---------------------------------------------------------------------

const CLIP_KEEP: usize = 20;

/// What clipboard history needs here.
fn clipboard_hint() -> String {
    pd::support()
        .into_iter()
        .find(|s| s.feature.starts_with("Clipboard") && !s.ok)
        .map(|s| s.note)
        .unwrap_or_else(|| "Not available on this desktop".into())
}

async fn run_clipboard(hub: Arc<Hub>) {
    let Some(mut rx) = pd::clipboard_watch() else {
        hub.set_feed("desktop:clipboard", Feed { title: "Clipboard".into(), status: clipboard_hint(), items: vec![] });
        return;
    };
    publish_clip(&hub);
    while let Some(text) = rx.recv().await {
        {
            let mut i = hub.desktop.inner();
            i.clip.retain(|(_, t, _)| *t != text);
            let id = i.clip_next;
            i.clip_next += 1;
            i.clip.push_front((id, text, crate::unix_now()));
            i.clip.truncate(CLIP_KEEP);
        }
        publish_clip(&hub);
    }
}

fn publish_clip(hub: &Hub) {
    let items: Vec<FeedItem> = hub
        .desktop
        .inner()
        .clip
        .iter()
        .map(|(id, t, at)| {
            let lines = t.lines().count();
            FeedItem {
                title: one_line(t, 90),
                sub: if lines > 1 { format!("{} chars · {lines} lines", t.chars().count()) } else { format!("{} chars", t.chars().count()) },
                trailing: clock(*at),
                tap: Some(format!("clip:{id}")),
                ..Default::default()
            }
        })
        .collect();
    let status = if items.is_empty() { "Copy something on the PC".into() } else { format!("{} items", items.len()) };
    hub.set_feed("desktop:clipboard", Feed { title: "Clipboard".into(), status, items });
}

fn clock(unix: u64) -> String {
    use chrono::TimeZone;
    chrono::Local.timestamp_opt(unix as i64, 0).single().map(|t| t.format("%H:%M").to_string()).unwrap_or_default()
}

// ---- taps and actions -------------------------------------------------------------

/// A tap on a desktop feed row. The phone builds the long-press ones
/// from the row's own tap ("win:focus:X" → "win:close:X").
async fn feed_tap(hub: &Arc<Hub>, tap: &str) -> anyhow::Result<()> {
    if let Some(rest) = tap.strip_prefix("win:") {
        let (what, id) = rest.split_once(':').ok_or_else(|| anyhow!("bad tap"))?;
        let op = match what {
            "focus" => WinOp::Focus,
            "close" => WinOp::Close,
            "min" => WinOp::Minimize,
            "max" => WinOp::Snap(Snap::Maximize),
            "full" => WinOp::Snap(Snap::Fullscreen),
            "left" => WinOp::Snap(Snap::Left),
            "right" => WinOp::Snap(Snap::Right),
            w => bail!("unknown window action {w}"),
        };
        return Ok(pd::window_op(Some(id), op).await?);
    }
    if let Some(ws) = tap.strip_prefix("ws:") {
        return Ok(pd::switch_space(ws).await?);
    }
    if tap == "clip:clear" {
        hub.desktop.inner().clip.clear();
        publish_clip(hub);
        return Ok(());
    }
    if let Some(rest) = tap.strip_prefix("clip:") {
        let (paste, id) = match rest.strip_prefix("paste:") {
            Some(id) => (true, id),
            None => (false, rest),
        };
        let id: u64 = id.parse().context("bad clipboard item")?;
        let text = hub.desktop.inner().clip.iter().find(|c| c.0 == id).map(|c| c.1.clone()).ok_or_else(|| anyhow!("that item is gone"))?;
        let keys = if cfg!(target_os = "macos") { "cmd+v" } else { "ctrl+v" };
        return copy_and_maybe_paste(hub, &text, paste.then_some(keys)).await;
    }
    if let Some(rest) = tap.strip_prefix("snip:") {
        let (paste, id) = match rest.strip_prefix("paste:") {
            Some(id) => (true, id),
            None => (false, rest),
        };
        return run(hub, DesktopCmd::Snippet { id: id.into(), paste }).await;
    }
    if let Some(k) = tap.strip_prefix("pres:") {
        return run(hub, DesktopCmd::Presenter { key: k.into() }).await;
    }
    // The brightness widget's sliders: "bright:ddc:1=0.42", "bright:all=0.5".
    if let Some((target, v)) = tap.strip_prefix("bright:").and_then(|r| r.rsplit_once('=')) {
        let v: f32 = v.parse().context("bad brightness")?;
        return run(hub, DesktopCmd::Brightness { target: target.into(), set: Some(v), step: None }).await;
    }
    bail!("unknown desktop tap")
}

async fn copy_and_maybe_paste(hub: &Arc<Hub>, text: &str, paste: Option<&str>) -> anyhow::Result<()> {
    pd::copy_text(text).await?;
    if let Some(keys) = paste {
        // Let the clipboard owner settle before the app asks for it.
        tokio::time::sleep(Duration::from_millis(120)).await;
        hub.run(Action::Hotkey { keys: keys.into() }).await?;
    } else {
        hub.toast("Copied on the PC");
    }
    Ok(())
}

/// Runs a desktop action (tiles, rules, the admin panel).
pub async fn run(hub: &Arc<Hub>, cmd: DesktopCmd) -> anyhow::Result<()> {
    let cfg = hub.config.borrow().integrations.desktop.clone();
    match cmd {
        DesktopCmd::Snap { to } => pd::window_op(None, WinOp::Snap(to)).await?,
        DesktopCmd::Space { to } => pd::switch_space(&to).await?,
        DesktopCmd::Layout { id } => {
            let l = cfg.layouts.iter().find(|l| l.id == id).ok_or_else(|| anyhow!("no layout `{id}`"))?;
            apply_layout(l).await?;
        }
        DesktopCmd::Display { id } => {
            let d = cfg.displays.iter().find(|d| d.id == id).ok_or_else(|| anyhow!("no display setup `{id}`"))?;
            pd::apply_monitors(&d.outputs).await?;
            hub.toast(format!("Displays: {}", d.name));
        }
        DesktopCmd::Power { profile } => {
            power::set_power_profile(&profile).await?;
        }
        DesktopCmd::Focus { id, on } => set_focus(hub, &cfg, &id, on).await?,
        DesktopCmd::Snippet { id, paste } => {
            let s = cfg.snippets.iter().find(|s| s.id == id).ok_or_else(|| anyhow!("no snippet `{id}`"))?;
            let default = if cfg!(target_os = "macos") { "cmd+v" } else { "ctrl+v" };
            let keys = if s.paste_keys.trim().is_empty() { default } else { s.paste_keys.trim() };
            copy_and_maybe_paste(hub, &s.text, paste.then_some(keys)).await?;
        }
        DesktopCmd::Screenshot { what } => {
            let dir = if cfg.screenshot_dir.trim().is_empty() {
                directories::UserDirs::new()
                    .and_then(|u| u.picture_dir().map(|p| p.to_path_buf()))
                    .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().join("Pictures")))
                    .ok_or_else(|| anyhow!("no Pictures folder"))?
                    .join("Screenshots")
            } else {
                std::path::PathBuf::from(cfg.screenshot_dir.trim())
            };
            std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
            let name = format!("Screenshot_{}.png", chrono::Local::now().format("%Y-%m-%d_%H-%M-%S"));
            let path = dir.join(&name);
            pd::screenshot(&path, what).await?;
            hub.toast(format!("Saved {name}"));
        }
        DesktopCmd::KeepAwake { on } => {
            let now = hub.desktop.state.borrow().keep_awake;
            let want = on.unwrap_or(!now);
            if want != now {
                let hold = if want { Some(power::keep_awake("Kept awake from the phone").await?) } else { None };
                hub.desktop.inner().keep_awake = hold;
                hub.desktop.set_state(hub, |s| s.keep_awake = want);
                info!(on = want, "keep awake");
            }
        }
        DesktopCmd::Brightness { target, set, step } => {
            let targets: Vec<String> = if target == "all" {
                hub.desktop.state.borrow().displays.iter().map(|d| d.0.clone()).collect()
            } else {
                vec![target]
            };
            for t in targets {
                let cur = hub.desktop.state.borrow().brightness.get(&t).copied().unwrap_or(0.5);
                let v = match (set, step) {
                    (Some(v), _) => v,
                    (None, Some(s)) => cur + s,
                    _ => bail!("brightness needs `set` or `step`"),
                };
                set_brightness(hub, &t, v);
            }
        }
        DesktopCmd::Presenter { key } => {
            let keys = cfg.presenter.key(&key).ok_or_else(|| anyhow!("unknown presenter key `{key}`"))?.to_string();
            hub.run(Action::Hotkey { keys }).await?;
        }
    }
    Ok(())
}

/// Slider moves: the newest value wins; one worker per display applies
/// them (DDC takes ~100 ms a write, so most drag steps are skipped).
pub fn set_brightness(hub: &Arc<Hub>, target: &str, v: f32) {
    let v = v.clamp(0.0, 1.0);
    if target == "all" {
        let all: Vec<String> = hub.desktop.state.borrow().displays.iter().map(|d| d.0.clone()).collect();
        for t in all {
            set_brightness(hub, &t, v);
        }
        return;
    }
    let raw = if let Some(name) = target.strip_prefix("backlight:") {
        let Some(b) = power::backlights().into_iter().find(|b| b.name == name) else { return };
        // Never fully dark: 0 turns some panels off.
        ((v * b.max as f32).round() as u32).max(b.max / 100).max(1)
    } else if let Some(n) = target.strip_prefix("ddc:").and_then(|n| n.parse::<u32>().ok()) {
        let max = hub.desktop.inner().ddc_max.get(&n).copied().unwrap_or(100);
        (v * max as f32).round() as u32
    } else {
        return;
    };
    hub.desktop.set_state(hub, |s| {
        s.brightness.insert(target.to_string(), v);
    });
    let mut i = hub.desktop.inner();
    if let Some(tx) = i.bright_tx.get(target)
        && !tx.is_closed()
    {
        tx.send_replace(Some(raw));
        return;
    }
    let tx = watch::Sender::new(Some(raw));
    let mut rx = tx.subscribe();
    i.bright_tx.insert(target.to_string(), tx);
    let target = target.to_string();
    tokio::spawn(async move {
        loop {
            let want = *rx.borrow_and_update();
            if let Some(raw) = want {
                let res = if let Some(name) = target.strip_prefix("backlight:") {
                    power::set_backlight(name, raw).await
                } else {
                    let n: u32 = target[4..].parse().unwrap_or(1);
                    power::ddc_set(n, raw).await
                };
                if let Err(e) = res {
                    warn!(%target, "brightness: {e}");
                }
            }
            if rx.changed().await.is_err() {
                return;
            }
        }
    });
}

async fn apply_layout(l: &WindowLayout) -> anyhow::Result<()> {
    let wins = tokio::task::spawn_blocking(pd::windows).await?;
    if wins.is_empty() {
        bail!("window layouts need a window list, which this desktop doesn't share");
    }
    let mut used = std::collections::HashSet::new();
    let mut placed = 0;
    for s in &l.slots {
        let pat = s.app.trim().to_lowercase();
        let Some(w) = wins.iter().find(|w| !pat.is_empty() && w.app.contains(&pat) && !used.contains(&w.id)) else { continue };
        used.insert(w.id.clone());
        if !s.space.trim().is_empty() {
            pd::window_op(Some(&w.id), WinOp::ToSpace(s.space.trim().into())).await?;
        }
        pd::window_op(Some(&w.id), WinOp::Place { x: s.x, y: s.y, w: s.w, h: s.h }).await?;
        placed += 1;
    }
    if placed == 0 {
        bail!("none of the layout's apps is open");
    }
    Ok(())
}

/// The focused workspace's windows as layout slots (fractions of their
/// monitor), for "capture" in the admin panel.
pub async fn capture_layout() -> Vec<Slot> {
    let wins = tokio::task::spawn_blocking(pd::windows).await.unwrap_or_default();
    let mons = pd::monitors().await;
    let Some(active) = wins.iter().find(|w| w.focused).map(|w| w.space_id) else { return vec![] };
    wins.iter()
        .filter(|w| w.space_id == active)
        .filter_map(|w| {
            let m = mons.iter().find(|m| m.id == w.monitor)?;
            let (ux, uy, uw, uh) = m.usable();
            let f = |v: i32, o: i32, len: i32| (((v - o) as f32 / len as f32) * 100.0).round() / 100.0;
            Some(Slot {
                app: w.app.clone(),
                x: f(w.at.0, ux, uw).clamp(0.0, 1.0),
                y: f(w.at.1, uy, uh).clamp(0.0, 1.0),
                w: f(w.size.0, 0, uw).clamp(0.05, 1.0),
                h: f(w.size.1, 0, uh).clamp(0.05, 1.0),
                space: String::new(),
            })
        })
        .collect()
}

async fn set_focus(hub: &Arc<Hub>, cfg: &DesktopCfg, id: &str, on: Option<bool>) -> anyhow::Result<()> {
    let p = cfg.focus_profiles.iter().find(|p| p.id == id).ok_or_else(|| anyhow!("no focus profile `{id}`"))?;
    let active = hub.desktop.state.borrow().focus.clone();
    let want = on.unwrap_or(active.as_deref() != Some(id));
    if want == (active.as_deref() == Some(id)) {
        return Ok(());
    }
    // Whatever was on ends first (its holds drop, DND as it was).
    if let Some(old) = active.as_deref().and_then(|a| cfg.focus_profiles.iter().find(|p| p.id == a)) {
        end_focus(hub, old);
    }
    if !want {
        return Ok(());
    }
    let mut holds = Vec::new();
    let dnd_before = hub.dnd.borrow().unwrap_or(false);
    if p.dnd {
        if !dnd_before {
            crate::system::run(mira_proto::SystemCmd::DndOn);
        }
        // KDE's notification server: banners held back while this lives.
        if let Ok(h) = power::inhibit_notifications(&p.name).await {
            holds.push(h);
        }
    }
    if !p.power.is_empty() {
        match power::hold_power_profile(&p.power, &format!("Focus: {}", p.name)).await {
            Ok(h) => holds.push(h),
            Err(e) => warn!("focus: power profile: {e}"),
        }
    }
    if p.keep_awake
        && let Ok(h) = power::keep_awake(&format!("Focus: {}", p.name)).await
    {
        holds.push(h);
    }
    if !p.close_apps.is_empty() {
        let wins = tokio::task::spawn_blocking(pd::windows).await.unwrap_or_default();
        for w in wins {
            if p.close_apps.iter().map(|a| a.trim().to_lowercase()).any(|a| !a.is_empty() && w.app.contains(&a))
                && let Err(e) = pd::window_op(Some(&w.id), WinOp::Close).await
            {
                warn!(app = w.app, "focus: close: {e}");
            }
        }
    }
    {
        let mut i = hub.desktop.inner();
        i.focus_holds = holds;
        i.dnd_before = dnd_before;
    }
    hub.desktop.set_state(hub, |s| s.focus = Some(p.id.clone()));
    hub.toast(format!("Focus: {} on", p.name));
    Ok(())
}

fn end_focus(hub: &Arc<Hub>, p: &FocusProfile) {
    let dnd_before = {
        let mut i = hub.desktop.inner();
        i.focus_holds.clear();
        i.dnd_before
    };
    if p.dnd && !dnd_before {
        crate::system::run(mira_proto::SystemCmd::DndOff);
    }
    hub.desktop.set_state(hub, |s| s.focus = None);
    hub.toast(format!("Focus: {} off", p.name));
}

// ---- gallery -----------------------------------------------------------------------

fn tile(label: &str, icon: Option<&str>, kind: TileKind) -> TileCfg {
    TileCfg {
        id: String::new(),
        x: 0,
        y: 0,
        w: 1,
        h: 1,
        label: label.into(),
        icon: icon.map(Into::into),
        kind,
        bind: None,
        on_press: None,
        on_release: None,
        off_press: None,
        parts: vec![],
    }
}

fn act(cmd: DesktopCmd) -> Option<Action> {
    Some(Action::Desktop { cmd })
}

fn item(id: String, name: &str, cat: &str, w: u8, h: u8, tile: TileCfg) -> Item {
    Item { id, name: name.into(), category: cat.into(), w, h, tile }
}

fn feed(id: &str, name: &str, cat: &str, w: u8, h: u8) -> Item {
    item(format!("feed:{id}:{w}x{h}"), name, cat, w, h, tile(name, None, TileKind::Feed { feed: id.into() }))
}

fn button(id: &str, name: &str, cat: &str, icon: &str, cmd: DesktopCmd) -> Item {
    item(id.into(), name, cat, 1, 1, TileCfg { on_press: act(cmd), ..tile(name, Some(icon), TileKind::Button) })
}

fn toggle(id: &str, name: &str, cat: &str, icon: &str, bind: String, cmd: DesktopCmd) -> Item {
    item(id.into(), name, cat, 1, 1, TileCfg { bind: Some(bind), on_press: act(cmd), ..tile(name, Some(icon), TileKind::Toggle) })
}

/// Gallery entries for what this PC can do.
pub fn catalog_items(hub: &Hub) -> Vec<Item> {
    let ab = pd::abilities();
    let cfg = hub.config.borrow().integrations.desktop.clone();
    let st = hub.desktop.state.borrow().clone();
    let mut v = Vec::new();
    const D: &str = "Desktop";
    if ab.window_list {
        v.push(feed("desktop:windows", "App dock", D, 4, 2));
        v.push(feed("desktop:windows", "Open windows", D, 4, 4));
    }
    if ab.spaces {
        v.push(feed("desktop:spaces", "Desktops", D, 4, 2));
        v.push(button("desk:space:prev", "Previous desktop", D, "desk_prev", DesktopCmd::Space { to: "-1".into() }));
        v.push(button("desk:space:next", "Next desktop", D, "desk_next", DesktopCmd::Space { to: "+1".into() }));
    }
    if ab.snap {
        for (id, name, icon, to) in [
            ("left", "Window: left half", "snap_left", Snap::Left),
            ("right", "Window: right half", "snap_right", Snap::Right),
            ("maximize", "Window: maximize", "maximize", Snap::Maximize),
            ("fullscreen", "Window: fullscreen", "fullscreen", Snap::Fullscreen),
            ("center", "Window: center", "center", Snap::Center),
        ] {
            v.push(button(&format!("desk:snap:{id}"), name, D, icon, DesktopCmd::Snap { to }));
        }
        if ab.tiling {
            v.push(button("desk:snap:tile", "Window: back to tiling", D, "tile", DesktopCmd::Snap { to: Snap::Tile }));
        }
    }
    if ab.layouts {
        for l in &cfg.layouts {
            v.push(button(&format!("desk:layout:{}", l.id), &format!("Layout: {}", l.name), D, "layout", DesktopCmd::Layout { id: l.id.clone() }));
        }
    }
    if ab.display_setups {
        for d in &cfg.displays {
            v.push(button(&format!("desk:display:{}", d.id), &format!("Displays: {}", d.name), D, "monitor", DesktopCmd::Display { id: d.id.clone() }));
        }
    }
    const P: &str = "Power & focus";
    if !st.displays.is_empty() {
        // Every monitor in one widget, a slider each.
        v.push(feed("desktop:brightness", "Brightness: every display", P, 4, 2));
    }
    if st.displays.len() > 1 {
        v.push(item(
            "desk:brightness:all:4x1".into(),
            "Brightness: all displays together",
            P,
            4,
            1,
            TileCfg { bind: Some("brightness:all".into()), ..tile("All displays", Some("brightness"), TileKind::Slider) },
        ));
    }
    for (target, name) in &st.displays {
        for (w, h, suffix) in [(1u8, 3u8, ""), (4, 1, " (bar)")] {
            v.push(item(
                format!("desk:brightness:{target}:{w}x{h}"),
                &format!("Brightness: {name}{suffix}"),
                P,
                w,
                h,
                TileCfg { bind: Some(format!("brightness:{target}")), ..tile(name, Some("brightness"), TileKind::Slider) },
            ));
        }
    }
    if let Some(p) = &st.power {
        for prof in &p.available {
            let (name, icon) = match prof.as_str() {
                "performance" => ("Performance", "speed"),
                "power-saver" => ("Power saver", "eco"),
                _ => ("Balanced", "balance"),
            };
            v.push(toggle(&format!("desk:power:{prof}"), &format!("Power: {name}"), P, icon, format!("power:{prof}"), DesktopCmd::Power { profile: prof.clone() }));
        }
    }
    for f in &cfg.focus_profiles {
        v.push(toggle(&format!("desk:focus:{}", f.id), &format!("Focus: {}", f.name), P, "focus", format!("focus:{}", f.id), DesktopCmd::Focus { id: f.id.clone(), on: None }));
    }
    v.push(toggle("desk:keepawake", "Keep awake", P, "coffee", "keepawake".into(), DesktopCmd::KeepAwake { on: None }));
    const T: &str = "Tools";
    // Only what works with this desktop's tools.
    if ab.screenshot {
        v.push(button("desk:screenshot", "Screenshot (saved on the PC)", T, "screenshot", DesktopCmd::Screenshot { what: Shot::Screen }));
    }
    if ab.screenshot_window {
        v.push(button("desk:screenshot:window", "Screenshot of the window", T, "screenshot", DesktopCmd::Screenshot { what: Shot::Window }));
    }
    if ab.clipboard_watch {
        v.push(feed("desktop:clipboard", "Clipboard history", T, 4, 3));
    }
    v.push(feed("desktop:snippets", "Snippets", T, 4, 2));
    for s in &cfg.snippets {
        v.push(button(&format!("desk:snippet:{}", s.id), &format!("Snippet: {}", s.name), T, "snippet", DesktopCmd::Snippet { id: s.id.clone(), paste: false }));
        v.push(button(&format!("desk:snippet-paste:{}", s.id), &format!("Paste: {}", s.name), T, "paste", DesktopCmd::Snippet { id: s.id.clone(), paste: true }));
    }
    v.push(feed("desktop:presenter", "Presentation remote", T, 4, 3));
    v.push(button("desk:pres:next", "Next slide", T, "slide_next", DesktopCmd::Presenter { key: "next".into() }));
    v.push(button("desk:pres:prev", "Previous slide", T, "slide_prev", DesktopCmd::Presenter { key: "prev".into() }));
    v.push(button("desk:pres:black", "Black screen", T, "slide_black", DesktopCmd::Presenter { key: "black".into() }));
    v
}

/// Everything [catalog_items] reads, for the gallery cache.
pub fn fingerprint(hub: &Hub, h: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    let cfg = hub.config.borrow();
    let d = &cfg.integrations.desktop;
    for s in &d.snippets {
        (&s.id, &s.name).hash(h);
    }
    for f in &d.focus_profiles {
        (&f.id, &f.name).hash(h);
    }
    for l in &d.layouts {
        (&l.id, &l.name).hash(h);
    }
    for x in &d.displays {
        (&x.id, &x.name).hash(h);
    }
    let st = hub.desktop.state.borrow();
    st.displays.hash(h);
    st.power.as_ref().map(|p| p.available.clone()).hash(h);
    // KDE's KWin script and GNOME's extension come up after start.
    pd::abilities().hash(h);
}

// ---- admin panel ---------------------------------------------------------------------

pub mod admin {
    use super::*;
    use crate::AppState;
    use axum::extract::State;
    use axum::http::StatusCode;
    use axum::response::{IntoResponse, Response};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::json;

    type St = State<Arc<AppState>>;

    pub fn router() -> Router<Arc<AppState>> {
        Router::new()
            .route("/api/desktop", get(status).put(save))
            .route("/api/desktop/capture-layout", post(capture))
            .route("/api/desktop/capture-displays", post(capture_displays))
            .route("/api/desktop/detect-displays", post(detect))
            .route("/api/desktop/gnome-extension", post(gnome_install).delete(gnome_remove))
    }

    /// GNOME: installs the window bridge extension (only ever on this
    /// request from the admin panel).
    async fn gnome_install(State(st): St) -> Response {
        match pd::install_gnome_extension().await {
            Ok(msg) => {
                st.hub.config.send_modify(|_| {}); // the gallery may grow once it answers
                Json(json!({ "ok": true, "message": msg })).into_response()
            }
            Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e.to_string() }))).into_response(),
        }
    }

    async fn gnome_remove() -> Response {
        match pd::remove_gnome_extension().await {
            Ok(()) => Json(json!({ "ok": true })).into_response(),
            Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e.to_string() }))).into_response(),
        }
    }

    async fn status(State(st): St) -> Json<serde_json::Value> {
        let hub = &st.hub;
        let ab = pd::abilities();
        let ddc = power::ddc_setup();
        let s = hub.desktop.state.borrow().clone();
        let tool = |t: &str| pd::which(t);
        let mac = cfg!(target_os = "macos");
        let in_i2c = std::process::Command::new("id").arg("-nG").output().map(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().any(|g| g == "i2c")).unwrap_or(false);
        Json(json!({
            "compositor": pd::compositor().name(),
            "compositor_id": pd::compositor().id(),
            "abilities": {
                "window_list": ab.window_list, "spaces": ab.spaces, "snap": ab.snap, "layouts": ab.layouts, "display_setups": ab.display_setups,
                "focus_tracking": ab.focus_tracking, "screenshot": ab.screenshot, "clipboard_watch": ab.clipboard_watch, "hotkeys": ab.hotkeys,
            },
            // What works on this desktop and how (or what it needs).
            "support": pd::support(),
            "gnome_extension": pd::gnome_extension(),
            "tools": {
                // macOS has its clipboard (pbcopy, NSPasteboard), screenshots
                // (screencapture) and app icons (sips) built in.
                "wl_clipboard": mac || (tool("wl-copy") && tool("wl-paste")),
                "xclip": tool("xclip"), "clipnotify": tool("clipnotify"),
                "wmctrl": tool("wmctrl"), "xprop": tool("xprop"), "xdotool": tool("xdotool"), "xrandr": tool("xrandr"),
                "grim": mac || tool("grim"), "slurp": tool("slurp"), "spectacle": tool("spectacle"),
                "rsvg_convert": mac || tool("rsvg-convert"), "kscreen_doctor": tool("kscreen-doctor"),
                "power_profiles": s.power.is_some(),
            },
            "ddc": { "ddcutil": ddc.ddcutil, "i2c_dev": ddc.i2c_dev, "i2c_access": ddc.i2c_access, "in_i2c_group": in_i2c },
            "displays": s.displays.iter().map(|(t, n)| json!({ "target": t, "name": n, "value": s.brightness.get(t) })).collect::<Vec<_>>(),
            "screens": s.screens,
            "power": s.power.as_ref().map(|p| json!({ "active": p.active, "available": p.available })),
            "focus": s.focus,
            "keep_awake": s.keep_awake,
            "config": hub.config.borrow().integrations.desktop,
        }))
    }

    async fn save(State(st): St, Json(d): Json<DesktopCfg>) -> Response {
        let mut d = d;
        // Ids for new entries; names are what people see.
        let fix = |id: &mut String, name: &str, prefix: &str| {
            if id.trim().is_empty() {
                let base: String = name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
                *id = format!("{prefix}-{}-{}", base.trim_matches('-'), crate::unix_now() % 100_000);
            }
        };
        for s in &mut d.snippets {
            fix(&mut s.id, &s.name.clone(), "snip");
        }
        for f in &mut d.focus_profiles {
            fix(&mut f.id, &f.name.clone(), "focus");
        }
        for l in &mut d.layouts {
            fix(&mut l.id, &l.name.clone(), "layout");
        }
        for x in &mut d.displays {
            fix(&mut x.id, &x.name.clone(), "display");
        }
        let p = &d.presenter;
        let keys = [&p.next, &p.prev, &p.black, &p.start, &p.end].into_iter().chain(d.snippets.iter().map(|s| &s.paste_keys).filter(|k| !k.trim().is_empty()));
        for k in keys {
            if let Err(e) = k.trim().parse::<mira_platform::keys::Combo>() {
                return (StatusCode::BAD_REQUEST, Json(json!({ "error": format!("`{k}`: {e}") }))).into_response();
            }
        }
        match st.hub.update_config(|c| {
            let changed = c.integrations.desktop != d;
            c.integrations.desktop = d;
            changed
        }) {
            Ok(()) => Json(json!({ "ok": true })).into_response(),
            Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": format!("{e:#}") }))).into_response(),
        }
    }

    async fn capture() -> Json<Vec<Slot>> {
        Json(capture_layout().await)
    }

    async fn capture_displays() -> Json<Vec<MonitorSetup>> {
        Json(pd::current_setup().await)
    }

    async fn detect(State(st): St) -> Json<serde_json::Value> {
        refresh_displays(&st.hub).await;
        let s = st.hub.desktop.state.borrow().clone();
        Json(json!({ "displays": s.displays.iter().map(|(t, n)| json!({ "target": t, "name": n })).collect::<Vec<_>>() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(connector: &str, name: Option<&str>, backlight: Option<&str>) -> power::Monitor {
        let output = connector.split_once('-').unwrap().1.to_string();
        power::Monitor {
            internal: output.starts_with("eDP"),
            connector: connector.into(),
            output,
            name: name.map(Into::into),
            backlight: backlight.map(Into::into),
            enabled: true,
        }
    }

    fn bl(name: &str, kind: &str) -> power::Backlight {
        power::Backlight { name: name.into(), value: 50, max: 100, kind: kind.into() }
    }

    fn ddc(display: u32, connector: &str, model: &str) -> power::DdcDisplay {
        power::DdcDisplay { display, model: model.into(), bus: Some(display + 3), connector: connector.into() }
    }

    #[test]
    fn laptop_and_two_monitors_one_without_ddc() {
        let monitors = [mon("card1-eDP-1", None, Some("intel_backlight")), mon("card1-DP-1", Some("DELL U2720Q"), None), mon("card1-HDMI-A-1", Some("LG HDR 4K"), None)];
        let d = power::DdcDetect { ok: vec![ddc(1, "card1-DP-1", "DELL U2720Q")], without: vec![ddc(0, "card1-HDMI-A-1", "LG")] };
        let s = screens(&monitors, &[bl("intel_backlight", "raw"), bl("acpi_video0", "firmware")], Ok(&d));
        let got: Vec<(&str, Option<&str>, &str)> = s.iter().map(|s| (s.name.as_str(), s.target.as_deref(), s.how)).collect();
        assert_eq!(
            got,
            [
                ("Built-in display", Some("backlight:intel_backlight"), "backlight"),
                ("DELL U2720Q", Some("ddc:1"), "ddc"),
                ("LG HDR 4K", None, "none"),
            ]
        );
        assert!(s[2].why.contains("DDC/CI"), "{}", s[2].why);
        let st = State { screens: s, brightness: BTreeMap::from([("ddc:1".to_string(), 0.42)]), ..Default::default() };
        let f = brightness_feed(&st);
        assert_eq!(f.items[1].trailing, "value=0.420;how=ddc");
        assert_eq!(f.items[1].tap.as_deref(), Some("ddc:1"));
        assert_eq!(f.items[2].tap, None);
        assert_eq!(f.items[0].trailing, "how=backlight", "no value read yet");
    }

    #[test]
    fn desktop_without_ddcutil_and_twin_monitors() {
        let monitors = [mon("card0-DP-1", Some("DELL P2419H"), None), mon("card0-DP-2", Some("DELL P2419H"), None)];
        let s = screens(&monitors, &[], Err("Needs ddcutil for DDC/CI"));
        assert_eq!(s.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["DELL P2419H 1", "DELL P2419H 2"]);
        assert!(s.iter().all(|s| s.target.is_none() && s.why == "Needs ddcutil for DDC/CI"));
        assert_eq!(brightness_feed(&State { screens: s, ..Default::default() }).status, "No display here can be dimmed");
    }

    #[test]
    fn backlight_without_a_connector_and_ddc_without_one() {
        // Older kernels: the panel's backlight isn't under its connector;
        // older ddcutil: no connector for the monitor.
        let monitors = [mon("card0-eDP-1", None, None), mon("card0-HDMI-A-1", None, None)];
        let d = power::DdcDetect { ok: vec![ddc(2, "", "BenQ GW2480")], without: vec![] };
        let s = screens(&monitors, &[bl("amdgpu_bl0", "raw")], Ok(&d));
        let got: Vec<(&str, Option<&str>)> = s.iter().map(|s| (s.name.as_str(), s.target.as_deref())).collect();
        assert_eq!(got, [("Built-in display", Some("backlight:amdgpu_bl0")), ("HDMI-A-1", Some("ddc:2"))]);
    }

    #[test]
    fn action_json() {
        let a: Action = serde_json::from_str(r#"{"type":"desktop","cmd":{"op":"snap","to":"left"}}"#).unwrap();
        assert_eq!(a, Action::Desktop { cmd: DesktopCmd::Snap { to: Snap::Left } });
        let b: Action = serde_json::from_str(r#"{"type":"desktop","cmd":{"op":"keep_awake"}}"#).unwrap();
        assert_eq!(b, Action::Desktop { cmd: DesktopCmd::KeepAwake { on: None } });
        let c: Action = serde_json::from_str(r#"{"type":"desktop","cmd":{"op":"screenshot","what":"window"}}"#).unwrap();
        assert_eq!(c, Action::Desktop { cmd: DesktopCmd::Screenshot { what: Shot::Window } });
    }

    #[test]
    fn config_defaults_stay_out_of_the_file() {
        let d = DesktopCfg::default();
        assert!(d.is_empty());
        assert_eq!(serde_json::to_string(&d).unwrap(), "{}");
        let f: FocusProfile = serde_json::from_str(r#"{"id":"deep","name":"Deep work"}"#).unwrap();
        assert!(f.dnd && !f.keep_awake && f.power.is_empty());
        let p: PresenterKeys = serde_json::from_str(r#"{"next":"pagedown"}"#).unwrap();
        assert_eq!((p.next.as_str(), p.prev.as_str()), ("pagedown", "left"));
    }

    #[test]
    fn presenter_keys_parse() {
        let p = PresenterKeys::default();
        for k in ["next", "prev", "black", "start", "end"] {
            p.key(k).unwrap().parse::<mira_platform::keys::Combo>().unwrap();
        }
        assert!(p.key("nope").is_none());
    }

    #[test]
    fn feeds() {
        let w = pd::Win { id: "0xa".into(), app: "zzz-unknown-app".into(), title: "".into(), space: "2".into(), focused: true, ..Default::default() };
        let f = windows_feed(&[w]);
        assert_eq!(f.items[0].title, "Zzz-unknown-app");
        assert_eq!(f.items[0].tap.as_deref(), Some("win:focus:0xa"));
        assert_eq!(f.items[0].image.as_deref(), Some("icon:zzz-unknown-app"));
        assert_eq!(f.items[0].accent, "blue");
        let s = spaces_feed(&[pd::Space { id: "2".into(), name: "2".into(), active: true, windows: 1 }], &[]);
        assert_eq!((s.items[0].title.as_str(), s.items[0].tap.as_deref()), ("Desktop 2", Some("ws:2")));
        assert_eq!(one_line("\n  hello world  \nmore", 5), "hell…");
    }

    #[test]
    fn needs_follow_placed_tiles() {
        let mut cfg = crate::config::Config::starter();
        assert_eq!(needs(&cfg), Needs::default());
        let page = &mut cfg.layouts.get_mut("phone").unwrap().pages[0];
        page.tiles.push(TileCfg { bind: Some("brightness:backlight:x".into()), ..tile("B", None, TileKind::Slider) });
        page.tiles.push(tile("C", None, TileKind::Feed { feed: "desktop:clipboard".into() }));
        let n = needs(&cfg);
        assert!(n.brightness && n.clipboard && !n.windows);
        cfg.integrations.desktop.clipboard_history = Some(false);
        assert!(!needs(&cfg).clipboard);
    }

    #[test]
    fn bound_states() {
        let d = Desktop::new();
        d.state.send_modify(|s| {
            s.power = Some(power::Profiles { active: "balanced".into(), available: vec![] });
            s.brightness.insert("backlight:x".into(), 0.25);
        });
        assert_eq!(d.bound(&TileKind::Toggle, "power:balanced"), Some(TileState::On(true)));
        assert_eq!(d.bound(&TileKind::Toggle, "power:performance"), Some(TileState::On(false)));
        assert_eq!(d.bound(&TileKind::Slider, "brightness:backlight:x"), Some(TileState::Value(0.25)));
        assert_eq!(d.bound(&TileKind::Toggle, "keepawake"), Some(TileState::On(false)));
        assert_eq!(d.bound(&TileKind::Toggle, "mute:x"), None);
        assert!(Desktop::binds("focus:deep") && !Desktop::binds("obs:x"));
    }
}
