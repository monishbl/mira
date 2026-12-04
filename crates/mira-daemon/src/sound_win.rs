//! The soundboard on Windows. There's no driver-free virtual microphone,
//! so "Mira Mic (soundboard)" is an installed virtual audio cable
//! (VB-CABLE, Virtual-Audio-Driver…): clips play into its playback side
//! and the real microphone is forwarded into it too, so apps that pick the
//! cable's microphone side hear both. WASAPI mixes the streams. Clips are
//! decoded with Media Foundation (no ffmpeg needed).

use anyhow::{Context, Result, anyhow, bail};
use mira_platform::pcm::{self, Capture, Decoder, Playback, VirtualCable};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::oneshot;
use tracing::{info, warn};

const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
/// 20 ms of 48 kHz s16 stereo.
const CHUNK: usize = 48_000 / 50 * 4;

/// The soundboard mic: a cable and the real mic forwarded into it.
pub struct Mix {
    pub cable: VirtualCable,
    /// The forward and which mic (endpoint id).
    forward: Option<(Capture, String)>,
}

/// Does this input look like a cable's microphone side (never forwarded:
/// it would feed the cable back into itself)?
pub fn is_cable_input(label: &str) -> bool {
    let l = label.to_lowercase();
    ["cable output", "cable-a output", "cable-b output", "cable-c output", "cable-d output", "voicemeeter", "virtual audio", "virtual cable", "hi-fi cable"]
        .iter()
        .any(|p| l.contains(p))
}

fn forward(mic: &str, cable: &VirtualCable) -> Result<Capture> {
    let play = pcm::play_to(&cable.render_id, RATE, CHANNELS).map_err(|e| anyhow!("{e}"))?;
    pcm::capture_input(Some(mic), RATE, CHANNELS, move |chunk| play.push(chunk.to_vec())).map_err(|e| anyhow!("{e}"))
}

impl Mix {
    /// Finds a cable and forwards `mic` (an input endpoint id) into it.
    /// Blocking.
    pub fn create(mic: Option<String>) -> Result<Self> {
        let cable = pcm::virtual_cables().into_iter().next().ok_or_else(|| anyhow!("{}", pcm::CABLE_HELP))?;
        let mut m = Self { cable, forward: None };
        if let Some(mic) = mic {
            m.follow(mic);
        }
        info!(cable = %m.cable.render, mic = ?m.forward.as_ref().map(|f| &f.1), "soundboard: mixing into the virtual cable");
        Ok(m)
    }

    /// Forwards `mic` instead of the one before. Blocking.
    pub fn follow(&mut self, mic: String) {
        if self.forward.as_ref().is_some_and(|(_, m)| *m == mic) {
            return;
        }
        self.forward = None;
        match forward(&mic, &self.cable) {
            Ok(c) => self.forward = Some((c, mic)),
            Err(e) => warn!("soundboard: can't forward the microphone into {}: {e:#}", self.cable.render),
        }
    }

    pub fn has(&self, mic: &str) -> bool {
        self.forward.as_ref().is_some_and(|(_, m)| m == mic)
    }
}

/// Decodes `file` (from `start_ms`, up to `end_ms` when > 0) to 48 kHz
/// s16le stereo: Ok(pcm) when it fits in `max` bytes, Err(length in ms if
/// known) when it's too long to keep. Blocking.
pub fn decode(file: &Path, start_ms: u64, end_ms: u64, max: usize) -> Result<std::result::Result<Vec<u8>, Option<u64>>> {
    let mut d = Decoder::open(file, start_ms).map_err(|e| anyhow!("{e}"))?;
    let limit = (end_ms > start_ms).then(|| bytes_for(end_ms - start_ms));
    let mut buf = Vec::with_capacity(256 * 1024);
    while let Some(chunk) = d.read().map_err(|e| anyhow!("{e}"))? {
        buf.extend_from_slice(&chunk);
        if let Some(l) = limit
            && buf.len() >= l
        {
            buf.truncate(l);
            break;
        }
        if buf.len() > max {
            let total = d.duration_ms().map(|ms| if end_ms > 0 { ms.min(end_ms) } else { ms });
            return Ok(Err(total.map(|t| t.saturating_sub(start_ms))));
        }
    }
    if buf.is_empty() {
        bail!("Windows couldn't decode it — is it an audio file?");
    }
    Ok(Ok(buf))
}

fn bytes_for(ms: u64) -> usize {
    (ms as usize * RATE as usize / 1000) * 4
}

fn scale(chunk: &[u8], vol: f32) -> Vec<u8> {
    if (vol - 1.0).abs() < 0.001 {
        return chunk.to_vec();
    }
    chunk
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|s| ((i16::from_le_bytes([s[0], s[1]]) as f32 * vol).clamp(-32768.0, 32767.0) as i16).to_le_bytes())
        .collect()
}

/// One clip playing on one or more outputs.
pub struct Job {
    pub file: PathBuf,
    pub start_ms: u64,
    pub end_ms: u64,
    pub volume: f32,
    /// Decoded already, or None: decode while playing.
    pub mem: Option<Arc<[u8]>>,
    /// Output ids or names; None = the default output.
    pub targets: Vec<Option<String>>,
    pub looped: bool,
}

impl Job {
    /// Plays until it ends or `stop`. An error: no output could play it.
    pub async fn run(self, stop: oneshot::Receiver<()>) -> Result<()> {
        let flag = Arc::new(AtomicBool::new(false));
        let f = flag.clone();
        let mut task = tokio::task::spawn_blocking(move || self.play(&f));
        tokio::select! {
            r = &mut task => return r.context("player thread")?,
            _ = stop => flag.store(true, Ordering::Relaxed),
        }
        // Stopped: the thread notices within a chunk; don't wait on it.
        Ok(())
    }

    fn play(self, stop: &AtomicBool) -> Result<()> {
        let mut outs: Vec<Playback> = Vec::new();
        let mut errs = Vec::new();
        for t in &self.targets {
            match pcm::play_paced(t.as_deref().unwrap_or(""), RATE, CHANNELS) {
                Ok(p) => outs.push(p),
                Err(e) => errs.push(e.to_string()),
            }
        }
        if outs.is_empty() {
            bail!("no output: {}", errs.join("; "));
        }
        let vol = self.volume.clamp(0.0, 1.5);
        let send = |outs: &mut Vec<Playback>, chunk: &[u8]| -> bool {
            let data = scale(chunk, vol);
            outs.retain(|p| p.send(data.clone()));
            !outs.is_empty() && !stop.load(Ordering::Relaxed)
        };
        'outer: loop {
            match &self.mem {
                Some(m) => {
                    for c in m.chunks(CHUNK) {
                        if !send(&mut outs, c) {
                            break 'outer;
                        }
                    }
                }
                None => {
                    let mut d = Decoder::open(&self.file, self.start_ms).map_err(|e| anyhow!("{e}"))?;
                    let mut left = (self.end_ms > self.start_ms).then(|| bytes_for(self.end_ms - self.start_ms));
                    while let Some(c) = d.read().map_err(|e| anyhow!("{e}"))? {
                        let c = match left.as_mut() {
                            Some(0) => break,
                            Some(l) => {
                                let n = c.len().min(*l);
                                *l -= n;
                                c[..n].to_vec()
                            }
                            None => c,
                        };
                        for part in c.chunks(CHUNK) {
                            if !send(&mut outs, part) {
                                break 'outer;
                            }
                        }
                    }
                }
            }
            if !self.looped {
                break;
            }
        }
        if stop.load(Ordering::Relaxed) {
            return Ok(()); // dropping the players cuts the sound
        }
        for p in outs {
            p.finish();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn cable_mics_are_never_forwarded() {
        assert!(super::is_cable_input("CABLE Output (VB-Audio Virtual Cable)"));
        assert!(!super::is_cable_input("Microphone (Realtek(R) Audio)"));
    }

    #[test]
    fn scales_volume() {
        let pcm: Vec<u8> = [1000i16, -1000].iter().flat_map(|s| s.to_le_bytes()).collect();
        let half = super::scale(&pcm, 0.5);
        assert_eq!(i16::from_le_bytes([half[0], half[1]]), 500);
    }
}
