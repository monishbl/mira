//! Radio without an external player: the station's stream is fetched with
//! Mira's HTTP client, decoded with symphonia (MP3, AAC/ADTS, Ogg Vorbis,
//! FLAC) and played on the default output with rodio (WASAPI on Windows).
//! Used on Windows, where mpv usually isn't installed.

use anyhow::{Context, Result, anyhow};
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

/// A playing stream. Dropping it (or [Player::stop]) stops it.
pub struct Player {
    stop: Arc<AtomicBool>,
    /// Set when playback ended: Ok(()) when stopped, Err when it failed.
    done: Arc<Mutex<Option<Result<(), String>>>>,
}

impl Player {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// None while playing; Some(true) if it ended cleanly, Some(false) on error.
    pub fn ended(&self) -> Option<bool> {
        self.done.lock().unwrap().as_ref().map(|r| r.is_ok())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts playing `url` (http/https).
pub fn play(http: &crate::net::Net, url: &str) -> Result<Player> {
    if url.to_ascii_lowercase().split('?').next().unwrap_or("").ends_with(".m3u8") {
        anyhow::bail!("this station streams as HLS, which needs mpv on this PC (mpv.io)");
    }
    let stop = Arc::new(AtomicBool::new(false));
    let done = Arc::new(Mutex::new(None));
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(64);
    // Network side: async, feeding chunks to the decoder thread.
    let (http2, url2) = (http.clone(), url.to_string());
    let stop_net = stop.clone();
    tokio::spawn(async move {
        // A playlist (.pls / .m3u) names the stream.
        let lower = url2.to_ascii_lowercase();
        let url = if lower.ends_with(".pls") || lower.ends_with(".m3u") {
            let Ok(t) = async { http2.get(&url2).send().await?.text().await }.await else { return };
            match first_stream(&t) {
                Some(u) => u,
                None => return,
            }
        } else {
            url2
        };
        let req = http2.get(&url).header("Icy-MetaData", "0");
        let Ok(mut r) = req.send().await.and_then(|r| r.error_for_status()) else { return };
        while !stop_net.load(Ordering::Relaxed) {
            match r.chunk().await {
                Ok(Some(c)) => {
                    let tx = tx.clone();
                    // A full queue means the player is ahead: wait off the runtime.
                    if tokio::task::spawn_blocking(move || tx.send(c.to_vec())).await.map_or(true, |r| r.is_err()) {
                        break;
                    }
                }
                _ => break,
            }
        }
    });
    let hint = url.rsplit('/').next().and_then(|f| f.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase());
    let (s, d) = (stop.clone(), done.clone());
    std::thread::Builder::new().name("radio".into()).spawn(move || {
        let r = run(Chunks { rx: Mutex::new(rx), buf: Vec::new(), at: 0 }, hint.as_deref(), &s).map_err(|e| format!("{e:#}"));
        if let Err(e) = &r {
            tracing::warn!("radio: {e}");
        }
        *d.lock().unwrap() = Some(r);
    })?;
    Ok(Player { stop, done })
}

/// The first http(s) stream a .pls or .m3u playlist names.
fn first_stream(playlist: &str) -> Option<String> {
    playlist.lines().find_map(|l| {
        let l = l.trim();
        let u = l.split_once('=').filter(|(k, _)| k.to_ascii_lowercase().starts_with("file")).map_or(l, |(_, v)| v.trim());
        (u.starts_with("http://") || u.starts_with("https://")).then(|| u.to_string())
    })
}

/// The network chunks as a byte stream.
struct Chunks {
    // A Mutex only so the stream is Sync, as symphonia wants.
    rx: Mutex<mpsc::Receiver<Vec<u8>>>,
    buf: Vec<u8>,
    at: usize,
}

impl Read for Chunks {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.at >= self.buf.len() {
            match self.rx.get_mut().unwrap().recv_timeout(std::time::Duration::from_secs(15)) {
                Ok(b) => (self.buf, self.at) = (b, 0),
                Err(_) => return Ok(0), // stream ended or stalled
            }
        }
        let n = out.len().min(self.buf.len() - self.at);
        out[..n].copy_from_slice(&self.buf[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// Decodes `src` and hands the samples to `sink` (interleaved f32, with
/// channels and rate) until the stream ends or `stop` is set.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn decode(src: impl Read + Send + Sync + 'static, hint: Option<&str>, stop: &AtomicBool, mut sink: impl FnMut(u16, u32, Vec<f32>)) -> Result<()> {
    use symphonia::core::{audio::SampleBuffer, codecs::DecoderOptions, errors::Error, formats::FormatOptions, io::*, meta::MetadataOptions, probe::Hint};
    let mss = MediaSourceStream::new(Box::new(ReadOnlySource::new(src)), Default::default());
    let mut h = Hint::new();
    if let Some(e) = hint {
        h.with_extension(e);
    }
    let probed = symphonia::default::get_probe()
        .format(&h, mss, &FormatOptions::default(), &MetadataOptions::default())
        .context("unknown stream format")?;
    let mut format = probed.format;
    let track = format.default_track().ok_or_else(|| anyhow!("no audio in the stream"))?;
    let id = track.id;
    let mut dec = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).context("unsupported codec")?;
    let mut buf: Option<SampleBuffer<f32>> = None;
    while !stop.load(Ordering::Relaxed) {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(Error::IoError(_)) => return Ok(()), // the stream ended
            Err(Error::ResetRequired) => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if packet.track_id() != id {
            continue;
        }
        match dec.decode(&packet) {
            Ok(audio) => {
                let spec = *audio.spec();
                let b = buf.get_or_insert_with(|| SampleBuffer::new(audio.capacity() as u64, spec));
                if b.capacity() < audio.capacity() * spec.channels.count() {
                    *b = SampleBuffer::new(audio.capacity() as u64, spec);
                }
                b.copy_interleaved_ref(audio);
                sink(spec.channels.count() as u16, spec.rate, b.samples().to_vec());
            }
            Err(Error::DecodeError(_)) => continue, // a bad frame: skip it
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

#[cfg(windows)]
fn run(src: Chunks, hint: Option<&str>, stop: &AtomicBool) -> Result<()> {
    let (_stream, handle) = rodio::OutputStream::try_default().context("no sound output")?;
    let sink = rodio::Sink::try_new(&handle)?;
    decode(src, hint, stop, |ch, rate, samples| {
        // Keep about a second queued: enough against network jitter.
        while sink.len() > 24 && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        sink.append(rodio::buffer::SamplesBuffer::new(ch, rate, samples));
    })?;
    if !stop.load(Ordering::Relaxed) {
        sink.sleep_until_end();
    }
    Ok(())
}

#[cfg(not(windows))]
fn run(_src: Chunks, _hint: Option<&str>, _stop: &AtomicBool) -> Result<()> {
    anyhow::bail!("the built-in player is for Windows; install mpv")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real station's bytes (`MIRA_RADIO_SAMPLE=file`): MP3 / AAC streams.
    #[test]
    #[ignore]
    fn decodes_a_recorded_station() {
        let f = std::env::var("MIRA_RADIO_SAMPLE").unwrap();
        let hint = f.rsplit_once('.').map(|(_, e)| e.to_string());
        let stop = AtomicBool::new(false);
        let (mut got, mut fmt) = (0, (0, 0));
        decode(std::fs::File::open(&f).unwrap(), hint.as_deref(), &stop, |ch, r, s| {
            fmt = (ch, r);
            got += s.len();
        })
        .unwrap();
        eprintln!("{f}: {got} samples, {fmt:?}");
        assert!(got > 44_100, "under a second of audio");
    }

    /// Plays a live station for a few seconds (needs a sound output and
    /// the internet; Windows only).
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn plays_a_live_station() {
        let http = crate::net::Net::new(reqwest::Client::builder()).unwrap();
        let p = play(&http, "https://stream.live.vc.bbcmedia.co.uk/bbc_world_service").unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(8)).await;
        assert_eq!(p.ended(), None, "stopped early: {:?}", p.done.lock().unwrap());
        p.stop();
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        assert_eq!(p.ended(), Some(true));
    }

    #[test]
    fn playlists_name_their_stream() {
        assert_eq!(first_stream("[playlist]\nNumberOfEntries=1\nFile1=http://a.example/live\n").as_deref(), Some("http://a.example/live"));
        assert_eq!(first_stream("#EXTM3U\n#EXTINF:-1,x\nhttps://b.example/s.mp3\n").as_deref(), Some("https://b.example/s.mp3"));
        assert_eq!(first_stream("nothing"), None);
    }

    /// A WAV made in memory decodes to its samples.
    #[test]
    fn decodes_a_stream() {
        let (rate, n) = (8000u32, 800usize);
        let mut w = Vec::new();
        let data = (n * 2) as u32;
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + data).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes()); // PCM
        w.extend_from_slice(&1u16.to_le_bytes()); // mono
        w.extend_from_slice(&rate.to_le_bytes());
        w.extend_from_slice(&(rate * 2).to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&data.to_le_bytes());
        for i in 0..n {
            w.extend_from_slice(&(((i as f32 / 10.0).sin() * 8000.0) as i16).to_le_bytes());
        }
        let stop = AtomicBool::new(false);
        let mut got = 0;
        decode(std::io::Cursor::new(w), Some("wav"), &stop, |ch, r, s| {
            assert_eq!((ch, r), (1, rate));
            got += s.len();
        })
        .unwrap();
        assert_eq!(got, n);
    }
}
