//! Now playing + transport for Apple Music (Music.app) and Spotify, over
//! AppleScript (each app's own scripting dictionary; the first use asks for
//! the Automation permission). Nothing runs while neither app is open: the
//! process table is checked in-process every 2 s, and only then one
//! `osascript` per open player.
//!
//! Other players (browsers, Cider, VLC…): macOS's general "now playing"
//! (MediaRemote) is a private framework that only Apple-signed apps may
//! read since macOS 15.4, so their track info isn't shown. Play/pause,
//! next and previous still reach them through MediaRemote's send-command
//! call (loaded at run time; when it's missing the command reports so).

use super::osascript;
use crate::{PlatformError, Result};
use mira_proto::{MediaCmd, NowPlaying, PlayerInfo};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum App {
    Music,
    Spotify,
}

impl App {
    const ALL: [App; 2] = [App::Spotify, App::Music];

    fn id(self) -> &'static str {
        match self {
            App::Music => "music",
            App::Spotify => "spotify",
        }
    }

    fn name(self) -> &'static str {
        match self {
            App::Music => "Music",
            App::Spotify => "Spotify",
        }
    }

    /// The executable inside the bundle, to spot it in the process table.
    fn exe_suffix(self) -> &'static str {
        match self {
            App::Music => "/Music.app/Contents/MacOS/Music",
            App::Spotify => "/Spotify.app/Contents/MacOS/Spotify",
        }
    }

    fn from_id(id: &str) -> Option<App> {
        App::ALL.into_iter().find(|a| a.id() == id)
    }
}

/// Field separator in script output (ASCII unit separator).
const SEP: char = '\u{1f}';

fn state_script(app: App) -> String {
    let body = match app {
        App::Spotify => {
            r#"set s to player state as string
if s is "stopped" then return "stopped"
set t to current track
set out to {s, name of t, artist of t, album of t, (duration of t) / 1000, player position, artwork url of t, shuffling, repeating}"#
        }
        App::Music => {
            r#"set s to player state as string
if s is "stopped" then return "stopped"
set t to current track
set r to song repeat as string
set out to {s, name of t, artist of t, album of t, duration of t, player position, "", shuffle enabled, r}"#
        }
    };
    format!(
        "tell application \"{}\"\n{body}\nend tell\nset AppleScript's text item delimiters to (character id 31)\nreturn out as string",
        app.name()
    )
}

#[derive(Clone, Debug, PartialEq, Default)]
struct Track {
    np: NowPlaying,
    shuffle: Option<bool>,
    repeat: Option<u8>,
}

fn num(s: &str) -> Option<f64> {
    s.trim().replace(',', ".").parse::<f64>().ok()
}

fn parse(app: App, out: &str) -> Option<Track> {
    let f: Vec<&str> = out.split(SEP).collect();
    if f.len() < 9 {
        return None;
    }
    let secs_ms = |s: &str| num(s).filter(|v| *v >= 0.0).map(|v| (v * 1000.0) as u64);
    let art = f[6].trim();
    let repeat = match (app, f[8].trim()) {
        (App::Music, "one") => Some(1),
        (App::Music, "all") => Some(2),
        (App::Music, _) => Some(0),
        (App::Spotify, "true") => Some(2),
        (App::Spotify, _) => Some(0),
    };
    Some(Track {
        np: NowPlaying {
            player: app.id().into(),
            title: f[1].to_string(),
            artist: f[2].to_string(),
            album: f[3].to_string(),
            playing: f[0] == "playing",
            position_ms: secs_ms(f[5]),
            length_ms: secs_ms(f[4]),
            can_seek: true,
            art_key: (art.starts_with("https://")).then(|| art.to_string()),
        },
        shuffle: Some(f[7].trim() == "true"),
        repeat,
    })
}

/// Music.app's artwork, written next to Mira's temp files once per track.
async fn music_art(t: &NowPlaying) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&t.title, &t.artist, &t.album).hash(&mut h);
    let dir = std::env::temp_dir().join("mira-art");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("{:016x}.img", h.finish()));
    if !path.exists() {
        let p = path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!(
            r#"tell application "Music"
if (count of artworks of current track) is 0 then return "none"
set d to raw data of artwork 1 of current track
end tell
set f to open for access (POSIX file "{p}") with write permission
try
set eof f to 0
write d to f
end try
close access f
return "ok""#
        );
        if osascript(&script).await.ok()? != "ok" {
            return None;
        }
    }
    Some(format!("file://{}", path.to_string_lossy()))
}

#[derive(Default)]
struct Shared {
    players: Vec<PlayerInfo>,
    extras: (Option<bool>, Option<u8>),
    pinned: Option<String>,
    current: Option<App>,
}

pub struct AppleMedia {
    state: watch::Receiver<Option<NowPlaying>>,
    shared: Arc<Mutex<Shared>>,
}

impl AppleMedia {
    pub async fn start() -> Result<Self> {
        let (tx, rx) = watch::channel(None);
        let shared = Arc::new(Mutex::new(Shared::default()));
        let sh = shared.clone();
        tokio::spawn(async move {
            let mut last_art: Option<(String, Option<String>)> = None;
            while !tx.is_closed() {
                let running: Vec<App> = {
                    let procs = tokio::task::spawn_blocking(super::process_paths).await.unwrap_or_default();
                    App::ALL.into_iter().filter(|a| procs.iter().any(|(_, p)| p.ends_with(a.exe_suffix()))).collect()
                };
                let mut tracks = Vec::new();
                for app in &running {
                    if let Ok(out) = osascript(&state_script(*app)).await
                        && let Some(t) = parse(*app, &out)
                    {
                        tracks.push((*app, t));
                    }
                }
                let pinned = sh.lock().unwrap().pinned.clone();
                let pick = tracks
                    .iter()
                    .find(|(a, _)| Some(a.id()) == pinned.as_deref())
                    .or_else(|| tracks.iter().find(|(_, t)| t.np.playing))
                    .or(tracks.first())
                    .cloned();
                let mut np = pick.as_ref().map(|(_, t)| t.np.clone());
                if let (Some((App::Music, _)), Some(n)) = (&pick, np.as_mut()) {
                    let key = format!("{}\u{1f}{}\u{1f}{}", n.title, n.artist, n.album);
                    if last_art.as_ref().map(|(k, _)| k) != Some(&key) {
                        last_art = Some((key, music_art(n).await));
                    }
                    n.art_key = last_art.as_ref().and_then(|(_, a)| a.clone());
                }
                {
                    let mut s = sh.lock().unwrap();
                    s.players = tracks
                        .iter()
                        .map(|(a, t)| PlayerInfo { id: a.id().into(), title: t.np.title.clone(), artist: t.np.artist.clone(), playing: t.np.playing })
                        .collect();
                    s.current = pick.as_ref().map(|(a, _)| *a);
                    s.extras = pick.as_ref().map(|(_, t)| (t.shuffle, t.repeat)).unwrap_or_default();
                }
                tx.send_if_modified(|c| {
                    let changed = *c != np;
                    *c = np;
                    changed
                });
                // An open player is asked every 2 s; with none open only the
                // process table is read.
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
        Ok(Self { state: rx, shared })
    }

    pub fn now_playing(&self) -> watch::Receiver<Option<NowPlaying>> {
        self.state.clone()
    }

    pub async fn extras(&self) -> (Option<bool>, Option<u8>) {
        self.shared.lock().unwrap().extras
    }

    pub fn players(&self) -> (Vec<PlayerInfo>, String) {
        let s = self.shared.lock().unwrap();
        (s.players.clone(), s.current.map(|a| a.id().to_string()).unwrap_or_default())
    }

    pub fn select(&self, id: &str) {
        self.shared.lock().unwrap().pinned = App::from_id(id).map(|a| a.id().to_string());
    }

    pub async fn control(&self, cmd: MediaCmd) -> Result<()> {
        let app = self.shared.lock().unwrap().current;
        let Some(app) = app else {
            return remote_command(&cmd);
        };
        let line = match (&cmd, app) {
            (MediaCmd::PlayPause, _) => "playpause".to_string(),
            (MediaCmd::Play, _) => "play".into(),
            (MediaCmd::Pause, _) => "pause".into(),
            (MediaCmd::Next, _) => "next track".into(),
            (MediaCmd::Previous, _) => "previous track".into(),
            (MediaCmd::Seek(ms), _) => format!("set player position to {}", *ms as f64 / 1000.0),
            (MediaCmd::Shuffle(on), App::Spotify) => format!("set shuffling to {on}"),
            (MediaCmd::Shuffle(on), App::Music) => format!("set shuffle enabled to {on}"),
            (MediaCmd::Repeat(r), App::Spotify) => format!("set repeating to {}", *r != 0),
            (MediaCmd::Repeat(r), App::Music) => format!("set song repeat to {}", ["off", "one", "all"][(*r).min(2) as usize]),
            // `favorited` since macOS 14, `loved` before.
            (MediaCmd::Like(on), App::Music) => format!("try\nset favorited of current track to {on}\non error\nset loved of current track to {on}\nend try"),
            (MediaCmd::Like(_), App::Spotify) => return Err(PlatformError::Unsupported("liking songs in Spotify's desktop app")),
        };
        osascript(&format!("tell application \"{}\"\n{line}\nend tell", app.name())).await?;
        Ok(())
    }
}

/// MediaRemote's `MRMediaRemoteSendCommand`, for whatever app macOS's
/// media keys would control.
fn remote_command(cmd: &MediaCmd) -> Result<()> {
    let code: u32 = match cmd {
        MediaCmd::Play => 0,
        MediaCmd::Pause => 1,
        MediaCmd::PlayPause => 2,
        MediaCmd::Next => 4,
        MediaCmd::Previous => 5,
        _ => return Err(PlatformError::Unsupported("this control without Music or Spotify open")),
    };
    type SendCommand = unsafe extern "C" fn(u32, *const std::ffi::c_void) -> bool;
    let f = super::private_symbol(c"/System/Library/PrivateFrameworks/MediaRemote.framework/MediaRemote", c"MRMediaRemoteSendCommand")
        .ok_or(PlatformError::Unsupported("media keys (MediaRemote unavailable)"))?;
    // SAFETY: the symbol has this C signature on every macOS that ships it.
    let send: SendCommand = unsafe { std::mem::transmute::<*mut std::ffi::c_void, SendCommand>(f) };
    // SAFETY: no options dictionary.
    if unsafe { send(code, std::ptr::null()) } {
        Ok(())
    } else {
        Err(PlatformError::Other("no app took the media command".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_script_output() {
        let out = ["playing", "Song", "Artist", "Album", "200.5", "12,5", "https://i.scdn.co/x", "false", "true"].join("\u{1f}");
        let t = parse(App::Spotify, &out).unwrap();
        assert!(t.np.playing);
        assert_eq!(t.np.length_ms, Some(200_500));
        assert_eq!(t.np.position_ms, Some(12_500));
        assert_eq!(t.np.art_key.as_deref(), Some("https://i.scdn.co/x"));
        assert_eq!((t.shuffle, t.repeat), (Some(false), Some(2)));
        assert!(parse(App::Music, "stopped").is_none());
    }
}
