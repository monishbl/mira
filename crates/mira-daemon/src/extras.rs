//! Music extras for the phone's player: shuffle/repeat/liked state, lyrics
//! (LRCLIB, looked up when the song changes) and live audio levels of what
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
        loop {
            let np = np_rx.borrow_and_update().clone();
            refresh_extras(&h).await;
            let key = np.as_ref().map(|n| format!("{}\u{1f}{}", n.title, n.artist)).unwrap_or_default();
            if key != last_key && np.as_ref().is_some_and(|n| !n.title.is_empty()) {
                last_key = key.clone();
                let n = np.clone().unwrap();
                let hh = h.clone();
                tokio::spawn(async move {
                    let (synced, lines) = fetch_lyrics(&hh.http, &n.title, &n.artist, &n.album, n.length_ms).await.unwrap_or((false, vec![]));
                    hh.lyrics.send_replace(Some((key, synced, lines)));
                });
            }
            tokio::select! {
                r = np_rx.changed() => if r.is_err() { return },
                _ = h.extras_refresh.notified() => {}
            }
        }
    });
    // Levels, while someone watches.
    let h = hub.clone();
    tokio::spawn(async move {
        loop {
            if h.levels_watchers.load(Relaxed) == 0 {
                tokio::time::sleep(Duration::from_millis(300)).await;
                continue;
            }
            if let Err(e) = run_levels(&h).await {
                warn!("levels: {e:#}");
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
    });
}

pub async fn refresh_extras(hub: &Hub) {
    let Some(media) = hub.media.as_ref() else { return };
    let (shuffle, repeat) = media.extras().await;
    let spotify = media.now_playing().borrow().as_ref().is_some_and(|n| n.player.to_lowercase().contains("spotify"));
    let liked = if spotify { hub.spotify.liked(hub).await } else { None };
    hub.extras.send_if_modified(|old| {
        let new = (shuffle, repeat, liked);
        let changed = *old != new;
        *old = new;
        changed
    });
}

// ---- lyrics -------------------------------------------------------------------------------

async fn fetch_lyrics(http: &reqwest::Client, title: &str, artist: &str, album: &str, length_ms: Option<u64>) -> anyhow::Result<(bool, Vec<LyricLine>)> {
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
        return (true, parse_lrc(s));
    }
    let plain = v["plainLyrics"].as_str().unwrap_or_default();
    (false, plain.lines().map(|l| LyricLine { ms: 0, text: l.trim().to_string() }).collect())
}

/// "[01:23.45] text" → (83450 ms, "text").
pub fn parse_lrc(s: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for line in s.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix('[') else { continue };
        let Some((stamp, text)) = rest.split_once(']') else { continue };
        let Some((m, sec)) = stamp.split_once(':') else { continue };
        let (Ok(m), Ok(sec)) = (m.parse::<u64>(), sec.parse::<f64>()) else { continue };
        out.push(LyricLine { ms: m * 60_000 + (sec * 1000.0) as u64, text: text.trim().to_string() });
    }
    out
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
    #[test]
    fn lrc() {
        let l = super::parse_lrc("[00:12.30] Hello\n[01:02.00]World\nnot a line");
        assert_eq!(l.len(), 2);
        assert_eq!((l[0].ms, l[0].text.as_str()), (12_300, "Hello"));
        assert_eq!(l[1].ms, 62_000);
    }

    #[test]
    fn goertzel_finds_the_tone() {
        let x: Vec<f32> = (0..735).map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 22050.0).sin()).collect();
        assert!(super::goertzel(&x, 440.0) > 50.0 * super::goertzel(&x, 2000.0));
    }
}
