//! Now playing + transport controls for any player (C1).
//!
//! Linux: MPRIS over D-Bus. Windows: Global System Media Transport Controls.
//! Works with Spotify (free included), Cider, browsers, YouTube Music, etc.
//! macOS: Music and Spotify over AppleScript (others: media keys only).

use crate::Result;
use mira_proto::{MediaCmd, NowPlaying};
use tokio::sync::watch;

pub struct Media {
    #[cfg(target_os = "linux")]
    imp: crate::linux::media::Mpris,
    #[cfg(windows)]
    imp: crate::windows::media::Gsmtc,
    #[cfg(target_os = "macos")]
    imp: crate::mac::media::AppleMedia,
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    imp: crate::stub::NoMedia,
}

impl Media {
    pub async fn start() -> Result<Self> {
        #[cfg(target_os = "linux")]
        return Ok(Self {
            imp: crate::linux::media::Mpris::start().await?,
        });
        #[cfg(windows)]
        return Ok(Self {
            imp: crate::windows::media::Gsmtc::start().await?,
        });
        #[cfg(target_os = "macos")]
        return Ok(Self {
            imp: crate::mac::media::AppleMedia::start().await?,
        });
        #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
        return Ok(Self {
            imp: crate::stub::NoMedia::start().await?,
        });
    }

    /// The player that is playing (or last played), updated live.
    pub fn now_playing(&self) -> watch::Receiver<Option<NowPlaying>> {
        self.imp.now_playing()
    }

    pub async fn control(&self, cmd: MediaCmd) -> Result<()> {
        self.imp.control(cmd).await
    }

    /// Shuffle and repeat of the current player (None: unknown/unsupported).
    pub async fn extras(&self) -> (Option<bool>, Option<u8>) {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        return self.imp.extras().await;
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        (None, None)
    }

    /// The playing track's location (MPRIS `xesam:url`, e.g. a `file://`
    /// URI for local players), for lyrics beside the file. None on Windows:
    /// GSMTC doesn't say.
    pub async fn track_url(&self) -> Option<String> {
        #[cfg(target_os = "linux")]
        return self.imp.track_url().await;
        #[cfg(not(target_os = "linux"))]
        None
    }

    /// Open players, and the id of the one being controlled.
    pub fn players(&self) -> (Vec<mira_proto::PlayerInfo>, String) {
        #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
        return self.imp.players();
        #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
        (Vec::new(), String::new())
    }

    /// Control this player from now on (until it closes).
    pub fn select(&self, id: &str) {
        #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
        self.imp.select(id);
        #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
        let _ = id;
    }

    /// Cover bytes for a `NowPlaying::art_key`, if available locally.
    /// Remote (`https://`) keys return `None`; the daemon fetches those itself.
    pub fn art(&self, key: &str) -> Option<Vec<u8>> {
        #[cfg(windows)]
        return self.imp.art(key);
        #[cfg(not(windows))]
        local_art(key)
    }
}

#[cfg_attr(windows, allow(dead_code))]
fn local_art(key: &str) -> Option<Vec<u8>> {
    let path = key.strip_prefix("file://")?;
    let path = percent_decode(path);
    let meta = std::fs::metadata(&path).ok()?;
    if meta.len() > 4 * 1024 * 1024 {
        return None;
    }
    std::fs::read(path).ok()
}

/// `%20` → " " (file:// URIs from players).
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
