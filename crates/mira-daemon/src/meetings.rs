//! Zoom, Microsoft Teams and Google Meet: buttons send each app's default
//! shortcut to its window, and an "In a meeting" indicator.
//!
//! Detection is best effort, from what the PC shows without any app API
//! (Teams retired its local API in June 2026):
//! * window titles: Zoom's "Zoom Meeting", a Teams window titled with
//!   "Meeting" / "Call", a browser tab "Meet - abc-defg-hij";
//! * the microphone (Linux): which programs record from it right now.
//!
//! Window lists need Hyprland on Linux (like screens that follow the app);
//! Windows lists windows itself. Windows doesn't report mic users here yet.

use crate::config::MeetingCmd;
use crate::hub::Hub;
use anyhow::{Result, bail};
use mira_platform::focus::Window;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum App {
    Zoom,
    Teams,
    Meet,
}

impl App {
    pub fn parse(s: &str) -> Option<App> {
        match s.trim().to_ascii_lowercase().as_str() {
            "zoom" => Some(App::Zoom),
            "teams" | "msteams" | "ms-teams" => Some(App::Teams),
            "meet" | "google meet" | "googlemeet" => Some(App::Meet),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            App::Zoom => "Zoom",
            App::Teams => "Teams",
            App::Meet => "Google Meet",
        }
    }

    /// The app's default shortcut (Zoom: Alt+Q is Windows-only in Zoom's
    /// list, but harmless elsewhere; Meet has no leave shortcut).
    pub fn keys(self, cmd: MeetingCmd) -> Option<&'static str> {
        use MeetingCmd as C;
        if cfg!(target_os = "macos") {
            // The Mac apps' own defaults.
            return Some(match (self, cmd) {
                (App::Zoom, C::Mute) => "cmd+shift+a",
                (App::Zoom, C::Camera) => "cmd+shift+v",
                (App::Zoom, C::Hand) => "option+y",
                (App::Zoom, C::Leave) => "cmd+w",
                (App::Teams, C::Mute) => "cmd+shift+m",
                (App::Teams, C::Camera) => "cmd+shift+o",
                (App::Teams, C::Hand) => "cmd+shift+k",
                (App::Teams, C::Leave) => "cmd+shift+h",
                (App::Meet, C::Mute) => "cmd+d",
                (App::Meet, C::Camera) => "cmd+e",
                (App::Meet, C::Hand) => "ctrl+cmd+h",
                (App::Meet, C::Leave) => return None,
            });
        }
        Some(match (self, cmd) {
            (App::Zoom, C::Mute) => "alt+a",
            (App::Zoom, C::Camera) => "alt+v",
            (App::Zoom, C::Hand) => "alt+y",
            (App::Zoom, C::Leave) => "alt+q",
            (App::Teams, C::Mute) => "ctrl+shift+m",
            (App::Teams, C::Camera) => "ctrl+shift+o",
            (App::Teams, C::Hand) => "ctrl+shift+k",
            (App::Teams, C::Leave) => "ctrl+shift+h",
            (App::Meet, C::Mute) => "ctrl+d",
            (App::Meet, C::Camera) => "ctrl+e",
            (App::Meet, C::Hand) => "ctrl+alt+h",
            (App::Meet, C::Leave) => return None,
        })
    }
}

const BROWSERS: &[&str] = &["firefox", "chrome", "chromium", "brave", "msedge", "edge", "vivaldi", "opera", "zen", "librewolf", "floorp", "safari"];

fn is_browser(app: &str) -> bool {
    BROWSERS.iter().any(|b| app.contains(b))
}

/// Which app a window belongs to, if it's one of the meeting apps at all.
pub fn app_of(w: &Window) -> Option<App> {
    let t = w.title.to_lowercase();
    if w.app.contains("zoom") {
        return Some(App::Zoom);
    }
    if w.app.contains("teams") || t.contains("microsoft teams") {
        return Some(App::Teams);
    }
    if t.starts_with("meet - ") || t.starts_with("meet – ") || t.contains("google meet") {
        return Some(App::Meet);
    }
    None
}

/// Is this window an ongoing meeting (not just the app's home screen)?
pub fn in_call(w: &Window) -> bool {
    let t = w.title.to_lowercase();
    match app_of(w) {
        Some(App::Zoom) => t.contains("meeting") && !t.contains("workplace"),
        Some(App::Teams) => t.contains("meeting") || t.contains("call") || t.contains("| meet"),
        // "Meet - abc-defg-hij" is a call; the landing page is "Google Meet".
        Some(App::Meet) => t.starts_with("meet - ") || t.starts_with("meet – "),
        None => false,
    }
}

/// Does a program recording from the mic belong to `app`?
fn mic_matches(app: App, user: &str) -> bool {
    let u = user.to_lowercase();
    match app {
        App::Zoom => u.contains("zoom"),
        App::Teams => u.contains("teams"),
        App::Meet => is_browser(&u),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeetingState {
    pub app: Option<App>,
    /// The meeting's window, for the buttons.
    pub window: Option<String>,
    /// Its app records from the microphone.
    pub mic: bool,
    /// Something records from the microphone (None: can't tell here).
    pub mic_any: Option<bool>,
}

/// Picks the meeting from the window list and the mic's users.
pub fn detect(windows: &[Window], mic_users: Option<&[String]>) -> MeetingState {
    let users = mic_users.unwrap_or_default();
    let uses_mic = |a: App| users.iter().any(|u| mic_matches(a, u));
    // A call window first; else an app window whose app records the mic
    // (Teams and Zoom calls don't always say "meeting" in the title).
    let hit = windows.iter().find(|w| in_call(w)).or_else(|| {
        windows.iter().find(|w| app_of(w).is_some_and(|a| a != App::Meet && uses_mic(a)))
    });
    match hit {
        Some(w) => {
            let app = app_of(w).unwrap();
            MeetingState { app: Some(app), window: Some(w.id.clone()), mic: uses_mic(app), mic_any: mic_users.map(|u| !u.is_empty()) }
        }
        None => MeetingState { mic_any: mic_users.map(|u| !u.is_empty()), ..Default::default() },
    }
}

impl MeetingState {
    pub fn card(&self) -> mira_proto::TileState {
        match self.app {
            Some(a) => mira_proto::TileState::Card {
                title: "In a meeting".into(),
                value: a.name().into(),
                sub: if self.mic { "Mic in use".into() } else { String::new() },
            },
            None => mira_proto::TileState::Card {
                title: "Meeting".into(),
                value: "Not in a meeting".into(),
                sub: if self.mic_any == Some(true) { "Mic in use".into() } else { String::new() },
            },
        }
    }
}

/// Programs recording from the microphone (PipeWire/PulseAudio; Windows:
/// active capture sessions), or None where Mira can't tell.
async fn mic_users() -> Option<Vec<String>> {
    #[cfg(any(target_os = "linux", windows))]
    {
        // Natively over the audio connection (pactl only as its fallback).
        let v = mira_platform::audio::source_outputs().await?;
        Some(
            v.iter()
                .filter_map(|o| {
                    let p = &o["properties"];
                    // Level meters (pavucontrol, Mira's own visualizer) peek at
                    // sources without recording.
                    if p["stream.monitor"] == "true" || p["application.id"] == "org.PulseAudio.pavucontrol" {
                        return None;
                    }
                    p["application.process.binary"].as_str().or(p["application.name"].as_str()).map(String::from)
                })
                .collect(),
        )
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    None
}

/// Looks now: the window list and the mic's users.
async fn detect_now() -> MeetingState {
    let windows = tokio::task::spawn_blocking(mira_platform::focus::windows).await.unwrap_or_default();
    let mic = mic_users().await;
    detect(&windows, mic.as_deref())
}

/// Does anything use the meeting state? Only then is it tracked: a tile, a
/// widget (alone or in a Smart Stack), an automation, ducking, or a phone
/// that's connected (its standby shows a meeting that's on).
fn shown(hub: &Hub) -> bool {
    *crate::dev::phones().borrow() > 0 || asked_for(hub)
}

fn asked_for(hub: &Hub) -> bool {
    use crate::config::{Check, Trigger};
    let cfg = hub.config.borrow();
    let in_rules = cfg.rules.iter().filter(|r| r.enabled).any(|r| {
        let starts = match &r.trigger {
            Trigger::MeetingStarted | Trigger::MeetingEnded => true,
            Trigger::Signal { name } => name.starts_with("meeting:"),
            _ => false,
        };
        starts || r.conditions.iter().any(|c| matches!(c.check, Check::Meeting))
    });
    let told = cfg.integrations.mqtt.as_ref().is_some_and(|m| m.discovery);
    in_rules || told || crate::apps::placed(&cfg, "meeting") || cfg.tiles().any(|t| t.bind.as_deref() == Some("meeting")) || cfg.integrations.sound.ducking.as_ref().is_some_and(|d| d.meeting)
}

/// The meeting state, fresh even while it isn't tracked (the admin panel).
pub async fn current(hub: &Hub) -> MeetingState {
    if shown(hub) { hub.meeting.borrow().clone() } else { detect_now().await }
}

/// Keeps `hub.meeting` fresh while a tile shows it. Event-driven where the
/// PC says what changed (Hyprland's window events, PipeWire's recording
/// streams), so nothing runs between changes; polled every 2 s elsewhere.
pub fn spawn(hub: Arc<Hub>) {
    // Rules: "A meeting starts / ends".
    let mut rx = hub.meeting.subscribe();
    tokio::spawn(async move {
        let mut on = rx.borrow_and_update().app.is_some();
        while rx.changed().await.is_ok() {
            let now = rx.borrow_and_update().app.is_some();
            if now != on {
                on = now;
                crate::rules::signal(if on { "meeting:started" } else { "meeting:ended" });
            }
        }
    });
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        let mut phones = crate::dev::phones();
        let mut win_rx = mira_platform::focus::window_changes();
        let mut mic_rx = mira_platform::audio::mic_changes();
        // Windows has no window events here: a window can only be seen by
        // looking. Elsewhere this is a backstop (Linux without Hyprland
        // lists no windows at all; the mic has its events).
        // For standby alone, now and then is enough.
        let poll = |asked: bool| Duration::from_secs(if !cfg!(windows) { 60 } else if asked { 2 } else { 6 });
        async fn changed(rx: &mut Option<watch::Receiver<u64>>) {
            // A closed or missing source never fires.
            let ok = match rx {
                Some(r) => r.changed().await.is_ok(),
                None => false,
            };
            if !ok {
                *rx = None;
                std::future::pending::<()>().await;
            }
        }
        // What was seen last: a window event re-lists only the windows, a
        // mic event re-asks only pactl.
        let (mut windows, mut mic) = (Vec::new(), None);
        let (mut need_win, mut need_mic) = (true, true);
        loop {
            cfg_rx.borrow_and_update();
            phones.borrow_and_update();
            if !shown(&hub) {
                // Nobody shows it: forget it (buttons then look for the
                // window themselves) and wait for the layout to change.
                hub.meeting.send_if_modified(|cur| std::mem::take(cur) != MeetingState::default());
                tokio::select! {
                    r = cfg_rx.changed() => if r.is_err() { return },
                    Ok(()) = phones.changed() => {}
                }
                (need_win, need_mic) = (true, true);
                continue;
            }
            if need_win {
                windows = tokio::task::spawn_blocking(mira_platform::focus::windows).await.unwrap_or_default();
            }
            if need_mic {
                mic = mic_users().await;
            }
            (need_win, need_mic) = (false, false);
            let looked = tokio::time::Instant::now();
            let st = detect(&windows, mic.as_deref());
            hub.meeting.send_if_modified(|cur| {
                let changed = *cur != st;
                *cur = st;
                changed
            });
            tokio::select! {
                _ = changed(&mut win_rx) => need_win = true,
                _ = changed(&mut mic_rx) => need_mic = true,
                r = cfg_rx.changed() => if r.is_err() { return },
                Ok(()) = phones.changed() => {}
                _ = tokio::time::sleep(poll(asked_for(&hub))) => (need_win, need_mic) = (true, true),
            }
            // A window opening comes with several events (open, title,
            // focus), and some apps retitle all the time (terminals,
            // players): let a burst land, and look at most every 2 s, the
            // old poll's pace.
            tokio::time::sleep(Duration::from_millis(150)).await;
            tokio::time::sleep_until(looked + Duration::from_secs(2)).await;
            if let Some(r) = &mut win_rx
                && r.has_changed().unwrap_or(false)
            {
                r.borrow_and_update();
                need_win = true;
            }
            if let Some(r) = &mut mic_rx
                && r.has_changed().unwrap_or(false)
            {
                r.borrow_and_update();
                need_mic = true;
            }
        }
    });
}

/// The window to send `cmd` to: the detected meeting, or any window of `app`.
fn target(state: &watch::Sender<MeetingState>, app: Option<App>) -> Result<(App, String)> {
    let st = state.borrow().clone();
    if let (Some(a), Some(w)) = (st.app, st.window.clone())
        && app.is_none_or(|x| x == a)
    {
        return Ok((a, w));
    }
    let windows = mira_platform::focus::windows();
    let w = windows
        .iter()
        .filter(|w| app_of(w).is_some_and(|a| app.is_none_or(|x| x == a)))
        .max_by_key(|w| in_call(w));
    match (w, app) {
        (Some(w), _) => Ok((app_of(w).unwrap(), w.id.clone())),
        (None, Some(a)) => bail!("no {} window found", a.name()),
        (None, None) if windows.is_empty() => bail!("Mira can't see the PC's windows on this desktop (see the admin panel's Desktop page)"),
        (None, None) => bail!("no meeting found (Zoom, Teams or Google Meet)"),
    }
}

/// Focuses the meeting, sends the shortcut, then gives focus back.
pub async fn run(hub: &Arc<Hub>, cmd: MeetingCmd, app: Option<&str>) -> Result<()> {
    let app = match app.filter(|a| !a.trim().is_empty() && a.trim() != "auto") {
        Some(a) => Some(App::parse(a).ok_or_else(|| anyhow::anyhow!("unknown meeting app “{a}”"))?),
        None => None,
    };
    let (app, win) = target(&hub.meeting, app)?;
    let Some(keys) = app.keys(cmd) else {
        bail!("{} has no shortcut for that", app.name());
    };
    let before = mira_platform::focus::active_window();
    if before.as_deref() != Some(win.as_str()) {
        if !mira_platform::focus::focus_window(&win) {
            bail!("couldn't bring {} to the front", app.name());
        }
        // Let the window manager hand over keyboard focus.
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
    hub.run(crate::config::Action::Hotkey { keys: keys.into() }).await?;
    if let Some(b) = before.filter(|b| *b != win) {
        tokio::time::sleep(Duration::from_millis(80)).await;
        mira_platform::focus::focus_window(&b);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(id: &str, app: &str, title: &str) -> Window {
        Window { id: id.into(), app: app.into(), title: title.into() }
    }

    #[test]
    fn finds_the_meeting() {
        let ws = [
            w("1", "firefox", "Inbox - Mail"),
            w("2", "zoom", "Zoom Workplace"),
            w("3", "zoom", "Zoom Meeting"),
        ];
        let st = detect(&ws, Some(&["zoom".into()]));
        assert_eq!((st.app, st.window.as_deref(), st.mic), (Some(App::Zoom), Some("3"), true));

        // Meet: only a call tab counts, the landing page doesn't.
        assert_eq!(detect(&[w("1", "chromium", "Google Meet - Chromium")], None).app, None);
        let st = detect(&[w("1", "chromium", "Meet - abc-defg-hij - Chromium")], Some(&["chromium".into()]));
        assert_eq!((st.app, st.mic), (Some(App::Meet), true));

        // Teams: a call window, or the app while it records the mic.
        assert_eq!(detect(&[w("9", "ms-teams", "Meeting with Ann | Microsoft Teams")], None).app, Some(App::Teams));
        assert_eq!(detect(&[w("9", "ms-teams", "Chat | Microsoft Teams")], None).app, None);
        assert_eq!(detect(&[w("9", "ms-teams", "Chat | Microsoft Teams")], Some(&["ms-teams".into()])).app, Some(App::Teams));

        let none = detect(&[], Some(&["obs".into()]));
        assert_eq!((none.app, none.mic_any), (None, Some(true)));
        assert!(matches!(none.card(), mira_proto::TileState::Card { value, sub, .. } if value == "Not in a meeting" && sub == "Mic in use"));
    }

    #[test]
    fn shortcuts() {
        assert_eq!(App::Zoom.keys(MeetingCmd::Mute), Some("alt+a"));
        assert_eq!(App::Teams.keys(MeetingCmd::Leave), Some("ctrl+shift+h"));
        assert_eq!(App::Meet.keys(MeetingCmd::Hand), Some("ctrl+alt+h"));
        assert_eq!(App::Meet.keys(MeetingCmd::Leave), None);
        assert_eq!(App::parse("Teams"), Some(App::Teams));
        for a in [App::Zoom, App::Teams, App::Meet] {
            for c in [MeetingCmd::Mute, MeetingCmd::Camera, MeetingCmd::Hand, MeetingCmd::Leave] {
                if let Some(k) = a.keys(c) {
                    assert!(k.parse::<mira_platform::keys::Combo>().is_ok(), "{k}");
                }
            }
        }
    }
}
