//! On-disk configuration: per-device layouts, pages, tiles and what each
//! tile does. Lives at ~/.config/mira/config.json
//! (Windows: %APPDATA%\mira\config.json).

use mira_proto::{Layout, MediaCmd, Page, Tile, TileKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Device form factors with their own layout. Unknown forms (and tablets
/// without a layout yet) fall back to `phone`.
pub const FORMS: &[&str] = &["phone", "tablet"];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Config {
    #[serde(default = "v2")]
    pub version: u32,
    /// Keyed by form factor: "phone", "tablet".
    pub layouts: BTreeMap<String, LayoutCfg>,
    /// Where to look for updates (latest.json over https:// or file://).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_url: Option<String>,
    /// Install new releases by itself (checked every few hours): the PC
    /// updates and restarts, phones get the new app offered. On unless
    /// turned off in Admin.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub auto_update: bool,
    /// Automations: when a trigger fires, run actions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Rule>,
    /// See [`Mode`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<Mode>,
    /// Checklists shown by Notes tiles.
    #[serde(default = "default_notes")]
    pub notes: Vec<mira_proto::Note>,
    /// Built-in integrations (weather, OBS, Home Assistant, ...).
    #[serde(default)]
    pub integrations: Integrations,
    /// Per-plugin settings (plugin id -> key -> value).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plugin_settings: BTreeMap<String, BTreeMap<String, String>>,
    /// Local addresses the user let each plugin reach.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plugin_hosts: BTreeMap<String, Vec<String>>,
    /// Lite mode and plugins (see crate::perf).
    #[serde(default, skip_serializing_if = "crate::perf::PerfCfg::is_default")]
    pub performance: crate::perf::PerfCfg,
    /// Advertise this PC on the LAN (mDNS `_mira._tcp`) so phones list it.
    /// On by default; finding a PC grants nothing (see crate::discovery).
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub discovery: bool,
    /// Sharing files and texts with phones (see crate::files).
    #[serde(default, skip_serializing_if = "FilesCfg::is_default")]
    pub files: FilesCfg,
    // `offline` (1.11–1.12) is gone: the PC always has the internet and
    // the phone is the side that never goes online. An old config's
    // `"offline": true` is ignored on load (serde skips unknown keys) and
    // dropped at the next save.
}

/// File sharing with phones (Admin → Files).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct FilesCfg {
    /// Where files from phones go (None: Downloads/Mira).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// Ask before accepting a file from a phone (off: paired phones may
    /// send right away).
    pub ask: bool,
    /// Texts and links from phones go to the clipboard (else they only show
    /// in a notification and the Files page).
    pub clipboard: bool,
    /// Largest file accepted from a phone, in MiB.
    pub max_mb: u64,
    /// Text copied on the PC goes to the linked phone's clipboard (see
    /// crate::continuity). Off by default.
    pub clipboard_to_phone: bool,
}

impl Default for FilesCfg {
    fn default() -> Self {
        Self { folder: None, ask: false, clipboard: true, max_mb: 4096, clipboard_to_phone: false }
    }
}

impl FilesCfg {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// A landscape grid that fills the screen (portrait shows it transposed).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct LayoutCfg {
    pub cols: u8,
    pub rows: u8,
    pub pages: Vec<PageCfg>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PageCfg {
    pub id: String,
    pub name: String,
    /// Auto-show this screen when one of these apps is focused on the PC
    /// (case-insensitive substring of the window class / exe name).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<String>,
    pub tiles: Vec<TileCfg>,
    /// A sub-page: shown under this page (swipe up), not as its own screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Integrations {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weather: Option<WeatherCfg>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub obs: Option<ObsCfg>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_assistant: Option<HaCfg>,
    /// Internet radio stations (played on the PC with mpv).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub radio: Vec<Station>,
    /// World clock cities on the phones (IANA names, e.g. "America/New_York").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub world_cities: Vec<String>,
    /// Windows: output device the phone mic plays into (its input side is
    /// the virtual mic). Default: the first one named "Virtual Audio…".
    /// Also used on macOS (default: "BlackHole…").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub windows_mic_device: String,
    /// Show Claude subscription limits: reads each Claude Code login token
    /// and asks Anthropic's usage endpoint (off unless turned on).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub claude_quota: bool,
    /// Calendars (private iCal links).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calendars: Vec<crate::feeds::calendar::CalendarCfg>,
    /// Music services for the play queue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music: Option<crate::feeds::music::MusicCfg>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub twitch: Option<crate::feeds::streams::TwitchCfg>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub youtube: Option<crate::feeds::streams::YoutubeCfg>,
    /// MQTT broker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mqtt: Option<crate::feeds::mqtt::MqttCfg>,
    /// GitHub PRs and checks (present = on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<crate::feeds::github::GithubCfg>,
    /// Mirror PC notifications to phones (on unless set to false).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notifications: Option<bool>,
    /// Discord voice control (the client secret and tokens live in secrets.json).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discord: Option<DiscordCfg>,
    /// Where Claude Code's questions go: the phone, the terminal, or both.
    #[serde(default, skip_serializing_if = "AskRoutes::is_empty")]
    pub ai_questions: AskRoutes,
    /// Phones may send, stop and start AI work (off unless turned on).
    #[serde(default, skip_serializing_if = "SteerCfg::is_default")]
    pub ai_steer: SteerCfg,
    /// Truck telemetry (ETS2/ATS) and Minecraft server addresses; the
    /// widgets work with the defaults when this is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub games: Option<crate::apps::GamesCfg>,
    /// Desktop widgets: snippets, focus profiles, window layouts, display
    /// setups, presenter keys (see crate::desktop).
    #[serde(default, skip_serializing_if = "crate::desktop::DesktopCfg::is_empty")]
    pub desktop: crate::desktop::DesktopCfg,
    /// Soundboard clips, ducking and the sleep timer (see `sound.rs`).
    #[serde(default, skip_serializing_if = "crate::sound::SoundCfg::is_empty")]
    pub sound: crate::sound::SoundCfg,
    /// Dev tools: project tasks, containers, systemd services.
    #[serde(default, skip_serializing_if = "crate::dev::DevCfg::is_empty")]
    pub dev: crate::dev::DevCfg,
    /// Phone battery notices on the PC (see crate::battery).
    #[serde(default, skip_serializing_if = "crate::battery::BatteryCfg::is_default")]
    pub phone_battery: crate::battery::BatteryCfg,
    /// "Sleep with the PC": phones go dark after this many minutes without
    /// keyboard or mouse input on the PC (absent = 10, 0 = never for idle;
    /// lock, displays off and suspend still count).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone_sleep_idle_min: Option<u32>,
    /// Everyday apps and services (see crate::everyday).
    #[serde(default, skip_serializing_if = "crate::everyday::EverydayCfg::is_empty")]
    pub everyday: crate::everyday::EverydayCfg,
}

impl Integrations {
    /// Input idle time for "sleep with the PC", in seconds (0 = off).
    pub fn phone_sleep_idle_secs(&self) -> u32 {
        // At most a day (the compositor's timer is in milliseconds, a u32).
        self.phone_sleep_idle_min.unwrap_or(10).min(24 * 60) * 60
    }
}

/// "AI questions go to" (phone Settings → Widgets, admin panel → Claude
/// Code): a default and per-profile overrides. Kept as strings, not an
/// enum, so a hand-edited typo only falls back to the default instead of
/// making the whole config fail to load.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct AskRoutes {
    /// For every profile without its own ("" = the built-in default).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub route: String,
    /// Profile name ("default", "sol"…) → its own route.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub profiles: BTreeMap<String, String>,
}

impl AskRoutes {
    pub fn is_empty(&self) -> bool {
        self.route.is_empty() && self.profiles.is_empty()
    }

    /// The route for `profile`: its own, else the default, else
    /// [`crate::asks::Route::default`] (unknown words count as unset).
    pub fn route_for(&self, profile: &str) -> crate::asks::Route {
        use crate::asks::Route;
        self.profiles
            .get(profile)
            .and_then(|r| Route::parse(r))
            .or_else(|| Route::parse(&self.route))
            .unwrap_or_default()
    }

    /// Sets the default (`profile` empty) or one profile's route; an empty
    /// or unknown `route` clears it.
    pub fn set(&mut self, profile: &str, route: &str) {
        let r = crate::asks::Route::parse(route).map(|r| r.as_str().to_string());
        match (profile.is_empty(), r) {
            (true, r) => self.route = r.unwrap_or_default(),
            (false, Some(r)) => {
                self.profiles.insert(profile.to_string(), r);
            }
            (false, None) => {
                self.profiles.remove(profile);
            }
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct DiscordCfg {
    /// The Discord application's id (empty: RPC off, fallbacks only).
    #[serde(default)]
    pub client_id: String,
    /// Must match a Redirect URI registered for the app.
    #[serde(default = "discord_redirect")]
    pub redirect_uri: String,
    /// Discord's own keybinds, sent when RPC and Vesktop aren't there,
    /// e.g. "ctrl+shift+m" (empty: none).
    #[serde(default)]
    pub keys: DiscordKeys,
    /// Voice channels to join from the phone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<DiscordChannel>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct DiscordChannel {
    pub id: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct DiscordKeys {
    #[serde(default)]
    pub mute: String,
    #[serde(default)]
    pub deafen: String,
    #[serde(default)]
    pub ptt: String,
    #[serde(default)]
    pub leave: String,
}

pub fn discord_redirect() -> String {
    "http://localhost".into()
}

/// What a Discord tile does. Mute and deafen toggle.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscordAct {
    Mute,
    Deafen,
    Leave,
    /// Push to talk: press and release.
    PttDown,
    PttUp,
}

/// A meeting control, sent as the app's own shortcut.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MeetingCmd {
    Mute,
    Camera,
    Hand,
    Leave,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Station {
    pub name: String,
    pub url: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ObsCfg {
    #[serde(default = "localhost")]
    pub host: String,
    #[serde(default = "obs_port")]
    pub port: u16,
    #[serde(default)]
    pub password: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct HaCfg {
    /// e.g. http://homeassistant.local:8123
    pub url: String,
    /// Long-lived access token (Profile -> Security in Home Assistant).
    pub token: String,
}

fn localhost() -> String {
    "127.0.0.1".into()
}
fn obs_port() -> u16 {
    4455
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WeatherCfg {
    pub place: String,
    pub lat: f64,
    pub lon: f64,
    /// Fahrenheit instead of Celsius.
    #[serde(default)]
    pub fahrenheit: bool,
}

/// Config files written before per-device layouts existed.
#[derive(Deserialize)]
#[serde(untagged)]
enum AnyConfig {
    V2(Box<Config>),
    V1 {
        #[serde(default = "default_cols")]
        cols: u8,
        #[serde(default = "default_rows")]
        rows: u8,
        pages: Vec<PageCfg>,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct TileCfg {
    pub id: String,
    pub x: u8,
    pub y: u8,
    #[serde(default = "one")]
    pub w: u8,
    #[serde(default = "one")]
    pub h: u8,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub icon: Option<String>,
    pub kind: TileKind,
    /// Live state source: `mute:<audio target>` (toggle lights up when
    /// muted) or `volume:<audio target>` (slider position + drag sets it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_press: Option<Action>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_release: Option<Action>,
    /// Toggles without `bind`: runs when switching off (`on_press` runs when switching on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off_press: Option<Action>,
    /// A panel's buttons and toggles (kind [`TileKind::Panel`]), each with
    /// its own actions and bind. Their ids are `<this id>/<n>` (see
    /// [`Config::number_parts`]); the phone presses them by that id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<TileCfg>,
}

impl TileCfg {
    /// What the phone gets for this tile's kind: a panel carries its parts
    /// (labels and icons only, no actions).
    pub fn wire_kind(&self) -> TileKind {
        match &self.kind {
            TileKind::Panel { .. } => TileKind::Panel {
                parts: self
                    .parts
                    .iter()
                    .map(|p| Tile {
                        id: p.id.clone(),
                        x: 0,
                        y: 0,
                        w: 1,
                        h: 1,
                        label: p.label.clone(),
                        icon: p.icon.clone(),
                        kind: p.kind.clone(),
                    })
                    .collect(),
            },
            k => k.clone(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Rule {
    pub id: String,
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub trigger: Trigger,
    /// Only while all of these hold (none = always).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
    /// After running, ignore the trigger for this many seconds (a flapping
    /// Wi-Fi must not run "phone connected" ten times).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cooldown_s: u32,
    pub actions: Vec<Action>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// One condition of a rule. JSON: `{"type": "meeting", "not": true}`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Condition {
    /// Holds when the check does not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not: bool,
    #[serde(flatten)]
    pub check: Check,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Check {
    /// This app is in front (substring, case-insensitive).
    AppFocused { app: String },
    /// Local time from "HH:MM" up to "HH:MM" (past midnight if `to` is
    /// earlier), on `days` as in [`Trigger::Time`] (the day it started).
    Time {
        from: String,
        to: String,
        #[serde(default)]
        days: Vec<u8>,
    },
    PhoneConnected,
    Meeting,
    ObsRecording,
    ObsStreaming,
    /// A mode is on (empty = any).
    Mode {
        #[serde(default)]
        mode: String,
    },
    /// A Home Assistant entity's state ("on", "home"…).
    HomeAssistant { entity: String, is: String },
}

/// Working with AI sessions from the phone (see crate::steer).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct SteerCfg {
    #[serde(default)]
    pub on: bool,
    /// No notice when a long turn ends.
    #[serde(default)]
    pub quiet: bool,
    /// Where phones may start a task.
    #[serde(default)]
    pub projects: Vec<SteerProject>,
}

impl SteerCfg {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct SteerProject {
    pub id: String,
    pub name: String,
    pub dir: String,
    /// "claude" or "opencode".
    pub tool: String,
    /// Claude Code profile ("claude", "claude-work"; empty: the usual one).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub profile: String,
}

/// A set of actions to switch on and off as one ("Focus", "Streaming",
/// "Movie"). One is on at a time.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Mode {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default)]
    pub on: Vec<Action>,
    /// Run when it's switched off, or another mode takes over.
    #[serde(default)]
    pub off: Vec<Action>,
}

fn yes() -> bool {
    true
}

fn is_yes(b: &bool) -> bool {
    *b
}

/// What starts a rule. JSON: `{"type": "app_focused", "app": "obs"}`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Trigger {
    AppFocused {
        app: String,
    },
    AppUnfocused {
        app: String,
    },
    PhoneConnected,
    PhoneDisconnected,
    /// Local time "HH:MM"; `days` 1 = Monday … 7 = Sunday (empty = every day).
    Time {
        at: String,
        #[serde(default)]
        days: Vec<u8>,
    },
    /// `POST /hooks/<name>`. With a `secret`, only requests carrying it
    /// fire (header `X-Mira-Secret`; `?secret=` too on the admin port);
    /// without one, or with one under 16 characters, only requests from
    /// this PC do.
    Webhook {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secret: Option<String>,
    },
    /// A desktop notification; filters are case-insensitive substrings.
    Notification {
        #[serde(default)]
        app: Option<String>,
        #[serde(default)]
        contains: Option<String>,
    },
    ObsRecording {
        on: bool,
    },
    ObsStreaming {
        on: bool,
    },
    /// An MQTT message (`+`/`#` wildcards); `payload` must match exactly if set.
    Mqtt {
        topic: String,
        #[serde(default)]
        payload: Option<String>,
    },
    /// An app starts / quits (process name, case-insensitive substring).
    AppLaunched {
        app: String,
    },
    AppClosed {
        app: String,
    },
    /// A meeting starts / ends (signals `meeting:started` / `meeting:ended`).
    MeetingStarted,
    MeetingEnded,
    /// A calendar event is `before` minutes from its start, or from its end
    /// (`ends`). `contains`: words in its title; `call`: only events with a
    /// video call link.
    Calendar {
        #[serde(default)]
        before: u32,
        #[serde(default)]
        ends: bool,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        contains: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        call: bool,
    },
    /// Joined / left a Discord voice channel (signals
    /// `discord:voice_joined` / `discord:voice_left`).
    DiscordVoice {
        joined: bool,
    },
    /// A dev task changes state: "running", "done", "failed", "stopped"
    /// (empty = any). `task` is its id or a substring of its name.
    Task {
        task: String,
        #[serde(default)]
        state: String,
    },
    /// A container starts ("running") or stops ("exited"); empty = any.
    Container {
        container: String,
        #[serde(default)]
        state: String,
    },
    /// CI finished on a watched repo's default branch ("success" /
    /// "failure"; empty = either). Empty repo = any.
    Ci {
        #[serde(default)]
        repo: String,
        #[serde(default)]
        state: String,
    },
    /// A named signal another integration emits (`crate::rules::signal`).
    Signal {
        name: String,
    },
    /// The phone's battery crosses a level: falls to `below` (or under)
    /// while unplugged, or climbs to `above` (or over). Set one of them.
    PhoneBattery {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        below: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        above: Option<u8>,
    },
    /// The phone is plugged in (`on`) or unplugged (signals
    /// `phone:charging` / `phone:unplugged`).
    PhoneCharging {
        on: bool,
    },
    /// A Home Assistant entity changes: to the state `to` (empty = any
    /// change), or its reading passes `above` / `below`.
    HomeAssistant {
        entity: String,
        #[serde(default)]
        to: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        above: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        below: Option<f64>,
    },
    /// A mode is switched on / off (empty = any mode).
    Mode {
        #[serde(default)]
        mode: String,
        on: bool,
    },
}

/// Everything a tile can do. JSON: `{"type": "hotkey", "keys": "ctrl+shift+t"}`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    /// App path, `.desktop` file, file, folder or URL (`https://`, `spotify:`...).
    Launch {
        target: String,
        #[serde(default)]
        args: Vec<String>,
    },
    /// Key combo, e.g. `ctrl+shift+esc`.
    Hotkey {
        keys: String,
    },
    /// Types text.
    Type {
        text: String,
    },
    Delay {
        ms: u64,
    },
    /// Runs actions in order (macros, multi-actions).
    Multi {
        actions: Vec<Action>,
    },
    /// Set (`set`, 0..1) or nudge (`step`, e.g. -0.05) a volume.
    Volume {
        target: String,
        #[serde(default)]
        set: Option<f32>,
        #[serde(default)]
        step: Option<f32>,
    },
    /// `mute` omitted = toggle. Push-to-talk = on_press mute:false + on_release mute:true.
    Mute {
        target: String,
        #[serde(default)]
        mute: Option<bool>,
    },
    Media {
        cmd: MediaCmd,
    },
    /// OBS request (obs-websocket v5), e.g. {"request":"ToggleRecord"} or
    /// {"request":"SetCurrentProgramScene","data":{"sceneName":"Live"}}.
    Obs {
        request: String,
        #[serde(default)]
        data: serde_json::Value,
    },
    /// Home Assistant service call, e.g. service "light.toggle".
    /// Publish an MQTT message.
    Mqtt {
        topic: String,
        #[serde(default)]
        payload: String,
        #[serde(default)]
        retain: bool,
    },
    /// Switches a mode (its id): "toggle" (default), "on" or "off".
    Mode {
        mode: String,
        #[serde(default)]
        op: String,
    },
    HomeAssistant {
        service: String,
        #[serde(default)]
        entity: Option<String>,
        #[serde(default)]
        data: serde_json::Value,
    },
    /// Play a radio station on the PC (by name); toggles if already playing.
    /// No station = stop.
    Radio {
        #[serde(default)]
        station: Option<String>,
    },
    /// Switch every phone to a screen (by id or name).
    ShowPage {
        page: String,
    },
    /// Show a message on every phone.
    Toast {
        text: String,
    },
    /// HTTP request (webhooks out, local APIs). Body is sent as-is.
    Http {
        #[serde(default = "post")]
        method: String,
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        #[serde(default)]
        body: Option<String>,
    },
    /// Discord voice: over RPC when connected, else Vesktop, else the keybinds.
    Discord {
        cmd: DiscordAct,
    },
    /// Zoom / Teams / Google Meet: focuses the meeting window and sends the
    /// app's shortcut. `app` "zoom" | "teams" | "meet"; omitted = the meeting
    /// that's on now.
    Meeting {
        cmd: MeetingCmd,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app: Option<String>,
    },
    /// Start / stop / restart / toggle a dev task (`task:<id>`), container
    /// (`docker:<name>`) or systemd unit (`service:user:<unit>`,
    /// `service:system:<unit>`).
    Dev {
        target: String,
        #[serde(default = "toggle")]
        op: String,
    },
    /// Calls a WASM plugin's action.
    Plugin {
        plugin: String,
        action: String,
        #[serde(default)]
        args: serde_json::Value,
    },
    /// Windows, workspaces, brightness, power/focus profiles, snippets,
    /// screenshots, presenter keys (see crate::desktop::DesktopCmd).
    Desktop {
        cmd: crate::desktop::DesktopCmd,
    },
    /// Plays a soundboard clip (by id) on the speakers and into "Mira Mic
    /// (soundboard)"; a clip that's playing stops instead.
    Sound {
        clip: String,
    },
    /// Stops every soundboard clip.
    SoundStop,
    /// Mutes every microphone and output (and deafens Discord when it's
    /// connected); again: puts everything back as it was.
    PanicMute,
    /// Fades the music out over `minutes`, pauses it, then (optionally)
    /// suspends the PC. While one runs, this cancels it.
    SleepTimer {
        minutes: u32,
        #[serde(default)]
        suspend: bool,
    },
    /// Plays an app's audio on another output (`app` as the mixer names it,
    /// `output` an `out:<sink>` id or a sink name).
    RouteApp {
        app: String,
        output: String,
    },
    /// Makes an output or input the PC's default and moves what plays /
    /// records on the old one over. `target`: `out:<name>` / `in:<name>`,
    /// or a part of its name (`out:headset`, `in:yeti`), or `out:next` /
    /// `in:next` to cycle (see crate::audiodev).
    AudioDevice {
        target: String,
    },
}

fn one() -> u8 {
    1
}
fn default_notes() -> Vec<mira_proto::Note> {
    vec![mira_proto::Note {
        id: "todo".into(),
        title: "To-do".into(),
        items: vec![],
    }]
}
fn toggle() -> String {
    "toggle".into()
}
fn post() -> String {
    "POST".into()
}
fn v2() -> u32 {
    2
}
fn default_cols() -> u8 {
    5
}
fn default_rows() -> u8 {
    3
}

impl Config {
    pub fn path() -> PathBuf {
        directories::ProjectDirs::from("", "", "mira")
            .map(|d| d.config_dir().join("config.json"))
            .unwrap_or_else(|| PathBuf::from("mira-config.json"))
    }

    /// Loads the config (migrating old formats), writing the starter
    /// config on first run.
    /// The config at `path` (a starter one if there is none). A damaged
    /// file (a crash or a full disk while saving, a wrong edit by hand) is
    /// set aside and the newest good backup used, so Mira still starts.
    pub fn load_or_init(path: &Path) -> anyhow::Result<Self> {
        let e = match Self::load(path) {
            Ok(c) => return Ok(c),
            Err(e) => e,
        };
        for b in backups(path) {
            let Ok(cfg) = std::fs::read(&b).map_err(anyhow::Error::from).and_then(|t| Ok(serde_json::from_slice::<Config>(&t)?)) else { continue };
            if cfg.validate().is_err() {
                continue;
            }
            let aside = path.with_extension(format!("damaged-{}.json", chrono::Local::now().format("%Y%m%d-%H%M%S")));
            std::fs::rename(path, &aside)?;
            cfg.save(path)?;
            tracing::error!("the config was damaged ({e:#}); using the backup {}. The damaged file is kept as {}", b.display(), aside.display());
            return Ok(cfg);
        }
        Err(e)
    }

    /// Names this exact content: changes whenever anything in it does.
    pub fn revision(&self) -> String {
        crate::update::sha256_hex(&serde_json::to_vec(self).unwrap_or_default())[..16].to_string()
    }

    fn load(path: &Path) -> anyhow::Result<Self> {
        if path.exists() {
            let text = std::fs::read_to_string(path)?;
            // Windows editors (PowerShell 5, old Notepad) start UTF-8 with a BOM.
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            let any = serde_json::from_str::<AnyConfig>(&text).map_err(|e| {
                // The untagged enum hides the real problem; report the v2 error.
                match serde_json::from_str::<Config>(&text) {
                    Err(v2) if text.contains("\"layouts\"") => anyhow::anyhow!("{v2}"),
                    _ => e.into(),
                }
            })?;
            let cfg = match any {
                AnyConfig::V2(c) => *c,
                AnyConfig::V1 { cols, rows, pages } => {
                    let backup = path.with_extension("v1.json");
                    write_private(&backup, text.as_bytes())?;
                    tracing::info!(backup = %backup.display(), "migrated config to per-device layouts");
                    let cfg = Config {
                        version: 2,
                        layouts: BTreeMap::from([(
                            "phone".into(),
                            LayoutCfg { cols, rows, pages },
                        )]),
                        plugin_settings: BTreeMap::new(),
                        plugin_hosts: BTreeMap::new(),
                        performance: Default::default(),
                        integrations: Integrations::default(),
                        notes: default_notes(),
                        rules: vec![],
                        modes: vec![],
                        update_url: None,
                        auto_update: true,
                        discovery: true,
                        files: FilesCfg::default(),
                    };
                    cfg.save(path)?;
                    cfg
                }
            };
            let mut cfg = cfg;
            cfg.number_parts();
            if cfg.add_widget_home() {
                tracing::info!("added the Widget Home screen");
                cfg.save(path)?;
            }
            cfg.validate().map_err(anyhow::Error::msg)?;
            return Ok(cfg);
        }
        let cfg = Self::starter();
        cfg.save(path)?;
        Ok(cfg)
    }

    /// The phone app's Widget style shows the page with id `home` first.
    /// Configs from before it existed get the default one (when it fits).
    pub fn add_widget_home(&mut self) -> bool {
        let Some(l) = self.layouts.get_mut("phone") else { return false };
        if l.cols < 8 || l.rows < 4 || l.pages.iter().any(|p| p.id == "home") {
            return false;
        }
        let mut page: PageCfg = serde_json::from_str(include_str!("widget-home.json")).expect("widget home is valid");
        // Tile ids are unique per layout.
        let taken: std::collections::HashSet<String> = l.tiles().map(|t| t.id.clone()).collect();
        for t in &mut page.tiles {
            let mut n = 2;
            let base = t.id.clone();
            while taken.contains(&t.id) {
                t.id = format!("{base}-{n}");
                n += 1;
            }
        }
        l.pages.insert(0, page);
        true
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Keep the previous version (last 30) so no edit is ever unrecoverable.
        if path.exists() {
            let _ = backup(path);
        }
        let tmp = path.with_extension("json.tmp");
        write_private(&tmp, serde_json::to_string_pretty(self)?.as_bytes())?;
        std::fs::rename(tmp, path)?; // atomic replace
        Ok(())
    }

    pub fn validate(&self) -> Result<(), String> {
        if !self.layouts.contains_key("phone") {
            return Err("a `phone` layout is required (others fall back to it)".into());
        }
        for (form, l) in &self.layouts {
            l.validate().map_err(|e| format!("{form} layout: {e}"))?;
        }
        self.integrations.sound.validate()?;
        let mut ids = std::collections::HashSet::new();
        for m in &self.modes {
            if m.id.trim().is_empty() || !ids.insert(&m.id) {
                return Err(format!("mode “{}” needs its own id", m.name));
            }
            // A mode switching modes could go round forever.
            if m.on.iter().chain(&m.off).any(switches_mode) {
                return Err(format!("mode “{}” can't switch another mode", m.name));
            }
        }
        for r in &self.rules {
            for c in &r.conditions {
                if let Check::Time { from, to, .. } = &c.check
                    && (hhmm(from).is_none() || hhmm(to).is_none())
                {
                    return Err(format!("automation “{}”: times look like 09:00", r.name));
                }
            }
        }
        Ok(())
    }

    /// The layout a device of `form` uses.
    pub fn layout_for(&self, form: &str) -> (&str, &LayoutCfg) {
        match self.layouts.get_key_value(form) {
            Some((k, l)) => (k.as_str(), l),
            None => ("phone", &self.layouts["phone"]),
        }
    }

    pub fn tile(&self, form: &str, id: &str) -> Option<&TileCfg> {
        self.layout_for(form).1.tiles().find(|t| t.id == id)
    }

    /// Every tile of every layout (for state computation).
    pub fn tiles(&self) -> impl Iterator<Item = &TileCfg> {
        self.layouts.values().flat_map(|l| l.tiles())
    }

    /// (sub-page, parent) pairs of a device's layout.
    pub fn page_parents(&self, form: &str) -> Vec<(String, String)> {
        let (_, l) = self.layout_for(form);
        l.pages.iter().filter_map(|p| Some((p.id.clone(), p.parent.clone()?))).collect()
    }

    /// What a device gets: its layout, without actions.
    pub fn layout(&self, form: &str) -> Layout {
        let (key, l) = self.layout_for(form);
        Layout {
            form: key.to_string(),
            cols: l.cols,
            rows: l.rows,
            pages: l
                .pages
                .iter()
                .map(|p| Page {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    apps: p.apps.clone(),
                    tiles: p
                        .tiles
                        .iter()
                        .map(|t| Tile {
                            id: t.id.clone(),
                            x: t.x,
                            y: t.y,
                            w: t.w,
                            h: t.h,
                            label: t.label.clone(),
                            icon: t.icon.clone(),
                            kind: t.wire_kind(),
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    /// Gives every panel part its id, `<panel id>/<n>`, whatever it was
    /// saved or copied with (added from the catalog, duplicated, undone).
    pub fn number_parts(&mut self) {
        for l in self.layouts.values_mut() {
            for p in &mut l.pages {
                for t in &mut p.tiles {
                    let id = t.id.clone();
                    for (n, part) in t.parts.iter_mut().enumerate() {
                        part.id = format!("{id}/{n}");
                        part.parts.clear(); // one level only
                    }
                }
            }
        }
    }

    pub(crate) fn starter() -> Self {
        serde_json::from_str(include_str!("starter-config.json")).expect("starter config is valid")
    }
}

impl LayoutCfg {
    /// Every tile, and every panel's parts after their panel.
    pub fn tiles(&self) -> impl Iterator<Item = &TileCfg> {
        self.pages.iter().flat_map(|p| &p.tiles).flat_map(|t| std::iter::once(t).chain(&t.parts))
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.cols == 0 || self.rows == 0 || self.cols > 24 || self.rows > 24 {
            return Err(format!("grid {}x{} out of range", self.cols, self.rows));
        }
        let mut ids = std::collections::HashSet::new();
        let mut page_ids = std::collections::HashSet::new();
        for p in &self.pages {
            if !page_ids.insert(&p.id) {
                return Err(format!("duplicate page id `{}`", p.id));
            }
            let mut used = vec![false; self.cols as usize * self.rows as usize];
            for t in &p.tiles {
                if !ids.insert(&t.id) {
                    return Err(format!("duplicate tile id `{}`", t.id));
                }
                if t.w == 0 || t.h == 0 || t.x + t.w > self.cols || t.y + t.h > self.rows {
                    return Err(format!(
                        "tile `{}` is outside the {}x{} grid",
                        t.id, self.cols, self.rows
                    ));
                }
                for y in t.y..t.y + t.h {
                    for x in t.x..t.x + t.w {
                        let cell = &mut used[y as usize * self.cols as usize + x as usize];
                        if *cell {
                            return Err(format!(
                                "tile `{}` overlaps another tile on page `{}`",
                                t.id, p.name
                            ));
                        }
                        *cell = true;
                    }
                }
                for a in [&t.on_press, &t.on_release, &t.off_press]
                    .into_iter()
                    .flatten()
                {
                    validate_action(a).map_err(|e| format!("tile `{}`: {e}", t.id))?;
                }
            }
        }
        Ok(())
    }

    /// First free top-left position for a `w`x`h` tile on `page`.
    pub fn free_spot(&self, page: &PageCfg, w: u8, h: u8) -> Option<(u8, u8)> {
        let fits = |x: u8, y: u8| {
            page.tiles
                .iter()
                .all(|t| x + w <= t.x || t.x + t.w <= x || y + h <= t.y || t.y + t.h <= y)
        };
        for y in 0..=self.rows.checked_sub(h)? {
            for x in 0..=self.cols.checked_sub(w)? {
                if fits(x, y) {
                    return Some((x, y));
                }
            }
        }
        None
    }
}

/// "HH:MM" as minutes since midnight.
pub fn hhmm(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m) = (h.trim().parse::<u32>().ok()?, m.trim().parse::<u32>().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

fn switches_mode(a: &Action) -> bool {
    match a {
        Action::Mode { .. } => true,
        Action::Multi { actions } => actions.iter().any(switches_mode),
        _ => false,
    }
}

fn validate_action(a: &Action) -> Result<(), String> {
    match a {
        Action::Hotkey { keys } => keys.parse::<mira_platform::keys::Combo>().map(|_| ()),
        Action::Multi { actions } => actions.iter().try_for_each(validate_action),
        _ => Ok(()),
    }
}

/// Copies `path` into `backups/config-<time>.json` next to it, keeping 30.
fn backup(path: &Path) -> anyhow::Result<()> {
    let dir = path.parent().unwrap_or(Path::new(".")).join("backups");
    std::fs::create_dir_all(&dir)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S%.3f");
    write_private(&dir.join(format!("config-{stamp}.json")), &std::fs::read(path)?)?;
    for p in outdated(&backups(path)) {
        let _ = std::fs::remove_file(p);
    }
    Ok(())
}

/// Mira's own backups of the config at `path`, newest first. (Copies put
/// there by hand, `config-before-….json`, are the user's: never touched.)
pub fn backups(path: &Path) -> Vec<PathBuf> {
    let dir = path.parent().unwrap_or(Path::new(".")).join("backups");
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().strip_prefix("config-").is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()) && r.ends_with(".json"))))
        .collect();
    all.sort();
    all.reverse();
    all
}

/// Which of these (newest first) to drop: beyond the last 30, one per day
/// stays for the 14 days before them. An evening of small edits must not
/// push out last week's version.
fn outdated(all: &[PathBuf]) -> Vec<PathBuf> {
    let day = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().chars().skip("config-".len()).take(8).collect::<String>());
    let mut days: Vec<_> = all.iter().take(30).filter_map(day).collect();
    days.dedup();
    let recent = days.len();
    all.iter()
        .skip(30)
        .filter(|p| match day(p) {
            Some(d) if !days.contains(&d) && days.len() < recent + 14 => {
                days.push(d);
                false
            }
            _ => true,
        })
        .cloned()
        .collect()
}

/// Writes a file only this user can read (0600 on Unix): the config holds
/// tokens and passwords (Home Assistant, Spotify, webhook secrets). On
/// Windows the file inherits the profile folder's ACL (this user, SYSTEM,
/// Administrators). An existing file keeps its inode but loses other
/// users' access.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    std::io::Write::write_all(&mut f, bytes)?;
    // On disk before anyone renames it over a good file.
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_config_falls_back_to_a_backup() {
        let dir = std::env::temp_dir().join(format!("mira-cfg-damaged-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("config.json");
        let mut c = Config::starter();
        c.integrations.world_cities = vec!["Asia/Kolkata".into()];
        c.save(&path).unwrap();
        c.save(&path).unwrap(); // the first one is now a backup
        std::fs::write(&path, "{ half a fi").unwrap();
        let got = Config::load_or_init(&path).unwrap();
        assert_eq!(got.integrations.world_cities, ["Asia/Kolkata"]);
        assert!(Config::load(&path).is_ok(), "repaired on disk too");
        let kept = std::fs::read_dir(&dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains("damaged"));
        assert!(kept, "the damaged file is kept");
        // Nothing to fall back to: still an error, not a silent reset.
        let _ = std::fs::remove_dir_all(dir.join("backups"));
        std::fs::write(&path, "nope").unwrap();
        assert!(Config::load_or_init(&path).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn backups_keep_one_a_day_beyond_the_recent_ones() {
        let mut all: Vec<PathBuf> = (0..40).map(|i| format!("/b/config-20261220-{:06}.000.json", 100 - i).into()).collect();
        for d in (1..=19).rev() {
            all.push(format!("/b/config-202612{d:02}-120000.000.json").into());
            all.push(format!("/b/config-202612{d:02}-110000.000.json").into());
        }
        let gone = outdated(&all);
        assert_eq!(all.len() - gone.len(), 30 + 14);
        assert!(!gone.contains(&PathBuf::from("/b/config-20261219-120000.000.json")));
        assert!(gone.contains(&PathBuf::from("/b/config-20261219-110000.000.json")));
    }

    #[test]
    fn revision_follows_the_content() {
        let a = Config::starter();
        let mut b = a.clone();
        assert_eq!(a.revision(), b.revision());
        b.auto_update = !b.auto_update;
        assert_ne!(a.revision(), b.revision());
    }

    #[test]
    fn panel_parts_are_numbered_and_found() {
        let mut c = Config::starter();
        let part = |label: &str| TileCfg {
            id: "whatever".into(),
            x: 0,
            y: 0,
            w: 1,
            h: 1,
            label: label.into(),
            icon: None,
            kind: TileKind::Toggle,
            bind: Some(format!("obs:{label}")),
            on_press: None,
            on_release: None,
            off_press: None,
            parts: vec![],
        };
        let form = c.layouts.keys().next().unwrap().clone();
        let pages = &mut c.layouts.get_mut(&form).unwrap().pages;
        let mut page = pages[0].clone();
        page.id = "apps".into();
        page.tiles.clear();
        page.tiles.push(TileCfg {
            id: "obs-panel".into(),
            kind: TileKind::Panel { parts: vec![] },
            parts: vec![part("rec"), part("live")],
            ..part("OBS")
        });
        pages.push(page);
        c.number_parts();
        c.validate().unwrap();
        assert_eq!(c.tile(&form, "obs-panel/1").map(|t| t.label.as_str()), Some("live"));
        // Lit like any tile (tile_states walks tiles()).
        assert!(c.tiles().any(|t| t.id == "obs-panel/0" && t.bind.as_deref() == Some("obs:rec")));
        // The phone gets the parts by id, without actions.
        let l = c.layout(&form);
        let t = l.pages.iter().flat_map(|p| &p.tiles).find(|t| t.id == "obs-panel").unwrap();
        let TileKind::Panel { parts } = &t.kind else { panic!("not a panel") };
        assert_eq!(parts.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["obs-panel/0", "obs-panel/1"]);
    }

    #[cfg(unix)]
    #[test]
    fn config_and_backups_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("mira-cfg-perm-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("config.json");
        std::fs::write(&path, "{}").unwrap(); // an old, world-readable one
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        Config::starter().save(&path).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        for b in std::fs::read_dir(d.join("backups")).unwrap().flatten() {
            assert_eq!(mode(&b.path()), 0o600);
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A 1.11–1.12 config with the old PC offline switch on still loads,
    /// the switch is ignored (the PC always has the internet), and the next
    /// save drops it.
    #[test]
    fn old_offline_key_is_ignored_and_dropped() {
        let d = std::env::temp_dir().join(format!("mira-cfg-offline-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("config.json");
        let mut v = serde_json::to_value(Config::starter()).unwrap();
        v["offline"] = serde_json::Value::Bool(true);
        std::fs::write(&path, v.to_string()).unwrap();
        let c = Config::load_or_init(&path).unwrap();
        c.save(&path).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("\"offline\""));
        let _ = std::fs::remove_dir_all(d);
    }

    /// A config saved by a Windows tool that writes a UTF-8 BOM still loads.
    #[test]
    fn loads_with_a_bom() {
        let d = std::env::temp_dir().join(format!("mira-cfg-bom-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("config.json");
        let text = serde_json::to_string(&Config::starter()).unwrap();
        std::fs::write(&path, format!("\u{feff}{text}")).unwrap();
        Config::load_or_init(&path).unwrap();
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn starter_is_valid() {
        let c = Config::starter();
        c.validate().unwrap();
        assert!(!c.layout("phone").pages.is_empty());
        assert_eq!(c.layout("tablet").form, "phone"); // falls back
    }

    #[test]
    fn rejects_bad_hotkey_bounds_and_overlap() {
        let mut c = Config::starter();
        let l = c.layouts.get_mut("phone").unwrap();
        l.pages[0].tiles[0].on_press = Some(Action::Hotkey {
            keys: "ctrl+bogus".into(),
        });
        assert!(c.validate().is_err());

        let mut c = Config::starter();
        c.layouts.get_mut("phone").unwrap().pages[0].tiles[0].x = 200;
        assert!(c.validate().is_err());

        let mut c = Config::starter();
        // A page with several tiles (the first page is the one-tile Glance).
        let p = c
            .layouts
            .get_mut("phone")
            .unwrap()
            .pages
            .iter_mut()
            .find(|p| p.id == "home")
            .unwrap();
        let (x, y) = (p.tiles[0].x, p.tiles[0].y);
        p.tiles[1].x = x;
        p.tiles[1].y = y;
        assert!(c.validate().unwrap_err().contains("overlaps"));
    }

    #[test]
    fn adds_widget_home_once() {
        let mut c = Config::starter();
        assert!(!c.add_widget_home(), "the starter already has it");
        c.layouts.get_mut("phone").unwrap().pages.retain(|p| p.id != "home");
        assert!(c.add_widget_home());
        assert_eq!(c.layouts["phone"].pages[0].id, "home");
        assert!(c.validate().is_ok());
        assert!(!c.add_widget_home());
    }

    #[test]
    fn migrates_v1() {
        let dir = std::env::temp_dir().join(format!("mira-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{"cols":5,"rows":3,"pages":[{"id":"p","name":"P","tiles":[{"id":"a","x":0,"y":0,"kind":"Button"}]}]}"#,
        )
        .unwrap();
        let c = Config::load_or_init(&path).unwrap();
        assert_eq!(c.layouts["phone"].cols, 5);
        assert!(path.with_extension("v1.json").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn free_spot_skips_used_cells() {
        let l = LayoutCfg {
            cols: 2,
            rows: 1,
            pages: vec![PageCfg {
                id: "p".into(),
                name: "P".into(),
                apps: vec![],
                tiles: vec![
                    serde_json::from_str(r#"{"id":"a","x":0,"y":0,"kind":"Button"}"#).unwrap(),
                ],
                parent: None,
            }],
        };
        assert_eq!(l.free_spot(&l.pages[0], 1, 1), Some((1, 0)));
        assert_eq!(l.free_spot(&l.pages[0], 2, 1), None);
    }
}
