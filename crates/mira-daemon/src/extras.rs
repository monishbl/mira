//! Music extras for the phone's player: shuffle/repeat/liked state, lyrics
//! (local first, see lyrics.rs; looked up when the song changes) and live audio levels of what
//! the PC plays (for visualizers; only while a phone watches).

use crate::hub::Hub;
use mira_proto::LyricLine;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tracing::{debug, warn};

/// (shuffle, repeat, liked).
pub type Extras = (Option<bool>, Option<u8>, Option<bool>);

/// ("title\u{1f}artist", synced, lines).
pub type Lyrics = (String, bool, Vec<LyricLine>);

pub fn spawn(hub: Arc<Hub>) {
    let Some(media) = hub.media.as_ref() else { return };
    let mut np_rx = media.now_playing();
    // Extras and lyrics follow the song.
    let h = hub.clone();
    tokio::spawn(async move {
        let mut last_key = String::new();
        let mut fresh = true;
        let mut phones = crate::dev::phones();
        let mut lookup: Option<tokio::task::JoinHandle<()>> = None;
        loop {
            let np = np_rx.borrow_and_update().clone();
            refresh_extras(&h, std::mem::take(&mut fresh)).await;
            let key = song_key(np.as_ref());
            // Lite mode: no lookups (LRCLIB, file scans) on a small PC.
            if key != last_key && np.as_ref().is_some_and(|n| !n.title.is_empty()) && !crate::perf::lite() {
                last_key = key.clone();
                // A slow lookup (LRCLIB, a big file) for the song before
                // must not land after this one's; stop it outright.
                if let Some(old) = lookup.take() {
                    old.abort();
                }
                let n = np.clone().unwrap();
                // The file is fixed now, for this song: asked later, MPRIS
                // might already be on the next one.
                let m = h.media.as_ref().expect("checked at spawn");
                let url = m.track_url().await;
                let now = m.now_playing();
                let hh = h.clone();
                lookup = Some(tokio::spawn(async move {
                    let (synced, lines) = find_lyrics(&hh, &n, url.as_deref()).await;
                    publish_if_current(&hh.lyrics, &now, (key, synced, lines));
                }));
            }
            tokio::select! {
                r = np_rx.changed() => if r.is_err() { return },
                _ = h.extras_refresh.notified() => fresh = true,
                // A phone came: is this song a favourite?
                Ok(()) = phones.changed() => {}
            }
        }
    });
    // Levels, while someone watches.
    let h = hub.clone();
    tokio::spawn(async move {
        loop {
            // Armed before the count is read, so a watcher arriving in
            // between still wakes this (no 300 ms polling while idle).
            let woken = h.watch_wake.notify.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            // Lite mode: no visualizer (a capture stream and an FFT ~30
            // times a second).
            if h.levels_watchers.load(Relaxed) == 0 || crate::perf::lite() {
                woken.await;
                continue;
            }
            if let Err(e) = run_levels(&h).await {
                warn!("levels: {e:#}");
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
    });
}

pub async fn refresh_extras(hub: &Hub, fresh: bool) {
    let Some(media) = hub.media.as_ref() else { return };
    let (shuffle, repeat) = media.extras().await;
    let player = media.now_playing().borrow().as_ref().map(|n| n.player.clone()).unwrap_or_default();
    // Asked once per song (the position alone brings us here every 2 s), and
    // again after a change or a minute, in case it was changed elsewhere.
    static LIKED: std::sync::Mutex<Option<(String, std::time::Instant, Option<bool>)>> = std::sync::Mutex::new(None);
    let song = { let np = media.now_playing(); let k = song_key(np.borrow().as_ref()); format!("{player}\u{1f}{k}") };
    let known = LIKED.lock().unwrap().as_ref().filter(|(k, at, _)| !fresh && *k == song && at.elapsed() < Duration::from_secs(60)).map(|(_, _, l)| *l);
    let liked = match known {
        Some(l) => l,
        None if player.is_empty() || *crate::dev::phones().borrow() == 0 => None,
        None => {
            let l = crate::feeds::music::liked(hub, &player).await;
            *LIKED.lock().unwrap() = Some((song, std::time::Instant::now(), l));
            l
        }
    };
    hub.extras.send_if_modified(|old| {
        let new = (shuffle, repeat, liked);
        let changed = *old != new;
        *old = new;
        changed
    });
}

// ---- lyrics -------------------------------------------------------------------------------

fn song_key(np: Option<&mira_proto::NowPlaying>) -> String {
    np.map(|n| format!("{}\u{1f}{}", n.title, n.artist)).unwrap_or_default()
}

/// Publishes lyrics only if their song is still the one playing: the check
/// runs inside the send so nothing slips between it and the write. Abort
/// alone isn't enough, since a lookup can finish just as the song changes.
fn publish_if_current(tx: &tokio::sync::watch::Sender<Option<Lyrics>>, now: &tokio::sync::watch::Receiver<Option<mira_proto::NowPlaying>>, lyrics: Lyrics) -> bool {
    tx.send_if_modified(|cur| {
        if song_key(now.borrow().as_ref()) != lyrics.0 {
            return false;
        }
        *cur = Some(lyrics);
        true
    })
}

/// Local first (see crate::lyrics): Cider's own, a file beside the song,
/// then LRCLIB. `url` is the song's file as captured when the
/// lookup started.
async fn find_lyrics(hub: &Hub, n: &mira_proto::NowPlaying, url: Option<&str>) -> (bool, Vec<LyricLine>) {
    use crate::lyrics::Source;
    use futures::FutureExt;
    let cider = n.player.to_ascii_lowercase().contains("cider");
    let file = url.and_then(crate::lyrics::file_of).filter(|p| p.is_file());
    let order = crate::lyrics::order(cider, file.is_some());
    let token = hub.config.borrow().integrations.music.as_ref().and_then(|m| m.cider.clone()).unwrap_or_default();
    let found = crate::lyrics::first(&order, |s| match s {
        Source::Cider => crate::feeds::services::cider_lyrics(hub, &token).boxed(),
        Source::Local => {
            let f = file.clone();
            async move { tokio::task::spawn_blocking(move || f.and_then(|f| crate::lyrics::local(&f))).await.ok().flatten() }.boxed()
        }
        Source::Lrclib => async { fetch_lyrics(&hub.http, &n.title, &n.artist, &n.album, n.length_ms).await.ok() }.boxed(),
    })
    .await;
    match found {
        Some((src, synced, lines)) => {
            debug!(?src, "lyrics");
            (synced, lines)
        }
        None => (false, vec![]),
    }
}

async fn fetch_lyrics(http: &crate::net::Net, title: &str, artist: &str, album: &str, length_ms: Option<u64>) -> anyhow::Result<(bool, Vec<LyricLine>)> {
    let mut q = vec![("track_name", title.to_string()), ("artist_name", artist.to_string())];
    if !album.is_empty() {
        q.push(("album_name", album.to_string()));
    }
    if let Some(l) = length_ms {
        q.push(("duration", (l / 1000).to_string()));
    }
    let r = http.get("https://lrclib.net/api/get").query(&q).header("User-Agent", "Mira (https://github.com/monishbl/mira)").send().await?;
    if r.status() == reqwest::StatusCode::NOT_FOUND {
        // Without album/duration the match is looser; try once more.
        let r = http
            .get("https://lrclib.net/api/search")
            .query(&[("track_name", title), ("artist_name", artist)])
            .header("User-Agent", "Mira (https://github.com/monishbl/mira)")
            .send()
            .await?;
        let v: serde_json::Value = r.error_for_status()?.json().await?;
        return Ok(v.as_array().and_then(|a| a.first()).map(parse).unwrap_or((false, vec![])));
    }
    let v: serde_json::Value = r.error_for_status()?.json().await?;
    Ok(parse(&v))
}

fn parse(v: &serde_json::Value) -> (bool, Vec<LyricLine>) {
    if let Some(s) = v["syncedLyrics"].as_str().filter(|s| !s.trim().is_empty()) {
        return (true, crate::lyrics::parse_lrc(s));
    }
    let plain = v["plainLyrics"].as_str().unwrap_or_default();
    (false, plain.lines().map(|l| LyricLine { ms: 0, text: l.trim().to_string() }).collect())
}

// ---- levels -------------------------------------------------------------------------------

const RATE: usize = 22_050;
const FRAME: usize = RATE / 30; // ~33 ms
const BANDS: usize = 16;

async fn run_levels(hub: &Hub) -> anyhow::Result<()> {
    if !cfg!(target_os = "linux") {
        anyhow::bail!("audio levels aren't supported on this OS yet");
    }
    let mut child = tokio::process::Command::new("parec")
        .args(["-d", "@DEFAULT_MONITOR@", "--raw", "--format=s16le", "--rate=22050", "--channels=1", "--latency-msec=30"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut out = child.stdout.take().ok_or_else(|| anyhow::anyhow!("parec has no stdout"))?;
    let mut buf = vec![0u8; FRAME * 2];
    let mut smooth = [0f32; BANDS];
    let freqs: Vec<f32> = (0..BANDS).map(|i| 40.0 * (8000.0f32 / 40.0).powf(i as f32 / (BANDS - 1) as f32)).collect();
    while hub.levels_watchers.load(Relaxed) > 0 {
        out.read_exact(&mut buf).await?;
        let samples: Vec<f32> = buf.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        let mut bands = Vec::with_capacity(BANDS);
        for (i, f) in freqs.iter().enumerate() {
            let p = goertzel(&samples, *f);
            // dB-ish, 0..1, falling slower than rising.
            let level = ((p.max(1e-9).log10() * 10.0 + 30.0) / 45.0).clamp(0.0, 1.0);
            smooth[i] = if level > smooth[i] { level } else { smooth[i] * 0.8 + level * 0.2 };
            bands.push((smooth[i] * 255.0) as u8);
        }
        let _ = hub.levels.send(bands);
    }
    debug!("levels stopped");
    Ok(())
}

/// Power of [f] Hz in [x] (one bin of a DFT, cheaply).
fn goertzel(x: &[f32], f: f32) -> f32 {
    let w = 2.0 * std::f32::consts::PI * f / RATE as f32;
    let c = 2.0 * w.cos();
    let (mut s1, mut s2) = (0f32, 0f32);
    for &v in x {
        let s0 = v + c * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    (s1 * s1 + s2 * s2 - c * s1 * s2) / x.len() as f32
}

#[cfg(test)]
mod tests {
    /// Lyrics found for a song that's no longer playing are dropped, not
    /// written over the current song's.
    #[test]
    fn stale_lyrics_are_ignored() {
        use mira_proto::{LyricLine, NowPlaying};
        use tokio::sync::watch;
        let song = |t: &str| NowPlaying { title: t.into(), artist: "A".into(), ..Default::default() };
        let (np_tx, np_rx) = watch::channel(Some(song("Old")));
        let lyrics = watch::Sender::new(None);
        let line = |t: &str| vec![LyricLine { ms: 0, text: t.into() }];
        let old_key = super::song_key(Some(&song("Old")));
        np_tx.send_replace(Some(song("New")));
        let new_key = super::song_key(Some(&song("New")));
        assert!(super::publish_if_current(&lyrics, &np_rx, (new_key.clone(), false, line("new"))));
        // The old song's lookup finishes late.
        assert!(!super::publish_if_current(&lyrics, &np_rx, (old_key, false, line("old"))));
        assert_eq!(lyrics.borrow().as_ref().unwrap().0, new_key);
        assert_eq!(lyrics.borrow().as_ref().unwrap().2[0].text, "new");
    }

    #[test]
    fn goertzel_finds_the_tone() {
        let x: Vec<f32> = (0..735).map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 22050.0).sin()).collect();
        assert!(super::goertzel(&x, 440.0) > 50.0 * super::goertzel(&x, 2000.0));
    }
}
