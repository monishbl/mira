//! MPRIS (D-Bus) now playing + control.

use crate::{PlatformError, Result};
use futures::StreamExt;
use mira_proto::{MediaCmd, NowPlaying, PlayerInfo};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, watch};
use tracing::debug;
use zbus::proxy::CacheProperties;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};
use zbus::{Connection, MatchRule, MessageStream, Proxy};

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";

pub struct Mpris {
    conn: Connection,
    state: watch::Receiver<Option<NowPlaying>>,
    current: Arc<Mutex<Option<String>>>,
    refresh: Arc<Notify>,
    /// Chosen on the phone; wins over "whichever is playing" while it exists.
    pinned: Arc<Mutex<Option<String>>>,
    seen: Arc<Mutex<Vec<PlayerInfo>>>,
}

impl Mpris {
    pub async fn start() -> Result<Self> {
        let conn = Connection::session().await.map_err(PlatformError::other)?;
        let (tx, rx) = watch::channel(None);
        let current = Arc::new(Mutex::new(None));
        let refresh = Arc::new(Notify::new());
        let pinned = Arc::new(Mutex::new(None));
        let seen = Arc::new(Mutex::new(Vec::new()));

        // Any MPRIS property change -> refresh now instead of waiting for the poll.
        let rule = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.DBus.Properties")
            .map_err(PlatformError::other)?
            .member("PropertiesChanged")
            .map_err(PlatformError::other)?
            .path(PATH)
            .map_err(PlatformError::other)?
            .build();
        let mut signals = MessageStream::for_match_rule(rule, &conn, Some(64))
            .await
            .map_err(PlatformError::other)?;
        let r = refresh.clone();
        tokio::spawn(async move {
            while signals.next().await.is_some() {
                r.notify_one();
            }
        });
        // Players opening and closing, and seeks (a jump, which the
        // position poll would only catch later): wake for those too, so
        // the poll can stay slow while nothing plays.
        let mut extra = Vec::new();
        let owners = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender("org.freedesktop.DBus")
            .and_then(|b| b.interface("org.freedesktop.DBus"))
            .and_then(|b| b.member("NameOwnerChanged"))
            .and_then(|b| b.arg0ns("org.mpris.MediaPlayer2"))
            .map(|b| b.build());
        let seeked = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(PLAYER)
            .and_then(|b| b.member("Seeked"))
            .and_then(|b| b.path(PATH))
            .map(|b| b.build());
        for rule in [owners, seeked].into_iter().flatten() {
            match MessageStream::for_match_rule(rule, &conn, Some(16)).await {
                Ok(s) => extra.push(s),
                Err(e) => debug!(%e, "mpris: a signal subscription failed"),
            }
        }
        // Without them, keep the old 5 s look for new players.
        let full_signals = extra.len() == 2;
        for mut s in extra {
            let r = refresh.clone();
            tokio::spawn(async move {
                while s.next().await.is_some() {
                    r.notify_one();
                }
            });
        }

        let (c, cur, r) = (conn.clone(), current.clone(), refresh.clone());
        let (pin, sn) = (pinned.clone(), seen.clone());
        tokio::spawn(async move {
            loop {
                match snapshot(&c, &cur, &pin, &sn).await {
                    Ok(np) => {
                        tx.send_if_modified(|old| {
                            let changed = *old != np;
                            *old = np;
                            changed
                        });
                    }
                    Err(e) => debug!(%e, "mpris refresh failed"),
                }
                if tx.is_closed() {
                    return;
                }
                // Poll for position while playing (2 s). Players announce
                // track, play/pause, seeks, opening and closing, which wake
                // this early; while nothing plays the poll is a backstop
                // for players that announce less.
                let playing = tx.borrow().as_ref().is_some_and(|n| n.playing);
                let idle = if full_signals { 30 } else { 5 };
                let every = Duration::from_secs(if playing { 2 } else { idle });
                let _ = tokio::time::timeout(every, r.notified()).await;
                tokio::time::sleep(Duration::from_millis(30)).await; // coalesce bursts
            }
        });

        Ok(Self {
            conn,
            state: rx,
            current,
            refresh,
            pinned,
            seen,
        })
    }

    /// Open players, and the id of the one being controlled.
    pub fn players(&self) -> (Vec<PlayerInfo>, String) {
        let cur = self.current.lock().unwrap().clone().unwrap_or_default();
        (self.seen.lock().unwrap().clone(), player_id(&cur))
    }

    /// Control this player from now on (until it closes).
    pub fn select(&self, id: &str) {
        *self.pinned.lock().unwrap() = Some(id.to_string());
        self.refresh.notify_one();
    }

    pub fn now_playing(&self) -> watch::Receiver<Option<NowPlaying>> {
        self.state.clone()
    }

    /// Shuffle and repeat (0 off, 1 track, 2 playlist) of the current
    /// player, where it reports them.
    pub async fn extras(&self) -> (Option<bool>, Option<u8>) {
        let Some(bus) = self.current.lock().unwrap().clone() else { return (None, None) };
        let Ok(p) = player(&self.conn, &bus).await else { return (None, None) };
        let shuffle: Option<bool> = p.get_property("Shuffle").await.ok();
        let repeat: Option<String> = p.get_property("LoopStatus").await.ok();
        let repeat = repeat.map(|r| match r.as_str() {
            "Track" => 1,
            "Playlist" => 2,
            _ => 0,
        });
        (shuffle, repeat)
    }

    pub async fn track_url(&self) -> Option<String> {
        let bus = self.current.lock().unwrap().clone()?;
        let p = player(&self.conn, &bus).await.ok()?;
        let meta: HashMap<String, OwnedValue> = p.get_property("Metadata").await.ok()?;
        let url = String::try_from(meta.get("xesam:url")?.try_clone().ok()?).ok()?;
        (!url.is_empty()).then_some(url)
    }

    pub async fn control(&self, cmd: MediaCmd) -> Result<()> {
        let Some(bus) = self.current.lock().unwrap().clone() else {
            return Err(PlatformError::Other("no media player running".into()));
        };
        let p = player(&self.conn, &bus).await?;
        let res = match cmd {
            MediaCmd::PlayPause => p.call_method("PlayPause", &()).await,
            MediaCmd::Play => p.call_method("Play", &()).await,
            MediaCmd::Pause => p.call_method("Pause", &()).await,
            MediaCmd::Next => p.call_method("Next", &()).await,
            MediaCmd::Previous => p.call_method("Previous", &()).await,
            MediaCmd::Seek(ms) => {
                let meta: HashMap<String, OwnedValue> = p
                    .get_property("Metadata")
                    .await
                    .map_err(PlatformError::other)?;
                let track = meta
                    .get("mpris:trackid")
                    .and_then(|v| OwnedObjectPath::try_from(v.try_clone().ok()?).ok())
                    .ok_or_else(|| {
                        PlatformError::Other("player has no track id; can't seek".into())
                    })?;
                p.call_method("SetPosition", &(track, (ms * 1000) as i64))
                    .await
            }
            MediaCmd::Shuffle(on) => {
                p.set_property("Shuffle", on).await.map_err(PlatformError::other)?;
                self.refresh.notify_one();
                return Ok(());
            }
            MediaCmd::Repeat(r) => {
                let v = match r {
                    1 => "Track",
                    2 => "Playlist",
                    _ => "None",
                };
                p.set_property("LoopStatus", v).await.map_err(PlatformError::other)?;
                self.refresh.notify_one();
                return Ok(());
            }
            MediaCmd::Like(_) => return Err(PlatformError::Unsupported("like through MPRIS")),
        };
        res.map_err(PlatformError::other)?;
        self.refresh.notify_one();
        Ok(())
    }
}

async fn player<'a>(conn: &Connection, bus: &'a str) -> Result<Proxy<'a>> {
    zbus::proxy::Builder::<Proxy>::new(conn)
        .destination(bus)
        .and_then(|b| b.path(PATH))
        .and_then(|b| b.interface(PLAYER))
        .map_err(PlatformError::other)?
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .map_err(PlatformError::other)
}

struct Seen {
    bus: String,
    np: NowPlaying,
}

fn player_id(bus: &str) -> String {
    let id = bus.trim_start_matches(PREFIX);
    id.split(".instance").next().unwrap_or(id).to_string()
}

async fn snapshot(
    conn: &Connection,
    current: &Mutex<Option<String>>,
    pinned: &Mutex<Option<String>>,
    seen: &Mutex<Vec<PlayerInfo>>,
) -> Result<Option<NowPlaying>> {
    let names = zbus::fdo::DBusProxy::new(conn)
        .await
        .map_err(PlatformError::other)?
        .list_names()
        .await
        .map_err(PlatformError::other)?;
    let mut players = Vec::new();
    for name in names
        .iter()
        .map(|n| n.as_str())
        .filter(|n| n.starts_with(PREFIX))
    {
        match read_player(conn, name).await {
            Ok(np) => players.push(Seen {
                bus: name.to_string(),
                np,
            }),
            Err(e) => debug!(name, %e, "skipping player"),
        }
    }

    *seen.lock().unwrap() = players
        .iter()
        .map(|p| PlayerInfo {
            id: p.np.player.clone(),
            title: p.np.title.clone(),
            artist: p.np.artist.clone(),
            playing: p.np.playing,
        })
        .collect();
    // A player chosen on the phone wins while it's open.
    let pin = pinned.lock().unwrap().clone();
    if let Some(p) = pin
        .as_ref()
        .and_then(|id| players.iter().find(|p| &p.np.player == id))
    {
        *current.lock().unwrap() = Some(p.bus.clone());
        return Ok(Some(p.np.clone()));
    }
    // Keep the current player while it plays; otherwise prefer one that plays.
    let mut cur = current.lock().unwrap();
    let cur_entry = cur
        .as_ref()
        .and_then(|c| players.iter().find(|p| &p.bus == c));
    let chosen = match cur_entry {
        Some(c) if c.np.playing => Some(c),
        _ => players
            .iter()
            .find(|p| p.np.playing)
            .or(cur_entry)
            .or(players.first()),
    };
    *cur = chosen.map(|c| c.bus.clone());
    Ok(chosen.map(|c| c.np.clone()))
}

async fn read_player(conn: &Connection, bus: &str) -> Result<NowPlaying> {
    let p = player(conn, bus).await?;
    let status: String = p
        .get_property("PlaybackStatus")
        .await
        .map_err(PlatformError::other)?;
    let meta: HashMap<String, OwnedValue> = p.get_property("Metadata").await.unwrap_or_default();
    let position: Option<i64> = p.get_property("Position").await.ok();
    let can_seek: bool = p.get_property("CanSeek").await.unwrap_or(false);

    let s = |k: &str| {
        meta.get(k)
            .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
            .unwrap_or_default()
    };
    let artist = meta
        .get("xesam:artist")
        .and_then(|v| Vec::<String>::try_from(v.try_clone().ok()?).ok())
        .map(|a| a.join(", "))
        .unwrap_or_default();
    let length_us = meta.get("mpris:length").and_then(|v| {
        i64::try_from(v.try_clone().ok()?)
            .ok()
            .or_else(|| u64::try_from(v.try_clone().ok()?).ok().map(|u| u as i64))
    });
    let art = s("mpris:artUrl");

    Ok(NowPlaying {
        player: player_id(bus),
        title: s("xesam:title"),
        artist,
        album: s("xesam:album"),
        playing: status == "Playing",
        position_ms: position.filter(|p| *p >= 0).map(|p| p as u64 / 1000),
        length_ms: length_us.filter(|l| *l > 0).map(|l| l as u64 / 1000),
        can_seek,
        art_key: (!art.is_empty()).then_some(art),
    })
}
