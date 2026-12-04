//! Audio on Linux without PipeWire or PulseAudio: plain ALSA through
//! `amixer` (alsa-utils). One output (Master / PCM / Speaker…) and one
//! input (Capture / Mic) per sound card; no per-app mixer, no default
//! switching (ALSA's default device is fixed in asound.conf). There are no
//! change events to listen to, so the mixer is re-read every few seconds
//! and right after Mira changes it.
//!
//! [Linux] picks this or PipeWire / PulseAudio ([super::audio::Pactl]) at
//! start.

use crate::{PlatformError, Result};
use mira_proto::{AudioState, AudioStream};
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::{Notify, watch};

/// How often the mixer is re-read (nothing announces changes).
const POLL: Duration = Duration::from_secs(5);

/// One `Simple mixer control` from `amixer scontents`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Control {
    pub name: String,
    pub index: u32,
    pub pvolume: bool,
    pub cvolume: bool,
    pub pswitch: bool,
    pub cswitch: bool,
    /// Average of the channels' percentages, 0..1.
    pub playback: Option<f32>,
    pub capture: Option<f32>,
    /// Some channel is switched on ([on]).
    pub playback_on: Option<bool>,
    pub capture_on: Option<bool>,
}

/// Parses `amixer -c N scontents`.
pub fn parse_scontents(out: &str) -> Vec<Control> {
    let mut v: Vec<Control> = Vec::new();
    // Running sums per control: (playback pct sum, n, capture sum, n).
    let mut sums: Vec<(f32, u32, f32, u32)> = Vec::new();
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("Simple mixer control '") {
            let (name, idx) = rest.rsplit_once("',").unwrap_or((rest.trim_end_matches('\''), "0"));
            v.push(Control { name: name.to_string(), index: idx.trim().parse().unwrap_or(0), ..Default::default() });
            sums.push(Default::default());
            continue;
        }
        let (Some(c), Some(s)) = (v.last_mut(), sums.last_mut()) else { continue };
        let t = line.trim();
        if let Some(caps) = t.strip_prefix("Capabilities:") {
            for cap in caps.split_whitespace() {
                match cap {
                    "pvolume" | "volume" => c.pvolume = true,
                    "cvolume" => c.cvolume = true,
                    "pswitch" | "switch" => c.pswitch = true,
                    "cswitch" => c.cswitch = true,
                    _ => {}
                }
            }
            continue;
        }
        // "Front Left: Playback 50 [57%] [-20.00dB] [on]", "Mono: Capture [off]".
        let Some((_, vals)) = t.split_once(": ") else { continue };
        let playback = vals.starts_with("Playback");
        let capture = vals.starts_with("Capture");
        if !playback && !capture {
            continue;
        }
        let pct = vals.split('[').filter_map(|p| p.split(']').next()).find_map(|p| p.strip_suffix('%')?.parse::<f32>().ok());
        let on = if vals.contains("[on]") { Some(true) } else if vals.contains("[off]") { Some(false) } else { None };
        if playback {
            if let Some(p) = pct {
                s.0 += p;
                s.1 += 1;
            }
            if let Some(o) = on {
                c.playback_on = Some(c.playback_on.unwrap_or(false) || o);
            }
        } else {
            if let Some(p) = pct {
                s.2 += p;
                s.3 += 1;
            }
            if let Some(o) = on {
                c.capture_on = Some(c.capture_on.unwrap_or(false) || o);
            }
        }
    }
    for (c, s) in v.iter_mut().zip(sums) {
        c.playback = (s.1 > 0).then(|| s.0 / s.1 as f32 / 100.0);
        c.capture = (s.3 > 0).then(|| s.2 / s.3 as f32 / 100.0);
    }
    v
}

/// Cards in `/proc/asound/cards`: (index, name).
pub fn parse_cards(text: &str) -> Vec<(u32, String)> {
    text.lines()
        .filter_map(|l| {
            let t = l.trim_start();
            let (n, rest) = t.split_once(' ')?;
            let n: u32 = n.parse().ok()?;
            let name = rest.split_once(" - ").map(|(_, d)| d.trim()).unwrap_or(rest.trim());
            Some((n, name.to_string()))
        })
        .collect()
}

/// The control a card's volume is (output, input).
pub fn pick(controls: &[Control]) -> (Option<&Control>, Option<&Control>) {
    const OUT: &[&str] = &["Master", "PCM", "Speaker", "Headphone", "Digital", "Line Out"];
    const IN: &[&str] = &["Capture", "Mic", "Internal Mic", "Digital Capture", "ADC"];
    let out = OUT.iter().find_map(|n| controls.iter().find(|c| c.name == *n && c.index == 0 && c.pvolume)).or_else(|| controls.iter().find(|c| c.pvolume && c.playback.is_some()));
    let inp = IN.iter().find_map(|n| controls.iter().find(|c| c.name == *n && c.index == 0 && c.cvolume)).or_else(|| controls.iter().find(|c| c.cvolume && c.capture.is_some()));
    (out, inp)
}

/// Ids: `out:alsa:<card>:<control>` / `in:alsa:<card>:<control>`.
pub fn build(cards: &[(u32, String, Vec<Control>)], default_card: u32) -> AudioState {
    let mut st = AudioState::default();
    for (n, name, controls) in cards {
        let (o, i) = pick(controls);
        if let Some(c) = o {
            st.outputs.push(AudioStream {
                id: format!("out:alsa:{n}:{}", c.name),
                label: name.clone(),
                volume: c.playback.unwrap_or(0.0),
                mute: c.playback_on == Some(false),
                is_default: *n == default_card,
            });
        }
        if let Some(c) = i {
            st.inputs.push(AudioStream {
                id: format!("in:alsa:{n}:{}", c.name),
                label: format!("{name} (mic)"),
                volume: c.capture.unwrap_or(0.0),
                mute: c.capture_on == Some(false),
                is_default: *n == default_card,
            });
        }
    }
    st
}

/// ALSA's default card: `ALSA_CARD` (a number), else the first card.
fn default_card(cards: &[(u32, String)]) -> u32 {
    std::env::var("ALSA_CARD").ok().and_then(|c| c.parse().ok()).or_else(|| cards.first().map(|c| c.0)).unwrap_or(0)
}

async fn amixer(args: &[&str]) -> Result<String> {
    let o = Command::new("amixer").args(args).stdin(std::process::Stdio::null()).output().await?;
    if !o.status.success() {
        return Err(PlatformError::Other(format!("amixer: {}", String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("failed"))));
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

async fn read() -> Result<AudioState> {
    let cards = parse_cards(&tokio::fs::read_to_string("/proc/asound/cards").await.unwrap_or_default());
    let mut all = Vec::new();
    for (n, name) in &cards {
        let Ok(out) = amixer(&["-c", &n.to_string(), "scontents"]).await else { continue };
        all.push((*n, name.clone(), parse_scontents(&out)));
    }
    Ok(build(&all, default_card(&cards)))
}

/// Is plain ALSA usable here (amixer and a sound card)?
pub fn available() -> bool {
    crate::desktop::which("amixer") && std::fs::read_to_string("/proc/asound/cards").is_ok_and(|c| !parse_cards(&c).is_empty())
}

pub struct Alsa {
    state: watch::Receiver<AudioState>,
    kick: std::sync::Arc<Notify>,
}

impl Alsa {
    pub async fn start() -> Result<Self> {
        if !available() {
            return Err(PlatformError::Unsupported("audio (no PipeWire, PulseAudio or ALSA mixer)"));
        }
        let (tx, rx) = watch::channel(read().await.unwrap_or_default());
        let kick = std::sync::Arc::new(Notify::new());
        let k = kick.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(POLL) => {}
                    _ = k.notified() => {}
                }
                if tx.is_closed() {
                    return;
                }
                if let Ok(st) = read().await {
                    tx.send_if_modified(|old| std::mem::replace(old, st.clone()) != st);
                }
            }
        });
        Ok(Self { state: rx, kick })
    }

    pub fn state(&self) -> watch::Receiver<AudioState> {
        self.state.clone()
    }

    /// (card, control, playback?) for a target.
    fn resolve(&self, target: &str) -> Result<(String, String, bool)> {
        let st = self.state.borrow();
        let id = match target {
            "out:default" => st.outputs.iter().find(|s| s.is_default).or(st.outputs.first()).map(|s| s.id.clone()),
            "in:default" => st.inputs.iter().find(|s| s.is_default).or(st.inputs.first()).map(|s| s.id.clone()),
            t => Some(t.to_string()),
        }
        .ok_or_else(|| PlatformError::Other(format!("no ALSA device for `{target}`")))?;
        let (dir, rest) = id.split_once(":alsa:").ok_or_else(|| PlatformError::Other(format!("not an ALSA device: `{target}` (no per-app volume without PipeWire/PulseAudio)")))?;
        let (card, control) = rest.split_once(':').ok_or_else(|| PlatformError::Other(format!("odd ALSA id `{id}`")))?;
        Ok((card.to_string(), control.to_string(), dir == "out"))
    }

    pub async fn set_volume(&self, target: &str, volume: f32) -> Result<()> {
        let (card, control, _) = self.resolve(target)?;
        let pct = format!("{}%", (volume.clamp(0.0, 1.0) * 100.0).round() as i32);
        amixer(&["-q", "-c", &card, "sset", &control, &pct]).await?;
        self.kick.notify_one();
        Ok(())
    }

    pub async fn set_mute(&self, target: &str, mute: Option<bool>) -> Result<()> {
        let (card, control, out) = self.resolve(target)?;
        let arg = match (mute, out) {
            (Some(true), true) => "mute",
            (Some(false), true) => "unmute",
            (Some(true), false) => "nocap",
            (Some(false), false) => "cap",
            (None, _) => "toggle",
        };
        amixer(&["-q", "-c", &card, "sset", &control, arg]).await?;
        self.kick.notify_one();
        Ok(())
    }
}

/// PipeWire / PulseAudio, or plain ALSA when neither is on this PC.
pub enum Linux {
    Pulse(super::audio::Pactl),
    Alsa(Alsa),
}

/// Which sound server this session has: "pipewire", "pulseaudio" or
/// "alsa" (none: plain ALSA).
pub fn server() -> &'static str {
    let rt = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
    let has = |n: &str| rt.as_ref().is_some_and(|d| d.join(n).exists());
    if has("pipewire-0") {
        "pipewire"
    } else if has("pulse/native") || std::env::var_os("PULSE_SERVER").is_some() {
        "pulseaudio"
    } else if crate::desktop::which("pipewire") {
        "pipewire" // installed, not up yet (login): it will be
    } else if crate::desktop::which("pulseaudio") {
        "pulseaudio"
    } else {
        "alsa"
    }
}

/// The Pulse-protocol server when one answers ("pipewire" unless only
/// PulseAudio's socket is there).
pub fn server_or_pulse() -> &'static str {
    match server() {
        "pulseaudio" => "pulseaudio",
        _ => "pipewire",
    }
}

/// See [crate::audio::jack].
pub fn jack() -> Option<&'static str> {
    let running = |names: &[&str]| {
        std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
            std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| names.contains(&c.trim()))
        })
    };
    if running(&["jackd", "jackdbus"]) {
        return Some("jackd");
    }
    let pw_jack = ["/usr/lib/pipewire-0.3/jack/libjack.so.0", "/usr/lib64/pipewire-0.3/jack/libjack.so.0", "/usr/lib/x86_64-linux-gnu/pipewire-0.3/jack/libjack.so.0", "/usr/lib/aarch64-linux-gnu/pipewire-0.3/jack/libjack.so.0"];
    if crate::desktop::which("pw-jack") || pw_jack.iter().any(|p| std::path::Path::new(p).exists()) {
        return Some("pipewire-jack");
    }
    None
}

impl Linux {
    pub async fn start() -> Result<Self> {
        if server() == "alsa" && available() {
            return Ok(Linux::Alsa(Alsa::start().await?));
        }
        match super::audio::Pactl::start().await {
            Ok(p) => Ok(Linux::Pulse(p)),
            Err(e) if available() => {
                tracing::info!(%e, "no PipeWire/PulseAudio client; using ALSA's mixer");
                Ok(Linux::Alsa(Alsa::start().await?))
            }
            Err(e) => Err(e),
        }
    }

    pub fn is_pulse(&self) -> bool {
        matches!(self, Linux::Pulse(_))
    }

    pub fn state(&self) -> watch::Receiver<AudioState> {
        match self {
            Linux::Pulse(p) => p.state(),
            Linux::Alsa(a) => a.state(),
        }
    }

    pub async fn set_volume(&self, target: &str, volume: f32) -> Result<()> {
        match self {
            Linux::Pulse(p) => p.set_volume(target, volume).await,
            Linux::Alsa(a) => a.set_volume(target, volume).await,
        }
    }

    pub async fn set_default(&self, target: &str) -> Result<()> {
        match self {
            Linux::Pulse(p) => p.set_default(target).await,
            Linux::Alsa(_) => Err(PlatformError::Other("switching devices needs PipeWire or PulseAudio".into())),
        }
    }

    pub async fn set_mute(&self, target: &str, mute: Option<bool>) -> Result<()> {
        match self {
            Linux::Pulse(p) => p.set_mute(target, mute).await,
            Linux::Alsa(a) => a.set_mute(target, mute).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCONTENTS: &str = "Simple mixer control 'Master',0
  Capabilities: pvolume pvolume-joined pswitch pswitch-joined
  Playback channels: Mono
  Limits: Playback 0 - 87
  Mono: Playback 65 [75%] [-15.25dB] [on]
Simple mixer control 'Headphone Mic',0
  Capabilities: cswitch cswitch-joined cswitch-exclusive
  Capture exclusive group: 0
  Capture channels: Mono
  Mono: Capture [off]
Simple mixer control 'PCM',0
  Capabilities: pvolume
  Playback channels: Front Left - Front Right
  Limits: Playback 0 - 255
  Mono:
  Front Left: Playback 0 [40%] [-51.00dB]
  Front Right: Playback 0 [60%] [-51.00dB]
Simple mixer control 'IEC958',1
  Capabilities: pswitch pswitch-joined
  Playback channels: Mono
  Mono: Playback [on]
Simple mixer control 'Capture',0
  Capabilities: cvolume cswitch
  Capture channels: Front Left - Front Right
  Limits: Capture 0 - 63
  Front Left: Capture 63 [100%] [30.00dB] [off]
  Front Right: Capture 63 [100%] [30.00dB] [off]
";

    #[test]
    fn mixer_controls() {
        let c = parse_scontents(SCONTENTS);
        assert_eq!(c.len(), 5);
        assert_eq!((c[0].name.as_str(), c[0].playback, c[0].playback_on), ("Master", Some(0.75), Some(true)));
        assert_eq!(c[2].playback, Some(0.5), "channels averaged");
        assert_eq!((c[3].name.as_str(), c[3].index), ("IEC958", 1));
        assert_eq!((c[4].capture, c[4].capture_on), (Some(1.0), Some(false)));
        let (o, i) = pick(&c);
        assert_eq!(o.unwrap().name, "Master");
        assert_eq!(i.unwrap().name, "Capture");
    }

    #[test]
    fn cards_and_state() {
        let cards = parse_cards(" 0 [PCH            ]: HDA-Intel - HDA Intel PCH\n                      HDA Intel PCH at 0x6053190000 irq 192\n 1 [Device         ]: USB-Audio - USB Audio Device\n                      C-Media USB Audio Device at usb-1, full speed\n");
        assert_eq!(cards, [(0, "HDA Intel PCH".to_string()), (1, "USB Audio Device".to_string())]);
        let usb = "Simple mixer control 'Speaker',0\n  Capabilities: pvolume pswitch\n  Front Left: Playback 10 [20%] [off]\n";
        let st = build(&[(0, "HDA Intel PCH".into(), parse_scontents(SCONTENTS)), (1, "USB Audio Device".into(), parse_scontents(usb))], 0);
        assert_eq!(st.outputs.len(), 2);
        assert_eq!(st.outputs[0].id, "out:alsa:0:Master");
        assert!(st.outputs[0].is_default && !st.outputs[1].is_default);
        assert!(st.outputs[1].mute);
        assert_eq!(st.inputs.len(), 1);
        assert_eq!(st.inputs[0].id, "in:alsa:0:Capture");
        assert!(st.inputs[0].mute);
        assert!(st.apps.is_empty());
    }
}
