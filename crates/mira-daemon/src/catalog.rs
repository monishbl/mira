//! Ready-made controls for the phone's "add control" gallery. Each entry is
//! a tile template including its action; adding one copies it into the
//! layout under a fresh id. Custom actions are set up in the admin panel.

use crate::config::{Action, DiscordAct, MeetingCmd, TileCfg};
use mira_proto::{CatalogEntry, MediaCmd, TileKind};
use std::sync::{Arc, Mutex};

pub struct Item {
    pub id: String,
    pub name: String,
    pub category: String,
    pub w: u8,
    pub h: u8,
    pub tile: TileCfg,
}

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

fn button(label: &str, icon: &str, action: Action) -> TileCfg {
    TileCfg {
        on_press: Some(action),
        ..tile(label, Some(icon), TileKind::Button)
    }
}

fn hotkey(keys: &str) -> Action {
    Action::Hotkey { keys: keys.into() }
}

/// A shortcut that uses Ctrl elsewhere and Cmd on a Mac ("ctrl+c" → "cmd+c").
fn cmd_hotkey(keys: &str) -> Action {
    match keys.strip_prefix("ctrl+") {
        Some(rest) if cfg!(target_os = "macos") => hotkey(&format!("cmd+{rest}")),
        _ => hotkey(keys),
    }
}

/// A meeting button for whichever meeting is on.
fn meeting(cmd: MeetingCmd) -> Action {
    Action::Meeting { cmd, app: None }
}

fn media(cmd: MediaCmd) -> Action {
    Action::Media { cmd }
}

/// Built-in controls (plugins add theirs in [`with_plugins`]).
pub fn items() -> Vec<Item> {
    let mute = |t: &str| Action::Mute {
        target: t.into(),
        mute: None,
    };
    let item = |id: &str, name: &str, category: &str, w, h, tile| Item {
        id: id.into(),
        name: name.into(),
        category: category.into(),
        w,
        h,
        tile,
    };
    vec![
        // Media
        item(
            "now_playing",
            "Now Playing",
            "Media",
            4,
            4,
            tile("", None, TileKind::NowPlaying),
        ),
        item(
            "play_pause",
            "Play / Pause",
            "Media",
            1,
            1,
            button("Play/Pause", "play_pause", media(MediaCmd::PlayPause)),
        ),
        item(
            "next",
            "Next track",
            "Media",
            1,
            1,
            button("Next", "skip_next", media(MediaCmd::Next)),
        ),
        item(
            "previous",
            "Previous track",
            "Media",
            1,
            1,
            button("Previous", "skip_previous", media(MediaCmd::Previous)),
        ),
        // Audio
        item(
            "microphone",
            "Microphone",
            "Audio",
            1,
            2,
            TileCfg {
                bind: Some("mute:in:default".into()),
                on_press: Some(mute("in:default")),
                ..tile("Mic", Some("mic_off"), TileKind::Toggle)
            },
        ),
        item(
            "speaker",
            "Speaker",
            "Audio",
            1,
            2,
            TileCfg {
                bind: Some("mute:out:default".into()),
                on_press: Some(mute("out:default")),
                ..tile("Speakers", Some("volume_off"), TileKind::Toggle)
            },
        ),
        item(
            "mixer",
            "Mixer",
            "Audio",
            4,
            4,
            tile("Mixer", None, TileKind::Mixer),
        ),
        // Speakers and microphones (crate::audiodev): small = what's on now,
        // tap to switch; bigger = both lists.
        item(
            "feed:audio:devices:4x4",
            "Speakers & mics",
            "Audio",
            4,
            4,
            tile("Audio devices", None, TileKind::Feed { feed: crate::audiodev::FEED.into() }),
        ),
        item(
            "feed:audio:devices:4x2",
            "Speakers & mics (wide)",
            "Audio",
            4,
            2,
            tile("Audio devices", None, TileKind::Feed { feed: crate::audiodev::FEED.into() }),
        ),
        item(
            "feed:audio:devices:2x2",
            "Output & input (small)",
            "Audio",
            2,
            2,
            tile("Audio devices", None, TileKind::Feed { feed: crate::audiodev::FEED.into() }),
        ),
        item(
            "feed:audio:devices:2x1",
            "Output & input (pebble)",
            "Audio",
            2,
            1,
            tile("Audio devices", None, TileKind::Feed { feed: crate::audiodev::FEED.into() }),
        ),
        // System
        item(
            "clock",
            "Clock",
            "System",
            4,
            2,
            tile("", None, TileKind::Clock),
        ),
        item(
            "weather",
            "Weather",
            "System",
            4,
            2,
            tile("Weather", None, TileKind::Weather),
        ),
        item(
            "notifications",
            "PC notifications",
            "System",
            4,
            2,
            tile("Notifications", None, TileKind::Notifications),
        ),
        item(
            "ai_sessions",
            "AI sessions",
            "AI",
            8,
            4,
            tile("AI sessions", None, TileKind::AiSessions),
        ),
        item(
            "glance",
            "Glance (everything at once)",
            "System",
            8,
            4,
            tile("Glance", None, TileKind::Glance),
        ),
        item(
            "ai_usage",
            "AI usage & limits",
            "AI",
            3,
            4,
            tile("AI usage", None, TileKind::AiUsage),
        ),
        item(
            "cpu",
            "CPU",
            "System",
            2,
            2,
            tile(
                "CPU",
                None,
                TileKind::Stat {
                    metric: "cpu".into(),
                },
            ),
        ),
        item(
            "memory",
            "Memory",
            "System",
            2,
            1,
            tile(
                "Memory",
                None,
                TileKind::Stat {
                    metric: "mem".into(),
                },
            ),
        ),
        item(
            "network",
            "Network",
            "System",
            2,
            1,
            tile(
                "Network",
                None,
                TileKind::Stat {
                    metric: "net".into(),
                },
            ),
        ),
        item(
            "cpu_temp",
            "CPU temperature",
            "System",
            2,
            2,
            tile(
                "CPU temperature",
                None,
                TileKind::Stat {
                    metric: "cpu_temp".into(),
                },
            ),
        ),
        item(
            "cores",
            "CPU cores",
            "System",
            4,
            2,
            tile(
                "CPU cores",
                None,
                TileKind::Stat {
                    metric: "cores".into(),
                },
            ),
        ),
        item(
            "gpu",
            "GPU",
            "System",
            2,
            2,
            tile(
                "GPU",
                None,
                TileKind::Stat {
                    metric: "gpu".into(),
                },
            ),
        ),
        item(
            "fans",
            "Fans",
            "System",
            2,
            2,
            tile(
                "Fans",
                None,
                TileKind::Stat {
                    metric: "fans".into(),
                },
            ),
        ),
        item(
            "battery",
            "Battery",
            "System",
            2,
            1,
            tile(
                "Battery",
                None,
                TileKind::Stat {
                    metric: "battery".into(),
                },
            ),
        ),
        item(
            "temps",
            "All temperatures",
            "System",
            4,
            2,
            tile(
                "All temperatures",
                None,
                TileKind::Stat {
                    metric: "temps".into(),
                },
            ),
        ),
        item(
            "weather_sky",
            "Sky",
            "Info",
            2,
            2,
            tile("Sky", None, TileKind::WeatherView { view: "sky".into() }),
        ),
        item(
            "weather_sun",
            "Sunrise & sunset",
            "Info",
            2,
            2,
            tile("Sunrise & sunset", None, TileKind::WeatherView { view: "sun".into() }),
        ),
        item(
            "weather_hourly",
            "Hourly forecast",
            "Info",
            4,
            2,
            tile("Hourly forecast", None, TileKind::WeatherView { view: "hourly".into() }),
        ),
        item(
            "weather_week",
            "Week forecast",
            "Info",
            4,
            2,
            tile("Week forecast", None, TileKind::WeatherView { view: "week".into() }),
        ),
        item(
            "weather_text",
            "Weather in words",
            "Info",
            2,
            2,
            tile("Weather in words", None, TileKind::WeatherView { view: "text".into() }),
        ),
        item(
            "music_vinyl",
            "Vinyl",
            "Media",
            2,
            2,
            tile("Vinyl", None, TileKind::MusicView { view: "vinyl".into() }),
        ),
        item(
            "music_viz",
            "Visualizer",
            "Media",
            4,
            2,
            tile("Visualizer", None, TileKind::MusicView { view: "visualizer".into() }),
        ),
        item(
            "music_lyrics",
            "Lyrics",
            "Media",
            4,
            2,
            tile("Lyrics", None, TileKind::MusicView { view: "lyrics".into() }),
        ),
        item(
            "music_upnext",
            "Up next",
            "Media",
            2,
            4,
            tile("Up next", None, TileKind::MusicView { view: "upnext".into() }),
        ),
        // Input
        item(
            "touchpad",
            "Touchpad & keyboard",
            "Input",
            1,
            1,
            tile("Touchpad", Some("touchpad"), TileKind::Touchpad),
        ),
        item(
            "copy",
            "Copy",
            "Input",
            1,
            1,
            button("Copy", "copy", cmd_hotkey("ctrl+c")),
        ),
        // Discord's own default keybinds (change them in the action builder
        // if you set global keybinds in Discord). Named "(keybind)" so they
        // are not confused with the live discord:mute/deafen toggles below;
        // the ids stay as they are because saved layouts reference them.
        item(
            "discord_mute",
            "Discord mute (keybind)",
            "Discord",
            1,
            1,
            button("Discord mute", "mic_off", cmd_hotkey("ctrl+shift+m")),
        ),
        item(
            "discord_deafen",
            "Discord deafen (keybind)",
            "Discord",
            1,
            1,
            button("Discord deafen", "headphones", cmd_hotkey("ctrl+shift+d")),
        ),
        item(
            "paste",
            "Paste",
            "Input",
            1,
            1,
            button("Paste", "paste", cmd_hotkey("ctrl+v")),
        ),
        item(
            "undo",
            "Undo",
            "Input",
            1,
            1,
            button("Undo", "undo", cmd_hotkey("ctrl+z")),
        ),
        item(
            "screenshot",
            "Screenshot",
            "Input",
            1,
            1,
            button("Screenshot", "screenshot", hotkey(if cfg!(target_os = "macos") { "cmd+shift+3" } else { "printscreen" })),
        ),
        // Time (run on the phone)
        item(
            "timer",
            "Timer",
            "Time",
            2,
            2,
            tile("Timer", None, TileKind::Timer),
        ),
        item(
            "pomodoro",
            "Pomodoro",
            "Time",
            2,
            2,
            tile("Focus", None, TileKind::Pomodoro),
        ),
        item(
            "stopwatch",
            "Stopwatch",
            "Time",
            2,
            1,
            tile("Stopwatch", None, TileKind::Stopwatch),
        ),
        // Phone media (handled on the phone; the PC side appears on demand)
        item(
            "phone_mic",
            "Phone as microphone",
            "Phone media",
            1,
            1,
            tile("Phone mic", Some("mic"), TileKind::PhoneMic),
        ),
        item(
            "phone_camera",
            "Phone as webcam",
            "Phone media",
            1,
            1,
            tile("Phone camera", Some("videocam"), TileKind::PhoneCamera),
        ),
        item(
            "pc_audio_here",
            "PC audio on phone",
            "Phone media",
            1,
            1,
            tile("PC audio here", Some("headphones"), TileKind::PcAudioHere),
        ),
        item(
            "controls",
            "Quick toggles",
            "Phone media",
            2,
            2,
            tile("Quick toggles", Some("toggle_on"), TileKind::Controls),
        ),
        // Discord: live state over RPC; Vesktop / keybinds otherwise.
        item(
            "discord:mute",
            "Discord mute",
            "Discord",
            1,
            1,
            TileCfg {
                bind: Some("discord:mute".into()),
                on_press: Some(Action::Discord { cmd: DiscordAct::Mute }),
                // Not "mic_off": the phone draws mic-icon toggles as the PC microphone.
                ..tile("Mute", Some("discord_mute"), TileKind::Toggle)
            },
        ),
        item(
            "discord:deafen",
            "Discord deafen",
            "Discord",
            1,
            1,
            TileCfg {
                bind: Some("discord:deaf".into()),
                on_press: Some(Action::Discord { cmd: DiscordAct::Deafen }),
                ..tile("Deafen", Some("headset_off"), TileKind::Toggle)
            },
        ),
        item(
            "discord:ptt",
            "Discord push to talk (hold)",
            "Discord",
            1,
            1,
            TileCfg {
                on_press: Some(Action::Discord { cmd: DiscordAct::PttDown }),
                on_release: Some(Action::Discord { cmd: DiscordAct::PttUp }),
                ..tile("Talk", Some("mic"), TileKind::Button)
            },
        ),
        item(
            "discord:leave",
            "Discord leave call",
            "Discord",
            1,
            1,
            button("Leave", "call_end", Action::Discord { cmd: DiscordAct::Leave }),
        ),
        item(
            "feed:discord:4x3",
            "Discord voice",
            "Discord",
            4,
            3,
            tile("Discord voice", None, TileKind::Feed { feed: "discord".into() }),
        ),
        // Meetings: the app's own shortcuts, sent to the meeting window.
        item(
            "meeting:status",
            "In a meeting",
            "Meetings",
            2,
            1,
            TileCfg {
                bind: Some("meeting".into()),
                ..tile("Meeting", Some("groups"), TileKind::Display)
            },
        ),
        item(
            "meeting:mute",
            "Meeting mute",
            "Meetings",
            1,
            1,
            button("Mute", "mic_off", meeting(MeetingCmd::Mute)),
        ),
        item(
            "meeting:camera",
            "Meeting camera",
            "Meetings",
            1,
            1,
            button("Camera", "videocam_off", meeting(MeetingCmd::Camera)),
        ),
        item(
            "meeting:hand",
            "Raise hand",
            "Meetings",
            1,
            1,
            button("Hand", "pan_tool", meeting(MeetingCmd::Hand)),
        ),
        item(
            "meeting:leave",
            "Leave meeting",
            "Meetings",
            1,
            1,
            button("Leave", "call_end", meeting(MeetingCmd::Leave)),
        ),
        // Custom
        item(
            "custom",
            "Custom button",
            "Custom",
            1,
            1,
            tile("Custom", Some("bolt"), TileKind::Button),
        ),
        item(
            "display",
            "Display (webhook value)",
            "Custom",
            2,
            1,
            TileCfg {
                bind: Some("hook:status".into()),
                ..tile("Status", None, TileKind::Display)
            },
        ),
        // Smart Stack: swipes between widgets and turns to the one that
        // matters (AI question > meeting > failing CI > music).
        item(
            "smart_stack",
            "Smart Stack",
            "System",
            4,
            4,
            tile(
                "Smart Stack",
                None,
                TileKind::Stack {
                    items: vec![
                        TileKind::NowPlaying,
                        TileKind::Feed { feed: "meeting".into() },
                        TileKind::AiSessions,
                        TileKind::Feed { feed: "github".into() },
                        TileKind::Clock,
                    ],
                },
            ),
        ),
        // Apps and gear (see apps.rs).
        item(
            "peripherals",
            "Batteries (mouse, keyboard, headset)",
            "System",
            4,
            2,
            tile("Batteries", None, TileKind::Feed { feed: "peripherals".into() }),
        ),
        item(
            "meeting:card",
            "Meeting (status and buttons)",
            "Meetings",
            4,
            2,
            tile("Meeting", None, TileKind::Feed { feed: "meeting".into() }),
        ),
        item(
            "ets2",
            "Truck telemetry (ETS2 / ATS)",
            "Games",
            4,
            4,
            tile("Truck", None, TileKind::Feed { feed: "ets2".into() }),
        ),
        item(
            "minecraft",
            "Minecraft server",
            "Games",
            4,
            3,
            tile("Minecraft", None, TileKind::Feed { feed: "minecraft".into() }),
        ),
    ]
}

/// Everything the gallery offers right now: built-ins, checklists,
/// plugin controls, OBS scenes/outputs/inputs, Home Assistant entities.
pub fn all(hub: &crate::hub::Hub) -> Vec<Item> {
    let notes = hub.config.borrow().notes.clone();
    let mut v = with_extras(&hub.plugins(), &notes);
    v.extend(crate::sound::catalog_items(&hub.config.borrow().integrations.sound));
    // List feeds for the integrations that are set up.
    {
        let cfg = hub.config.borrow();
        let i = &cfg.integrations;
        let mut feeds: Vec<(&str, &str, &str, u8, u8)> = Vec::new();
        if !i.calendars.is_empty() || !i.everyday.accounts.is_empty() {
            feeds.push(("calendar", "Calendar", "Info", 4, 4));
            feeds.push(("calendar", "Calendar (wide)", "Info", 8, 2));
        }
        feeds.push(("inbox", "Needs you", "Info", 4, 4));
        // Once an agent has reported here.
        if hub.feeds.borrow().get("agents").is_some_and(|f| !f.items.is_empty()) {
            feeds.push(("agents", "Coding agents", "AI", 4, 2));
        }
        if cfg!(any(target_os = "linux", windows)) {
            feeds.push((crate::quick::WIFI, "Wi-Fi", "System", 4, 4));
            feeds.push((crate::quick::BLUETOOTH, "Bluetooth", "System", 4, 3));
        }
        feeds.push((crate::quick::BUSY, "Busiest apps", "System", 4, 4));
        feeds.extend(crate::everyday::offered(i).map(|(id, name, group, h)| (id, name, group, 4, h)));
        if i.github.is_some() {
            feeds.push(("github", "GitHub PRs & checks", "Dev", 4, 4));
        }
        if i.music.is_some() {
            feeds.push(("queue", "Up next (play queue)", "Media", 4, 4));
        }
        if i.twitch.is_some() {
            feeds.push(("twitch", "Twitch channels", "Streams", 4, 2));
            feeds.push(("twitch:chat", "Twitch chat", "Streams", 4, 4));
        }
        if i.youtube.is_some() {
            feeds.push(("youtube", "YouTube", "Streams", 4, 4));
        }
        for (feed, name, cat, w, h) in feeds {
            v.push(Item {
                id: format!("feed:{feed}:{w}x{h}"),
                name: name.into(),
                category: cat.into(),
                w,
                h,
                tile: tile(name, None, TileKind::Feed { feed: feed.into() }),
            });
        }
    }
    v.extend(crate::dev::catalog(hub));
    let obs = hub.obs.state.borrow().clone();
    if obs.connected {
        let obs_btn = |id: String,
                       name: String,
                       icon: &str,
                       req: &str,
                       data: serde_json::Value,
                       bind: String| Item {
            id,
            name: name.clone(),
            category: "OBS".into(),
            w: 1,
            h: 1,
            tile: TileCfg {
                bind: Some(bind),
                on_press: Some(Action::Obs {
                    request: req.into(),
                    data,
                }),
                ..tile(&name, Some(icon), TileKind::Toggle)
            },
        };
        v.push(obs_btn(
            "obs:record".into(),
            "Record".into(),
            "videocam",
            "ToggleRecord",
            serde_json::Value::Null,
            "obs:recording".into(),
        ));
        v.push(obs_btn(
            "obs:stream".into(),
            "Go live".into(),
            "public",
            "ToggleStream",
            serde_json::Value::Null,
            "obs:streaming".into(),
        ));
        v.push(obs_btn(
            "obs:pause".into(),
            "Pause recording".into(),
            "pause",
            "ToggleRecordPause",
            serde_json::Value::Null,
            "obs:paused".into(),
        ));
        v.push(obs_btn(
            "obs:virtualcam".into(),
            "Virtual camera".into(),
            "videocam",
            "ToggleVirtualCam",
            serde_json::Value::Null,
            "obs:virtualcam".into(),
        ));
        for (feed, name, w, h) in [
            ("obs:scenes", "Scene switcher", 4, 3),
            ("obs:inputs", "OBS audio inputs", 4, 3),
            ("obs:sources", "OBS sources (show / hide)", 4, 3),
            ("obs:stats", "Stream health", 4, 3),
        ] {
            v.push(Item {
                id: format!("feed:{feed}:{w}x{h}"),
                name: name.into(),
                category: "OBS".into(),
                w,
                h,
                tile: tile(name, None, TileKind::Feed { feed: feed.into() }),
            });
        }
        for (src, ..) in &obs.sources {
            v.push(obs_btn(
                format!("obs:source:{src}"),
                format!("Show {src}"),
                "visibility",
                crate::integrations::TOGGLE_SOURCE,
                serde_json::json!({ "sourceName": src }),
                format!("obs:source:{src}"),
            ));
        }
        for s in &obs.scenes {
            v.push(obs_btn(
                format!("obs:scene:{s}"),
                s.clone(),
                "home",
                "SetCurrentProgramScene",
                serde_json::json!({ "sceneName": s }),
                format!("obs:scene:{s}"),
            ));
        }
        if obs.replay.is_some() {
            v.push(obs_btn("obs:replay".into(), "Replay buffer".into(), "undo", "ToggleReplayBuffer", serde_json::Value::Null, "obs:replay".into()));
            v.push(obs_btn("obs:save-replay".into(), "Save replay".into(), "bolt", "SaveReplayBuffer", serde_json::Value::Null, "obs:replay".into()));
        }
        for t in &obs.transitions {
            v.push(obs_btn(
                format!("obs:transition:{t}"),
                format!("Transition: {t}"),
                "desk_next",
                "SetCurrentSceneTransition",
                serde_json::json!({ "transitionName": t }),
                format!("obs:transition:{t}"),
            ));
        }
        for i in obs.volumes.keys() {
            v.push(Item {
                id: format!("obs:volume:{i}"),
                name: format!("{i} volume in OBS"),
                category: "OBS".into(),
                w: 2,
                h: 1,
                tile: TileCfg { bind: Some(format!("obs:volume:{i}")), ..tile(i, Some("volume_up"), TileKind::Slider) },
            });
        }
        for i in obs.inputs.keys() {
            v.push(obs_btn(
                format!("obs:mute:{i}"),
                format!("Mute {i}"),
                // Not "mic_off": that draws as the PC microphone on the phone.
                "obs_mute",
                "ToggleInputMute",
                serde_json::json!({ "inputName": i }),
                format!("obs:mute:{i}"),
            ));
        }
    }
    v.extend(crate::desktop::catalog_items(hub));
    for st in &hub.config.borrow().integrations.radio {
        v.push(Item {
            id: format!("radio:{}", st.name),
            name: st.name.clone(),
            category: "Radio".into(),
            w: 2,
            h: 1,
            tile: TileCfg {
                bind: Some(format!("radio:{}", st.name)),
                on_press: Some(Action::Radio {
                    station: Some(st.name.clone()),
                }),
                ..tile(&st.name, Some("music"), TileKind::Toggle)
            },
        });
    }
    for m in &hub.config.borrow().modes {
        v.push(Item {
            id: format!("mode:{}", m.id),
            name: m.name.clone(),
            category: "Power & focus".into(),
            w: 1,
            h: 1,
            tile: TileCfg {
                bind: Some(format!("mode:{}", m.id)),
                on_press: Some(Action::Mode { mode: m.id.clone(), op: String::new() }),
                ..tile(&m.name, Some(m.icon.as_deref().unwrap_or("bolt")), TileKind::Toggle)
            },
        });
    }
    // Phones get this list: a home with thousands of sensors is cut.
    let mut readings = 0;
    for (id, e) in hub.ha.entities.borrow().iter() {
        let domain = id.split('.').next().unwrap_or_default();
        let (service, toggle) = match domain {
            "light" | "switch" | "fan" | "input_boolean" | "cover" | "media_player" | "climate" => {
                (format!("{domain}.toggle"), true)
            }
            "automation" | "humidifier" | "siren" => (format!("{domain}.toggle"), true),
            "scene" | "script" => (format!("{domain}.turn_on"), false),
            "button" | "input_button" => (format!("{domain}.press"), false),
            _ => {
                if e.readable(id) && readings < 200 {
                    readings += 1;
                    v.push(Item {
                        id: format!("ha:{id}"),
                        name: e.name.clone(),
                        category: "Home Assistant".into(),
                        w: 2,
                        h: 1,
                        tile: TileCfg { bind: Some(format!("ha:{id}")), ..tile(&e.name, Some("home"), TileKind::Display) },
                    });
                }
                if matches!(domain, "number" | "input_number") {
                    v.push(ha_slider(id, e));
                }
                continue;
            }
        };
        if e.level.is_some() {
            v.push(ha_slider(id, e));
        }
        let icon = match domain {
            "light" => "light",
            "scene" | "script" => "bolt",
            "media_player" => "music",
            _ => "power",
        };
        v.push(Item {
            id: format!("ha:{id}"),
            name: e.name.clone(),
            category: "Home Assistant".into(),
            w: 1,
            h: 1,
            tile: TileCfg {
                bind: toggle.then(|| format!("ha:{id}")),
                on_press: Some(Action::HomeAssistant {
                    service,
                    entity: Some(id.clone()),
                    data: serde_json::Value::Null,
                }),
                ..tile(
                    &e.name,
                    Some(icon),
                    if toggle {
                        TileKind::Toggle
                    } else {
                        TileKind::Button
                    },
                )
            },
        });
    }
    let panels = app_panels(&v);
    v.extend(panels);
    v
}

/// A slider for a Home Assistant light, cover, volume, thermostat…
fn ha_slider(id: &str, e: &crate::ha::HaEntity) -> Item {
    Item {
        id: format!("ha-level:{id}"),
        name: format!("{} level", e.name),
        category: "Home Assistant".into(),
        w: 2,
        h: 1,
        tile: TileCfg {
            bind: Some(format!("ha:{id}")),
            ..tile(&e.name, Some(if id.starts_with("light.") { "light" } else { "home" }), TileKind::Slider)
        },
    }
}

/// Built-ins, plugin controls and one entry per checklist.
pub fn with_extras(host: &crate::plugins::PluginHost, notes: &[mira_proto::Note]) -> Vec<Item> {
    let mut v = items();
    for n in notes {
        v.push(Item {
            id: format!("note:{}", n.id),
            name: format!("Checklist: {}", n.title),
            category: "Notes".into(),
            w: 2,
            h: 3,
            tile: tile(&n.title, None, TileKind::Notes { note: n.id.clone() }),
        });
    }
    for p in host.all() {
        let m = &p.manifest;

        for w in &m.widgets {
            v.push(Item {
                id: format!("plugin:{}:{}", m.id, w.id),
                name: w.name.clone(),
                category: m.name.clone(),
                w: w.w,
                h: w.h,
                tile: tile(
                    &w.name,
                    None,
                    if w.kind == "list" {
                        TileKind::Feed { feed: crate::plugins::feed_id(&m.id, &w.id) }
                    } else {
                        TileKind::Plugin { plugin: m.id.clone(), widget: w.id.clone() }
                    },
                ),
            });
        }
        for a in &m.actions {
            v.push(Item {
                id: format!("plugin:{}:action:{}", m.id, a.id),
                name: a.name.clone(),
                category: m.name.clone(),
                w: 1,
                h: 1,
                tile: button(
                    &a.name,
                    a.icon.as_deref().unwrap_or("bolt"),
                    Action::Plugin {
                        plugin: m.id.clone(),
                        action: a.id.clone(),
                        args: serde_json::Value::Null,
                    },
                ),
            });
        }
    }
    v
}

/// What [unsupported] decides from: this PC's hardware and setup.
#[derive(Clone, Debug, Default)]
pub struct Can {
    pub sensors: mira_proto::Sensors,
    pub gpus: usize,
    /// Batteries and UPSes.
    pub power: usize,
    pub audio: bool,
    /// PipeWire / PulseAudio (not plain ALSA).
    pub pulse: bool,
    pub media: bool,
    pub lite: bool,
    /// UPower or OpenRazer (peripheral batteries).
    pub peripherals: bool,
}

impl Can {
    pub fn of(hub: &crate::hub::Hub) -> Self {
        let hw = hub.hardware.borrow();
        Self {
            sensors: hub.sensors.borrow().clone(),
            gpus: hw.gpus.len(),
            power: hw.power.len(),
            audio: hub.audio.is_some(),
            pulse: hub.audio.as_ref().is_some_and(|a| a.has_pulse()),
            media: hub.media.is_some(),
            lite: hw.lite,
            peripherals: mira_platform::peripherals::available(),
        }
    }

    /// Can a tile of this kind (and bind) work here?
    pub fn tile(&self, kind: &TileKind, bind: Option<&str>) -> bool {
        let s = &self.sensors;
        match kind {
            TileKind::Stat { metric } => match metric.as_str() {
                "cpu_temp" => s.temps.iter().any(|t| t.group == "cpu" || t.group == "core"),
                // A sleeping dGPU still counts: it wakes when used.
                "gpu" => s.gpu.is_some() || self.gpus > 0,
                "fans" => !s.fans.is_empty(),
                "battery" => s.battery.is_some() || self.power > 0,
                "temps" => !s.temps.is_empty(),
                _ => true,
            },
            // Brightness sliders are offered only for displays that were found.
            TileKind::Slider if bind.is_some_and(|b| ["brightness:", "ha:", "obs:volume:"].iter().any(|p| b.starts_with(p))) => true,
            TileKind::Mixer | TileKind::Slider => self.audio,
            // PipeWire / PulseAudio virtual devices and stream moves; Windows:
            // a virtual cable (the soundboard says when there's none) and
            // per-app outputs (WASAPI sessions).
            TileKind::Feed { feed } if feed == "soundboard" || feed == "audio:routes" => {
                (self.pulse && cfg!(target_os = "linux")) || (self.audio && cfg!(windows))
            }
            // Default device switching: PipeWire / PulseAudio, Windows and
            // CoreAudio (ALSA's default is fixed in its config).
            TileKind::Feed { feed } if feed == crate::audiodev::FEED => {
                self.audio && (cfg!(windows) || cfg!(target_os = "macos") || (cfg!(target_os = "linux") && self.pulse))
            }
            TileKind::NowPlaying => self.media,
            // Lite mode: no visualizer (live FFT) and no lyrics lookups.
            TileKind::MusicView { view } if view == "visualizer" => self.media && self.pulse && cfg!(target_os = "linux") && !self.lite,
            TileKind::MusicView { view } if view == "lyrics" => self.media && !self.lite,
            TileKind::MusicView { .. } => self.media,
            // UPower / OpenRazer are Linux-only.
            TileKind::Feed { feed } if feed == "peripherals" => cfg!(target_os = "linux") && self.peripherals,
            TileKind::Stack { items } => items.iter().any(|k| self.tile(k, None)),
            _ => true,
        }
    }
}

/// Gallery entries this PC can't show (no such sensor, no audio/media
/// control here, lite mode).
pub fn unsupported(hub: &crate::hub::Hub) -> Vec<String> {
    let can = Can::of(hub);
    built(hub).items.iter().filter(|i| !can.tile(&i.tile.kind, i.tile.bind.as_deref())).map(|i| i.id.clone()).collect()
}

/// The gallery for the current config, plugins, OBS and Home Assistant
/// state, built once and shared until one of those changes. Building it
/// (~100 tiles, then JSON) cost ~0.2 ms per `/api/catalog` call and per
/// phone on every config change, though it rarely differs.
pub struct Built {
    key: u64,
    pub items: Vec<Item>,
    /// What phones get. A new `Arc` means a different gallery.
    pub entries: Arc<Vec<CatalogEntry>>,
    /// The admin panel's `/api/catalog` answer, encoded once.
    pub admin_json: bytes::Bytes,
}

static CACHE: Mutex<Option<Arc<Built>>> = Mutex::new(None);

/// Categories of Mira's own widgets; every other category is an app or
/// integration (Discord, OBS, Home Assistant, a plugin…). The phone's
/// gallery splits on the same list (picker_gallery.dart `builtInCategories`).
pub const BUILT_IN: &[&str] = &[
    "Media", "Audio", "System", "Info", "Time", "Input", "Desktop", "Power & focus", "Tools", "Phone media", "Notes",
    "Custom",
];

/// Most parts a generated panel holds.
const PANEL_MAX: usize = 12;

/// One panel per app holding its buttons and toggles, so an app's controls
/// can go on the deck as one tile instead of one tile each. Only for apps
/// with two or more; a panel holds at most [PANEL_MAX], in catalog order.
pub fn app_panels(items: &[Item]) -> Vec<Item> {
    let mut by_app: Vec<(&str, Vec<&TileCfg>)> = Vec::new();
    for i in items {
        let single = matches!(i.tile.kind, TileKind::Button | TileKind::Toggle) && i.w * i.h <= 2;
        // Discord's keybind-only buttons: the live Mute / Deafen toggles
        // fall back to the same keys.
        if !single || BUILT_IN.contains(&i.category.as_str()) || matches!(i.id.as_str(), "discord_mute" | "discord_deafen") {
            continue;
        }
        match by_app.iter_mut().find(|(c, _)| *c == i.category) {
            Some((_, v)) => v.push(&i.tile),
            None => by_app.push((&i.category, vec![&i.tile])),
        }
    }
    by_app
        .into_iter()
        .filter(|(_, parts)| parts.len() >= 2)
        .map(|(app, parts)| {
            let id = format!("panel:{app}");
            let parts: Vec<TileCfg> = parts
                .into_iter()
                .take(PANEL_MAX)
                .enumerate()
                .map(|(n, p)| TileCfg { id: format!("{id}/{n}"), ..p.clone() })
                .collect();
            let (w, h) = panel_size(parts.len());
            Item {
                id,
                name: format!("{app} panel"),
                category: app.to_string(),
                w,
                h,
                tile: TileCfg { parts, ..tile(app, Some("dashboard"), TileKind::Panel { parts: vec![] }) },
            }
        })
        .collect()
}

/// A panel's natural size for [n] parts: room for each at a comfortable size.
fn panel_size(n: usize) -> (u8, u8) {
    match n {
        0..=2 => (2, 1),
        3..=4 => (2, 2),
        5..=6 => (3, 2),
        7..=8 => (4, 2),
        _ => (4, 3),
    }
}

/// The current gallery (see [`Built`]).
pub fn built(hub: &crate::hub::Hub) -> Arc<Built> {
    let key = fingerprint(hub);
    if let Some(b) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && b.key == key
    {
        return b.clone();
    }
    let items = all(hub);
    let entries = items
        .iter()
        .map(|i| CatalogEntry {
            id: i.id.clone(),
            name: i.name.clone(),
            category: i.category.clone(),
            icon: i.tile.icon.clone(),
            kind: i.tile.wire_kind(),
            w: i.w,
            h: i.h,
        })
        .collect();
    let admin: Vec<_> = items
        .iter()
        .map(|i| serde_json::json!({ "id": i.id, "name": i.name, "category": i.category, "w": i.w, "h": i.h, "tile": i.tile }))
        .collect();
    let admin_json = serde_json::to_vec(&admin).unwrap_or_default().into();
    let b = Arc::new(Built { key, items, entries: Arc::new(entries), admin_json });
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some(b.clone());
    b
}

/// Everything [`all`] reads, hashed: equal fingerprints build the same
/// gallery. Content rather than versions, so it can't go stale whichever
/// way the inputs change (and plugin reloads that change nothing keep it).
fn fingerprint(hub: &crate::hub::Hub) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    {
        let cfg = hub.config.borrow();
        for n in &cfg.notes {
            (&n.id, &n.title).hash(&mut h);
        }
        let i = &cfg.integrations;
        (i.calendars.is_empty(), i.github.is_some(), i.music.is_some(), i.twitch.is_some(), i.youtube.is_some()).hash(&mut h);
        for st in &i.radio {
            st.name.hash(&mut h);
        }
        for c in &i.sound.clips {
            (&c.id, &c.name).hash(&mut h);
        }
    }
    for p in hub.plugins().all() {
        let m = &p.manifest;
        (&m.id, &m.name).hash(&mut h);
        for w in &m.widgets {
            (&w.id, &w.name, w.w, w.h, &w.kind).hash(&mut h);
        }
        for a in &m.actions {
            (&a.id, &a.name, &a.icon).hash(&mut h);
        }
    }
    {
        let obs = hub.obs.state.borrow();
        obs.connected.hash(&mut h);
        if obs.connected {
            for (src, ..) in &obs.sources {
                src.hash(&mut h);
            }
            obs.scenes.hash(&mut h);
            (obs.replay.is_some(), &obs.transitions).hash(&mut h);
            obs.volumes.keys().for_each(|i| i.hash(&mut h));
            for i in obs.inputs.keys() {
                i.hash(&mut h);
            }
        }
    }
    for (id, e) in hub.ha.entities.borrow().iter() {
        (id, &e.name, e.level.is_some()).hash(&mut h);
    }
    hub.feeds.borrow().get("agents").is_some_and(|f| !f.items.is_empty()).hash(&mut h);
    for m in &hub.config.borrow().modes {
        (&m.id, &m.name, &m.icon).hash(&mut h);
    }
    crate::desktop::fingerprint(hub, &mut h);
    h.finish()
}

pub fn entries(hub: &crate::hub::Hub) -> Arc<Vec<CatalogEntry>> {
    built(hub).entries.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_by_what_this_pc_has() {
        let desktop = Can { audio: true, pulse: true, media: true, peripherals: true, ..Default::default() };
        let stat = |m: &str| TileKind::Stat { metric: m.into() };
        // A desktop: no battery, no GPU sensors.
        assert!(!desktop.tile(&stat("battery"), None));
        assert!(!desktop.tile(&stat("gpu"), None));
        assert!(desktop.tile(&stat("cpu"), None));
        // A UPS, or a sleeping dGPU, is enough.
        assert!(Can { power: 1, ..desktop.clone() }.tile(&stat("battery"), None));
        assert!(Can { gpus: 1, ..desktop.clone() }.tile(&stat("gpu"), None));
        // Plain ALSA: volume yes, soundboard / routing / device switching no.
        let alsa = Can { pulse: false, ..desktop.clone() };
        assert!(alsa.tile(&TileKind::Mixer, None));
        let feed = |f: &str| TileKind::Feed { feed: f.into() };
        if cfg!(target_os = "linux") {
            assert!(!alsa.tile(&feed("soundboard"), None));
            assert!(!alsa.tile(&feed("audio:routes"), None));
        }
        // Soundboard: PipeWire / PulseAudio, or Windows' virtual cable.
        assert!(desktop.tile(&feed("soundboard"), None) == cfg!(any(target_os = "linux", windows)));
        // Lite mode: no visualizer, no lyrics.
        let lite = Can { lite: true, ..desktop.clone() };
        let view = |v: &str| TileKind::MusicView { view: v.into() };
        assert!(!lite.tile(&view("visualizer"), None));
        assert!(!lite.tile(&view("lyrics"), None));
        assert!(lite.tile(&view("vinyl"), None));
        // No UPower: no peripheral batteries.
        assert!(!Can { peripherals: false, ..desktop }.tile(&feed("peripherals"), None));
    }

    #[test]
    fn ids_unique_and_every_kind_offered() {
        let items = items();
        let mut ids = std::collections::HashSet::new();
        for i in &items {
            assert!(ids.insert(i.id.clone()), "duplicate id {}", i.id);
        }
        let kinds: std::collections::HashSet<String> = items
            .iter()
            .map(|i| {
                format!("{:?}", i.tile.kind)
                    .split([' ', '{', '('])
                    .next()
                    .unwrap()
                    .to_string()
            })
            .collect();
        for k in [
            "Button",
            "Toggle",
            "NowPlaying",
            "Mixer",
            "Touchpad",
            "Stat",
            "Clock",
            "Display",
            "Weather",
            "Notifications",
            "AiSessions",
            "AiUsage",
            "Glance",
            "Timer",
            "Pomodoro",
            "Stopwatch",
            "PhoneMic",
            "PhoneCamera",
            "PcAudioHere",
            "Controls",
            "Stack",
        ] {
            assert!(kinds.contains(k), "gallery has no {k}");
        }
    }

    #[test]
    fn discord_and_meeting_entries() {
        let items = items();
        let get = |id: &str| items.iter().find(|i| i.id == id).unwrap_or_else(|| panic!("no {id}")).tile.clone();
        let mute = get("discord:mute");
        assert_eq!((mute.kind, mute.bind.as_deref()), (TileKind::Toggle, Some("discord:mute")));
        assert_eq!(get("discord:deafen").bind.as_deref(), Some("discord:deaf"));
        // Push to talk holds: press and release both act.
        let ptt = get("discord:ptt");
        assert_eq!(ptt.on_press, Some(Action::Discord { cmd: DiscordAct::PttDown }));
        assert_eq!(ptt.on_release, Some(Action::Discord { cmd: DiscordAct::PttUp }));
        assert_eq!(get("feed:discord:4x3").kind, TileKind::Feed { feed: "discord".into() });
        assert_eq!(get("meeting:status").bind.as_deref(), Some("meeting"));
        for (id, cmd) in [
            ("meeting:mute", MeetingCmd::Mute),
            ("meeting:camera", MeetingCmd::Camera),
            ("meeting:hand", MeetingCmd::Hand),
            ("meeting:leave", MeetingCmd::Leave),
        ] {
            assert_eq!(get(id).on_press, Some(Action::Meeting { cmd, app: None }));
        }
        // The actions keep their JSON shape for config.json and the admin panel.
        assert_eq!(
            serde_json::to_value(Action::Discord { cmd: DiscordAct::PttDown }).unwrap(),
            serde_json::json!({"type":"discord","cmd":"ptt_down"})
        );
        assert_eq!(
            serde_json::from_value::<Action>(serde_json::json!({"type":"meeting","cmd":"hand","app":"zoom"})).unwrap(),
            Action::Meeting { cmd: MeetingCmd::Hand, app: Some("zoom".into()) }
        );
    }

    #[test]
    fn apps_get_one_panel_of_their_buttons() {
        let btn = |cat: &str, id: &str| Item {
            id: id.into(),
            name: id.into(),
            category: cat.into(),
            w: 1,
            h: 1,
            tile: TileCfg { bind: Some(format!("b:{id}")), ..tile(id, Some("bolt"), TileKind::Toggle) },
        };
        let items = vec![
            btn("OBS", "rec"),
            btn("OBS", "live"),
            btn("OBS", "pause"),
            btn("Input", "copy"),
            btn("Input", "paste"),
            btn("Radio", "lofi"),
        ];
        let panels = app_panels(&items);
        // Built-in categories and single-button apps get none.
        assert_eq!(panels.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["panel:OBS"]);
        let p = &panels[0];
        assert_eq!((p.category.as_str(), p.w, p.h), ("OBS", 2, 2));
        assert_eq!(p.tile.parts.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(), ["rec", "live", "pause"]);
        // The phone gets the parts (no actions) inside the kind.
        let TileKind::Panel { parts } = p.tile.wire_kind() else { panic!("not a panel") };
        assert_eq!(parts.len(), 3);
    }
}
