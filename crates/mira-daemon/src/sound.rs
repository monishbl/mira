//! Audio extras: the soundboard, emergency mute, ducking, per-app routing
//! and the sleep timer.
//!
//! * **Soundboard.** Clips (set up in the admin panel) play on the speakers
//!   and into a virtual microphone, so a call hears them too. The first
//!   time it's needed Mira creates, over PipeWire's Pulse interface:
//!   a null sink `mira_soundboard`, a loopback of the real microphone into
//!   it, and a remapped source "Mira Mic (soundboard)" on its monitor. The
//!   user picks that mic in Discord / Zoom / OBS. It all goes away when the
//!   daemon stops (and stale copies from a crash are removed first).
//!   Clips play with `pw-play` (WAV, FLAC, Ogg); anything else is decoded
//!   by `ffmpeg` into `pw-cat`.
//! * **Emergency mute.** Mutes every output and microphone and deafens
//!   Discord (RPC, when connected); again puts back exactly what it changed.
//! * **Ducking.** While a meeting is on (meetings.rs) or someone speaks in
//!   Discord voice, other apps' streams drop to a set share of their volume
//!   and come back after. Event-driven: nothing runs between changes.
//! * **Routing.** Playback streams move to another output (a phone widget
//!   lists them, `Action::RouteApp` does it by app name).
//! * **Sleep timer.** Fades the music streams out over N minutes, pauses
//!   the player, restores the volumes and optionally suspends the PC.

use crate::config::DiscordAct;
use crate::hub::Hub;
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::process::{Child, Command};
use tokio::sync::{oneshot, watch};
use tracing::{debug, info, warn};

/// The hidden mix: clips and the real mic play into it.
pub const SB_SINK: &str = "mira_soundboard";
/// The microphone apps pick.
pub const SB_MIC: &str = "mira_soundboard_mic";
pub const SB_MIC_LABEL: &str = "Mira Mic (soundboard)";
/// `application.name` of Mira's own streams (never ducked, faded or listed).
const APP_NAME: &str = "Mira Soundboard";
/// Ducked apps come back this long after the last trigger ends (speech
/// has short gaps).
const DUCK_HOLD: Duration = Duration::from_millis(1500);
/// Apps that are the call itself: never ducked or faded.
const CALL_APPS: &[&str] = &["discord", "vesktop", "webcord", "armcord", "legcord", "zoom", "teams", "slack", "skype", "mumble", "teamspeak"];

// ---- config ---------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SoundCfg {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clips: Vec<Clip>,
    /// Clips also play into "Mira Mic (soundboard)" (on unless false).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub to_mic: bool,
    /// Lower other apps during calls (absent = off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ducking: Option<Ducking>,
}

impl Default for SoundCfg {
    fn default() -> Self {
        Self { clips: Vec::new(), to_mic: true, ducking: None }
    }
}

fn yes() -> bool {
    true
}
fn is_true(b: &bool) -> bool {
    *b
}
fn full() -> f32 {
    1.0
}
fn duck_level() -> f32 {
    0.3
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Clip {
    /// Lowercase letters, digits, `-` and `_` (used in hotkeys and taps).
    pub id: String,
    pub name: String,
    /// Absolute path (uploads land in `~/.config/mira/sounds/`).
    pub file: String,
    /// 0.0..=1.5.
    #[serde(default = "full")]
    pub volume: f32,
    /// A PC hotkey that plays it, e.g. "ctrl+alt+1" (Hyprland only).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hotkey: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Ducking {
    /// Share of their volume ducked apps keep (0.3 = 30%).
    #[serde(default = "duck_level")]
    pub level: f32,
    /// While a Zoom / Teams / Meet call is on.
    #[serde(default = "yes")]
    pub meeting: bool,
    /// While someone speaks in Discord voice.
    #[serde(default = "yes")]
    pub discord_speaking: bool,
    /// The whole time you're in a Discord voice channel.
    #[serde(default)]
    pub discord_call: bool,
    /// Only these apps (name contains, any case); empty = every app but
    /// the call apps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<String>,
}

impl SoundCfg {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<(), String> {
        let mut ids = BTreeSet::new();
        for c in &self.clips {
            if !valid_id(&c.id) {
                return Err(format!("sound clip id `{}`: use a-z, 0-9, - and _", c.id));
            }
            if !ids.insert(&c.id) {
                return Err(format!("duplicate sound clip id `{}`", c.id));
            }
            if !(0.0..=1.5).contains(&c.volume) {
                return Err(format!("sound clip `{}`: volume must be 0–1.5", c.id));
            }
            if !c.hotkey.trim().is_empty() && hypr_combo(&c.hotkey).is_none() {
                return Err(format!("sound clip `{}`: can't read hotkey `{}`", c.id, c.hotkey));
            }
        }
        if let Some(d) = &self.ducking
            && !(0.0..=1.0).contains(&d.level)
        {
            return Err("ducking level must be 0–1".into());
        }
        Ok(())
    }

    pub fn clip(&self, id: &str) -> Option<&Clip> {
        self.clips.iter().find(|c| c.id == id)
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

// ---- state ----------------------------------------------------------------------

/// What tiles and the admin panel show.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SoundState {
    /// Clip ids playing now.
    pub playing: BTreeSet<String>,
    /// Emergency mute is on.
    pub panic: bool,
    /// The sleep timer runs out at (unix secs).
    pub sleep_until: Option<u64>,
    /// Apps are ducked right now.
    pub ducked: bool,
    /// "Mira Mic (soundboard)" exists.
    pub mic_ready: bool,
}

/// The virtual devices' module indexes.
struct Devices {
    sink: u32,
    remap: u32,
    /// Real mic → the mix, and which mic.
    loopback: Option<(u32, String)>,
}

/// What emergency mute changed, to put back.
#[derive(Default)]
struct Saved {
    /// Targets (`out:…`, `in:…`) that were not muted.
    unmuted: Vec<String>,
    discord_deafened: bool,
}

pub struct Sound {
    pub state: watch::Sender<SoundState>,
    devices: tokio::sync::Mutex<Option<Devices>>,
    /// Running clips: play id → (clip id, stop).
    plays: std::sync::Mutex<HashMap<u64, (String, oneshot::Sender<()>)>>,
    next_play: AtomicU64,
    panic: tokio::sync::Mutex<Option<Saved>>,
    /// Cancels the running sleep timer.
    sleep: std::sync::Mutex<Option<oneshot::Sender<()>>>,
    /// Stream index → (volume before, volume set) for ducked streams.
    ducked: std::sync::Mutex<HashMap<u32, (f32, f32)>>,
    /// Hyprland binds Mira added: "MODS,KEY" → (clip id, the request that
    /// removes it again).
    binds: std::sync::Mutex<HashMap<String, (String, String)>>,
}

/// The admin address, for the hotkeys' `mirad sound` command.
static ADMIN: std::sync::OnceLock<std::net::SocketAddr> = std::sync::OnceLock::new();

pub fn set_admin_addr(a: std::net::SocketAddr) {
    let _ = ADMIN.set(a);
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            state: watch::Sender::new(SoundState::default()),
            devices: Default::default(),
            plays: Default::default(),
            next_play: AtomicU64::new(1),
            panic: Default::default(),
            sleep: Default::default(),
            ducked: Default::default(),
            binds: Default::default(),
        }
    }
}

impl Sound {
    /// Tile binds: `sound:panic`, `sound:sleep`, `sound:duck`, `sound:clip:<id>`.
    pub fn bound(&self, key: &str) -> Option<bool> {
        let st = self.state.borrow();
        Some(match key {
            "panic" => st.panic,
            "sleep" => st.sleep_until.is_some(),
            "duck" => st.ducked,
            k => st.playing.contains(k.strip_prefix("clip:")?),
        })
    }

    // ---- soundboard --------------------------------------------------------------

    /// Creates the soundboard mic if it isn't there yet.
    pub async fn ensure_mic(&self, hub: &Hub) -> Result<()> {
        let mut dev = self.devices.lock().await;
        if dev.is_some() {
            return Ok(());
        }
        *dev = Some(create_devices(real_mic(hub)).await?);
        self.state.send_if_modified(|s| !std::mem::replace(&mut s.mic_ready, true));
        Ok(())
    }

    /// The default microphone changed: loop the new one into the mix.
    async fn follow_mic(&self, hub: &Hub) {
        let mut dev = self.devices.lock().await;
        let Some(d) = dev.as_mut() else { return };
        let Some(mic) = real_mic(hub) else { return };
        if d.loopback.as_ref().is_some_and(|(_, m)| *m == mic) {
            return;
        }
        if let Some((m, _)) = d.loopback.take() {
            let _ = mira_platform::audio::pulse::unload_module(m).await;
        }
        match load_loopback(&mic).await {
            Ok(m) => {
                info!(%mic, "soundboard: now mixing this microphone");
                d.loopback = Some((m, mic));
            }
            Err(e) => warn!("soundboard: no loopback of {mic}: {e:#}"),
        }
    }

    /// Plays clip `id`, or stops it if it's playing.
    pub async fn play(self: &Arc<Self>, hub: &Arc<Hub>, id: &str) -> Result<()> {
        let cfg = hub.config.borrow().integrations.sound.clone();
        let clip = cfg.clip(id).cloned().ok_or_else(|| anyhow!("no sound clip `{id}`"))?;
        if self.stop_clip(id) {
            return Ok(());
        }
        if self.state.borrow().panic {
            bail!("Everything is muted (emergency mute)");
        }
        let file = PathBuf::from(&clip.file);
        if !file.is_file() {
            bail!("sound file not found: {}", clip.file);
        }
        let mut targets = vec![None];
        if cfg.to_mic {
            match self.ensure_mic(hub).await {
                Ok(()) => targets.push(Some(SB_SINK)),
                Err(e) => warn!("soundboard mic unavailable, playing on the speakers only: {e:#}"),
            }
        }
        let children = spawn_players(&file, &clip, &targets)?;
        let play = self.next_play.fetch_add(1, Ordering::Relaxed);
        let (stop_tx, stop_rx) = oneshot::channel();
        self.plays.lock().unwrap().insert(play, (id.to_string(), stop_tx));
        self.state.send_modify(|s| {
            s.playing.insert(id.to_string());
        });
        let me = self.clone();
        let id = id.to_string();
        tokio::spawn(async move {
            let mut children = children;
            let all_done = async {
                for c in children.iter_mut() {
                    let _ = c.wait().await;
                }
            };
            tokio::select! {
                _ = all_done => {}
                _ = stop_rx => {}
            }
            for c in children.iter_mut() {
                let _ = c.start_kill();
            }
            me.plays.lock().unwrap().remove(&play);
            let still = me.plays.lock().unwrap().values().any(|(c, _)| *c == id);
            if !still {
                me.state.send_modify(|s| {
                    s.playing.remove(&id);
                });
            }
        });
        Ok(())
    }

    /// Stops every running copy of clip `id`; false if none was playing.
    fn stop_clip(&self, id: &str) -> bool {
        let mut plays = self.plays.lock().unwrap();
        let ids: Vec<u64> = plays.iter().filter(|(_, (c, _))| c == id).map(|(k, _)| *k).collect();
        for k in &ids {
            if let Some((_, tx)) = plays.remove(k) {
                let _ = tx.send(());
            }
        }
        drop(plays);
        if !ids.is_empty() {
            self.state.send_modify(|s| {
                s.playing.remove(id);
            });
        }
        !ids.is_empty()
    }

    pub fn stop_all(&self) {
        let plays: Vec<_> = self.plays.lock().unwrap().drain().collect();
        for (_, (_, tx)) in plays {
            let _ = tx.send(());
        }
        self.state.send_if_modified(|s| {
            let had = !s.playing.is_empty();
            s.playing.clear();
            had
        });
    }

    // ---- emergency mute ----------------------------------------------------------

    /// Mutes everything, or puts it back.
    pub async fn panic_toggle(&self, hub: &Arc<Hub>) -> Result<()> {
        let audio = hub.audio.as_ref().ok_or_else(|| anyhow!("audio unavailable"))?;
        let mut saved = self.panic.lock().await;
        if let Some(s) = saved.take() {
            for t in &s.unmuted {
                if let Err(e) = audio.set_mute(t, Some(false)).await {
                    debug!(%e, t, "unmute after emergency mute");
                }
            }
            if s.discord_deafened && hub.discord.state.borrow().deaf {
                if let Err(e) = hub.discord.rpc(DiscordAct::Deafen).await {
                    warn!("Discord undeafen: {e:#}");
                }
            }
            self.state.send_modify(|st| st.panic = false);
            info!("emergency mute off");
            return Ok(());
        }
        self.stop_all();
        let st = hub.audio_state();
        let mut s = Saved::default();
        for d in st.outputs.iter().chain(&st.inputs) {
            if d.mute {
                continue;
            }
            match audio.set_mute(&d.id, Some(true)).await {
                Ok(()) => s.unmuted.push(d.id.clone()),
                Err(e) => warn!(%e, id = %d.id, "emergency mute"),
            }
        }
        let ds = hub.discord.state.borrow().clone();
        if ds.connected() && !ds.deaf {
            match hub.discord.rpc(DiscordAct::Deafen).await {
                Ok(()) => s.discord_deafened = true,
                Err(e) => warn!("Discord deafen: {e:#}"),
            }
        }
        info!(muted = s.unmuted.len(), discord = s.discord_deafened, "emergency mute on");
        *saved = Some(s);
        self.state.send_modify(|st| st.panic = true);
        Ok(())
    }

    // ---- sleep timer -------------------------------------------------------------

    /// Starts the timer, or cancels the running one.
    pub fn sleep_toggle(self: &Arc<Self>, hub: &Arc<Hub>, minutes: u32, suspend: bool) {
        if let Some(cancel) = self.sleep.lock().unwrap().take() {
            let _ = cancel.send(());
            return;
        }
        if minutes == 0 {
            return;
        }
        let minutes = minutes.min(24 * 60);
        let (tx, rx) = oneshot::channel();
        *self.sleep.lock().unwrap() = Some(tx);
        let until = crate::unix_now() + u64::from(minutes) * 60;
        self.state.send_modify(|s| s.sleep_until = Some(until));
        info!(minutes, suspend, "sleep timer on");
        let (me, hub) = (self.clone(), hub.clone());
        tokio::spawn(async move {
            let done = sleep_run(&hub, Duration::from_secs(u64::from(minutes) * 60), rx).await;
            me.sleep.lock().unwrap().take();
            me.state.send_modify(|s| s.sleep_until = None);
            if done && suspend {
                info!("sleep timer: suspending");
                if let Err(e) = Command::new("systemctl").arg("suspend").status().await {
                    warn!(%e, "systemctl suspend");
                }
            }
        });
    }

    // ---- routing -----------------------------------------------------------------

    /// Moves every stream of `app` to `output` (`out:<sink>` or a sink name).
    pub async fn route_app(&self, app: &str, output: &str) -> Result<()> {
        let sink = match output.strip_prefix("out:").unwrap_or(output).trim() {
            "" => bail!("choose an output"),
            "default" => "@DEFAULT_SINK@",
            s => s,
        };
        let streams = streams().await?;
        let mine: Vec<_> = streams.iter().filter(|s| s.app.eq_ignore_ascii_case(app)).collect();
        if mine.is_empty() {
            bail!("{app} isn't playing anything");
        }
        for s in mine {
            mira_platform::audio::pulse::move_stream(s.index, sink).await.map_err(|e| anyhow!("{e}"))?;
        }
        Ok(())
    }

    // ---- shutdown ----------------------------------------------------------------

    /// Daemon exit: stop clips, put ducked/faded volumes back, remove the
    /// virtual mic and the hotkeys.
    pub async fn shutdown(&self) {
        self.stop_all();
        if let Some(c) = self.sleep.lock().unwrap().take() {
            let _ = c.send(());
        }
        let ducked: Vec<_> = self.ducked.lock().unwrap().drain().collect();
        restore_volumes(ducked.into_iter()).await;
        if let Some(d) = self.devices.lock().await.take() {
            remove_devices(d).await;
            self.state.send_modify(|s| s.mic_ready = false);
            info!("soundboard mic removed");
        }
        let binds: Vec<String> = self.binds.lock().unwrap().drain().map(|(_, (_, unbind))| unbind).collect();
        if !binds.is_empty() {
            let _ = tokio::task::spawn_blocking(move || {
                for b in binds {
                    mira_platform::focus::hyprland_command(&b);
                }
            })
            .await;
        }
    }
}

/// The mix, the soundboard mic on its monitor, and `mic` looped into it.
async fn create_devices(mic: Option<String>) -> Result<Devices> {
    unload_stale().await;
    let pa = mira_platform::audio::pulse::load_module;
    let sink = pa(
        "module-null-sink",
        &format!("sink_name={SB_SINK} sink_properties=device.description=Mira\\ Soundboard\\ (mix) channels=2 channel_map=front-left,front-right"),
    )
    .await
    .map_err(|e| anyhow!("creating the soundboard mix: {e}"))?;
    let remap = match pa(
        "module-remap-source",
        &format!("master={SB_SINK}.monitor source_name={SB_MIC} source_properties=device.description=Mira\\ Mic\\ (soundboard)"),
    )
    .await
    {
        Ok(m) => m,
        Err(e) => {
            let _ = mira_platform::audio::pulse::unload_module(sink).await;
            return Err(anyhow!("creating {SB_MIC_LABEL}: {e}"));
        }
    };
    let loopback = match mic {
        Some(mic) => match load_loopback(&mic).await {
            Ok(m) => Some((m, mic)),
            Err(e) => {
                warn!("soundboard: no loopback of {mic}: {e:#}");
                None
            }
        },
        None => None,
    };
    info!(mic = ?loopback.as_ref().map(|l| &l.1), "soundboard: '{SB_MIC_LABEL}' ready");
    Ok(Devices { sink, remap, loopback })
}

/// Loopback first, the sink last.
async fn remove_devices(d: Devices) {
    let pa = mira_platform::audio::pulse::unload_module;
    if let Some((m, _)) = d.loopback {
        let _ = pa(m).await;
    }
    let _ = pa(d.remap).await;
    let _ = pa(d.sink).await;
}

/// The microphone to mix in: the default one, unless that's Mira's own.
fn real_mic(hub: &Hub) -> Option<String> {
    let st = hub.audio_state();
    let name = |s: &mira_proto::AudioStream| s.id.strip_prefix("in:").map(String::from);
    st.inputs
        .iter()
        .find(|s| s.is_default && s.id != format!("in:{SB_MIC}"))
        .or_else(|| st.inputs.iter().find(|s| s.id != format!("in:{SB_MIC}") && !s.id.starts_with("in:mira_")))
        .and_then(name)
}

async fn load_loopback(mic: &str) -> Result<u32> {
    // Names with spaces or quotes aren't Pulse source names; refuse them
    // rather than break the module argument.
    if mic.is_empty() || mic.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
        bail!("odd microphone name `{mic}`");
    }
    mira_platform::audio::pulse::load_module(
        "module-loopback",
        &format!("source={mic} sink={SB_SINK} latency_msec=30 source_dont_move=true sink_dont_move=true"),
    )
    .await
    .map_err(|e| anyhow!("{e}"))
}

/// Removes soundboard devices a crashed daemon left behind.
async fn unload_stale() {
    let Ok(mods) = mira_platform::audio::pulse::modules().await else { return };
    // Loopbacks first, the sink last.
    let mut stale: Vec<(u8, u32)> = mods
        .iter()
        .filter_map(|m| {
            let arg = m["argument"].as_str().unwrap_or_default();
            let idx = m["index"].as_u64()? as u32;
            let order = match m["name"].as_str().unwrap_or_default() {
                "module-loopback" if arg.contains(&format!("sink={SB_SINK}")) => 0,
                "module-remap-source" if arg.contains(SB_MIC) => 1,
                "module-null-sink" if arg.contains(&format!("sink_name={SB_SINK}")) => 2,
                _ => return None,
            };
            Some((order, idx))
        })
        .collect();
    stale.sort();
    for (_, idx) in stale {
        debug!(idx, "removing a stale soundboard module");
        let _ = mira_platform::audio::pulse::unload_module(idx).await;
    }
}

/// Containers `pw-play` reads itself (libsndfile).
fn native(file: &Path) -> bool {
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    matches!(ext.as_str(), "wav" | "flac" | "ogg" | "oga" | "w64" | "aiff" | "aif")
}

/// Starts the players of one clip: one per target (None = the default
/// output). Each dies with the daemon.
fn spawn_players(file: &Path, clip: &Clip, targets: &[Option<&str>]) -> Result<Vec<Child>> {
    let name: String = clip.name.chars().filter(|c| *c != '"' && *c != '\\' && !c.is_control()).collect();
    let props = format!("{{ application.name = \"{APP_NAME}\" media.name = \"{name}\" }}");
    let vol = format!("{:.3}", clip.volume.clamp(0.0, 1.5));
    let mut out = Vec::new();
    if native(file) {
        for t in targets {
            let mut cmd = Command::new("pw-play");
            cmd.arg("--volume").arg(&vol).arg("-P").arg(&props).arg("--media-role").arg("Game");
            if let Some(t) = t {
                cmd.arg("--target").arg(t);
            }
            cmd.arg(file).stdin(Stdio::null()).stdout(Stdio::null());
            out.push(spawn_helper(cmd).context("starting pw-play")?);
        }
        return Ok(out);
    }
    // Decode once with ffmpeg, then copy the PCM to one pw-cat per target.
    let mut dec = Command::new("ffmpeg");
    dec.args(["-nostdin", "-loglevel", "error", "-i"]).arg(file).args(["-f", "s16le", "-ac", "2", "-ar", "48000", "-"]);
    dec.stdin(Stdio::null()).stdout(Stdio::piped());
    let mut dec = spawn_helper(dec).context("starting ffmpeg (needed for this file type)")?;
    let mut sinks = Vec::new();
    for t in targets {
        let mut cmd = Command::new("pw-cat");
        cmd.args(["-p", "--raw", "--format", "s16", "--rate", "48000", "--channels", "2", "--media-role", "Game"])
            .arg("--volume")
            .arg(&vol)
            .arg("-P")
            .arg(&props);
        if let Some(t) = t {
            cmd.arg("--target").arg(t);
        }
        cmd.arg("-").stdin(Stdio::piped()).stdout(Stdio::null());
        let mut c = spawn_helper(cmd).context("starting pw-cat")?;
        sinks.extend(c.stdin.take());
        out.push(c);
    }
    let mut pcm = dec.stdout.take().context("ffmpeg has no output")?;
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut buf = vec![0u8; 16 * 1024];
        while let Ok(n) = pcm.read(&mut buf).await {
            if n == 0 {
                break;
            }
            let mut alive = false;
            for s in sinks.iter_mut() {
                alive |= s.write_all(&buf[..n]).await.is_ok();
            }
            if !alive {
                break;
            }
        }
        // Dropping the pipes ends the players once they've played it out.
    });
    out.push(dec);
    Ok(out)
}

/// Starts a helper (stdin/stdout as the caller set them, else none) that
/// dies with the daemon.
fn spawn_helper(mut cmd: Command) -> std::io::Result<Child> {
    cmd.stderr(Stdio::null()).kill_on_drop(true);
    #[cfg(target_os = "linux")]
    // SAFETY: prctl is async-signal-safe; nothing else runs here.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    cmd.spawn()
}

// ---- streams (ducking, fading, routing) ------------------------------------------

/// One playback stream.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub index: u32,
    pub app: String,
    pub title: String,
    pub sink: u32,
    pub volume: f32,
}

fn stream_of(v: &Value) -> Option<Stream> {
    let p = &v["properties"];
    let app = p["application.name"].as_str().or_else(|| p["application.process.binary"].as_str()).unwrap_or_default().to_string();
    let chans: Vec<f64> = v["volume"].as_object().map(|o| o.values().filter_map(|c| c["value"].as_f64()).collect()).unwrap_or_default();
    let volume = if chans.is_empty() { 1.0 } else { (chans.iter().sum::<f64>() / chans.len() as f64 / 65536.0) as f32 };
    Some(Stream {
        index: v["index"].as_u64()? as u32,
        app,
        title: p["media.name"].as_str().unwrap_or_default().to_string(),
        sink: v["sink"].as_u64().map_or(u32::MAX, |s| s as u32),
        volume,
    })
}

/// Playback streams that aren't Mira's own (clips, the mic loopback).
async fn streams() -> Result<Vec<Stream>> {
    let raw = mira_platform::audio::pulse::sink_inputs().await.map_err(|e| anyhow!("{e}"))?;
    let sinks = sinks().await.unwrap_or_default();
    Ok(raw
        .iter()
        .filter_map(stream_of)
        .filter(|s| s.app != APP_NAME)
        // Streams into Mira's virtual sinks (the loopback, the phone mic).
        .filter(|s| !sinks.get(&s.sink).is_some_and(|(n, _)| n.starts_with("mira_")))
        .collect())
}

/// Output index → (name, description).
async fn sinks() -> Result<HashMap<u32, (String, String)>> {
    let raw = mira_platform::audio::pulse::sinks().await.map_err(|e| anyhow!("{e}"))?;
    Ok(raw
        .iter()
        .filter_map(|v| {
            let name = v["name"].as_str()?.to_string();
            let desc = v["description"].as_str().unwrap_or(&name).to_string();
            Some((v["index"].as_u64()? as u32, (name, desc)))
        })
        .collect())
}

const BROWSERS: &[&str] = &["firefox", "chrome", "chromium", "brave", "edge", "vivaldi", "opera", "zen", "librewolf", "floorp"];

/// Should this app's audio be lowered (ducking) or faded (sleep timer)?
/// `call_in_browser`: the call is a browser tab (Google Meet), so browsers
/// are the call.
pub fn is_music(app: &str, only: &[String], call_in_browser: bool) -> bool {
    let a = app.to_lowercase();
    if a.is_empty() || a == APP_NAME.to_lowercase() || a.contains("loopback") {
        return false;
    }
    if !only.is_empty() {
        return only.iter().map(|o| o.trim().to_lowercase()).any(|o| !o.is_empty() && a.contains(&o));
    }
    if CALL_APPS.iter().any(|c| a.contains(c)) {
        return false;
    }
    !(call_in_browser && BROWSERS.iter().any(|b| a.contains(b)))
}

async fn restore_volumes(saved: impl Iterator<Item = (u32, (f32, f32))>) {
    let saved: Vec<_> = saved.collect();
    if saved.is_empty() {
        return;
    }
    let now: HashMap<u32, f32> = streams().await.unwrap_or_default().into_iter().map(|s| (s.index, s.volume)).collect();
    for (idx, (before, set)) in saved {
        // Gone, or the user moved it meanwhile: leave it.
        match now.get(&idx) {
            Some(v) if (v - set).abs() < 0.02 => {
                let _ = mira_platform::audio::pulse::set_stream_volume(idx, before).await;
            }
            _ => {}
        }
    }
}

/// Fades the music out over `total`. True when it ran out (not cancelled).
async fn sleep_run(hub: &Arc<Hub>, total: Duration, mut cancel: oneshot::Receiver<()>) -> bool {
    let start = tokio::time::Instant::now();
    // About 100 steps, 1–20 s apart: a slow fade needs no fast timer.
    let step = (total / 100).clamp(Duration::from_secs(1), Duration::from_secs(20));
    let mut orig: HashMap<u32, (f32, f32)> = HashMap::new();
    loop {
        tokio::select! {
            _ = &mut cancel => {
                info!("sleep timer cancelled");
                restore_volumes(orig.into_iter()).await;
                return false;
            }
            _ = tokio::time::sleep(step) => {}
        }
        let frac = (start.elapsed().as_secs_f32() / total.as_secs_f32()).min(1.0);
        for s in streams().await.unwrap_or_default() {
            if !is_music(&s.app, &[], false) {
                continue;
            }
            let e = orig.entry(s.index).or_insert((s.volume, s.volume));
            // Ease out: most of the drop near the end sounds even.
            let v = e.0 * (1.0 - frac).powf(1.5);
            if (v - e.1).abs() >= 0.005 {
                let _ = mira_platform::audio::pulse::set_stream_volume(s.index, v).await;
                e.1 = v;
            }
        }
        if frac >= 1.0 {
            break;
        }
    }
    if let Some(m) = hub.media.as_ref()
        && let Err(e) = m.control(mira_proto::MediaCmd::Pause).await
    {
        debug!(%e, "sleep timer: pause");
    }
    tokio::time::sleep(Duration::from_millis(800)).await;
    restore_volumes(orig.into_iter()).await;
    info!("sleep timer done");
    true
}

// ---- background tasks ------------------------------------------------------------

pub fn spawn(hub: Arc<Hub>) {
    spawn_feeds(hub.clone());
    spawn_ducking(hub.clone());
    spawn_mic_follow(hub.clone());
    spawn_hotkeys(hub.clone());
    let h = hub.clone();
    hub.on_feed_tap(
        "soundboard",
        Arc::new(move |tap: String| {
            let hub = h.clone();
            Box::pin(async move {
                match tap.as_str() {
                    "stop" => hub.sound.stop_all(),
                    t => match t.strip_prefix("play:") {
                        Some(id) => hub.sound.play(&hub, id).await?,
                        None => bail!("unknown soundboard tap"),
                    },
                }
                Ok(())
            })
        }),
    );
    hub.on_feed_tap(
        "audio:routes",
        Arc::new(move |tap: String| {
            Box::pin(async move {
                // "move:<stream index>:<sink name>"
                let rest = tap.strip_prefix("move:").ok_or_else(|| anyhow!("unknown routing tap"))?;
                let (idx, sink) = rest.split_once(':').ok_or_else(|| anyhow!("bad routing tap"))?;
                let idx: u32 = idx.parse().context("bad stream")?;
                let sink = sink.strip_prefix("out:").unwrap_or(sink);
                mira_platform::audio::pulse::move_stream(idx, sink).await.map_err(|e| anyhow!("{e}"))
            })
        }),
    );
}

/// The soundboard and routing feeds, rebuilt only when what they show
/// changes.
fn spawn_feeds(hub: Arc<Hub>) {
    // Soundboard: the clips and which are playing.
    let h = hub.clone();
    tokio::spawn(async move {
        let mut cfg_rx = h.config.subscribe();
        let mut st_rx = h.sound.state.subscribe();
        loop {
            let feed = {
                let cfg = cfg_rx.borrow_and_update();
                let st = st_rx.borrow_and_update();
                soundboard_feed(&cfg.integrations.sound, &st)
            };
            h.set_feed("soundboard", feed);
            tokio::select! {
                r = cfg_rx.changed() => if r.is_err() { return },
                r = st_rx.changed() => if r.is_err() { return },
            }
        }
    });
    // Routing: only while a routing widget is placed.
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        let mut changes = mira_platform::audio::pulse::stream_changes();
        loop {
            let shown = cfg_rx.borrow_and_update().tiles().any(|t| matches!(&t.kind, mira_proto::TileKind::Feed { feed } if feed == "audio:routes"));
            if !shown {
                if cfg_rx.changed().await.is_err() {
                    return;
                }
                continue;
            }
            if let Some(c) = changes.as_mut() {
                c.borrow_and_update();
            }
            hub.set_feed("audio:routes", routes_feed().await);
            tokio::select! {
                r = cfg_rx.changed() => if r.is_err() { return },
                _ = async {
                    match changes.as_mut() {
                        Some(c) => { let _ = c.changed().await; }
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    // A burst of events per change: let it land.
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
            }
        }
    });
}

pub fn soundboard_feed(cfg: &SoundCfg, st: &SoundState) -> mira_proto::Feed {
    mira_proto::Feed {
        title: "Soundboard".into(),
        status: if st.panic {
            "Muted".into()
        } else if !st.playing.is_empty() {
            "Playing".into()
        } else {
            String::new()
        },
        items: cfg
            .clips
            .iter()
            .map(|c| mira_proto::FeedItem {
                title: c.name.clone(),
                sub: c.hotkey.clone(),
                trailing: String::new(),
                accent: if st.playing.contains(&c.id) { "green" } else { "" }.into(),
                tap: Some(format!("play:{}", c.id)),
                image: None,
            })
            .collect(),
    }
}

async fn routes_feed() -> mira_proto::Feed {
    let (list, outs) = match (streams().await, sinks().await) {
        (Ok(s), Ok(o)) => (s, o),
        (Err(e), _) | (_, Err(e)) => {
            return mira_proto::Feed { title: "App audio".into(), status: format!("{e:#}"), items: vec![] };
        }
    };
    let items: Vec<_> = list
        .iter()
        .map(|s| {
            let (sink, desc) = outs.get(&s.sink).cloned().unwrap_or_default();
            mira_proto::FeedItem {
                title: if s.app.is_empty() { "Unknown app".into() } else { s.app.clone() },
                sub: desc,
                trailing: if s.title != s.app { s.title.clone() } else { String::new() },
                accent: String::new(),
                // The phone adds the chosen output: "move:<index>:<sink>".
                tap: Some(format!("stream:{}:{sink}", s.index)),
                image: None,
            }
        })
        .collect();
    mira_proto::Feed {
        title: "App audio".into(),
        status: match items.len() {
            0 => String::new(),
            1 => "1 app".into(),
            n => format!("{n} apps"),
        },
        items,
    }
}

/// Re-loops the default mic into the mix when it changes (headset plugged
/// in), while the soundboard mic exists.
fn spawn_mic_follow(hub: Arc<Hub>) {
    let Some(audio) = hub.audio.as_ref() else { return };
    let mut rx = audio.state();
    tokio::spawn(async move {
        let mut last = real_mic(&hub);
        while rx.changed().await.is_ok() {
            rx.borrow_and_update();
            if !hub.sound.state.borrow().mic_ready {
                continue;
            }
            let now = real_mic(&hub);
            if now != last {
                last = now;
                hub.sound.follow_mic(&hub).await;
            }
        }
    });
}

/// What should duck right now, given the settings and the call state.
fn duck_wanted(d: &Ducking, meeting: bool, discord: &crate::discord::DiscordState) -> bool {
    let call = discord.channel.as_ref();
    (d.meeting && meeting)
        || (d.discord_call && call.is_some())
        || (d.discord_speaking && call.is_some_and(|c| c.members.iter().any(|m| m.speaking)))
}

fn spawn_ducking(hub: Arc<Hub>) {
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        let mut meet_rx = hub.meeting.subscribe();
        let mut disc_rx = hub.discord.state.subscribe();
        let mut streams_rx = mira_platform::audio::pulse::stream_changes();
        let mut hold: Option<tokio::time::Instant> = None;
        loop {
            let cfg = cfg_rx.borrow_and_update().integrations.sound.ducking.clone();
            let meeting = meet_rx.borrow_and_update().clone();
            let discord = disc_rx.borrow_and_update().clone();
            let trigger = cfg.as_ref().is_some_and(|d| duck_wanted(d, meeting.app.is_some(), &discord));
            let active = !hub.sound.ducked.lock().unwrap().is_empty();
            let want = if trigger {
                hold = None;
                true
            } else if active && cfg.is_some() {
                let until = *hold.get_or_insert_with(|| tokio::time::Instant::now() + DUCK_HOLD);
                tokio::time::Instant::now() < until
            } else {
                false
            };
            if want && let Some(d) = &cfg {
                let in_browser = meeting.app == Some(crate::meetings::App::Meet);
                duck(&hub, d, in_browser).await;
            } else if active {
                hold = None;
                let saved: Vec<_> = hub.sound.ducked.lock().unwrap().drain().collect();
                restore_volumes(saved.into_iter()).await;
                debug!("ducking off");
            }
            hub.sound.state.send_if_modified(|s| {
                let now = !hub.sound.ducked.lock().unwrap().is_empty();
                std::mem::replace(&mut s.ducked, now) != now
            });
            let ducked = !hub.sound.ducked.lock().unwrap().is_empty();
            if let Some(r) = streams_rx.as_mut() {
                r.borrow_and_update();
            }
            tokio::select! {
                r = cfg_rx.changed() => if r.is_err() { return },
                r = meet_rx.changed() => if r.is_err() { return },
                r = disc_rx.changed() => if r.is_err() { return },
                // While ducked: new streams duck too.
                _ = async {
                    match streams_rx.as_mut() {
                        Some(r) if ducked => { let _ = r.changed().await; tokio::time::sleep(Duration::from_millis(100)).await; }
                        _ => std::future::pending::<()>().await,
                    }
                } => {}
                _ = async {
                    match hold {
                        Some(t) if ducked => tokio::time::sleep_until(t).await,
                        _ => std::future::pending::<()>().await,
                    }
                } => {}
            }
        }
    });
}

/// Lowers every music stream not ducked yet.
async fn duck(hub: &Hub, d: &Ducking, call_in_browser: bool) {
    let Ok(list) = streams().await else { return };
    for s in list {
        if hub.sound.ducked.lock().unwrap().contains_key(&s.index) || !is_music(&s.app, &d.apps, call_in_browser) {
            continue;
        }
        let v = s.volume * d.level.clamp(0.0, 1.0);
        if mira_platform::audio::pulse::set_stream_volume(s.index, v).await.is_ok() {
            debug!(app = %s.app, "ducked");
            hub.sound.ducked.lock().unwrap().insert(s.index, (s.volume, v));
        }
    }
}

// ---- hotkeys (Hyprland) ---------------------------------------------------------

/// "ctrl+alt+1" → ("CTRL ALT", "1", modmask). Hyprland key names: letters
/// and digits as is, F-keys, and a few named keys.
pub fn hypr_combo(s: &str) -> Option<(String, String, u32)> {
    let parts: Vec<String> = s.split('+').map(|p| p.trim().to_lowercase()).filter(|p| !p.is_empty()).collect();
    let (key, mods) = parts.split_last()?;
    let (mut names, mut mask) = (Vec::new(), 0u32);
    for m in mods {
        let (n, bit) = match m.as_str() {
            "shift" => ("SHIFT", 1),
            "ctrl" | "control" => ("CTRL", 4),
            "alt" => ("ALT", 8),
            "super" | "meta" | "win" | "cmd" | "logo" => ("SUPER", 64),
            _ => return None,
        };
        if mask & bit == 0 {
            names.push(n);
            mask |= bit;
        }
    }
    let key = match key.as_str() {
        k if k.len() == 1 && k.chars().all(|c| c.is_ascii_alphanumeric()) => k.to_string(),
        k if k.starts_with('f') && k[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)) => k.to_uppercase(),
        "enter" | "return" => "Return".into(),
        "space" => "space".into(),
        "tab" => "Tab".into(),
        "esc" | "escape" => "Escape".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        "insert" => "Insert".into(),
        "delete" | "del" => "Delete".into(),
        "pause" => "Pause".into(),
        k if k.starts_with("kp_") || k.starts_with("xf86") => k.to_string(),
        _ => return None,
    };
    Some((names.join(" "), key, mask))
}

/// Binds the clips' hotkeys in Hyprland (runtime binds: re-added after a
/// config reload). A combo the user already bound is left alone.
fn spawn_hotkeys(hub: Arc<Hub>) {
    let Some(mut reloads) = mira_platform::focus::hyprland_reloads() else { return };
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        let mut reloaded = false;
        loop {
            let clips = cfg_rx.borrow_and_update().integrations.sound.clips.clone();
            let h = hub.clone();
            let r = reloaded;
            let _ = tokio::task::spawn_blocking(move || apply_binds(&h, &clips, r)).await;
            reloaded = false;
            tokio::select! {
                r = cfg_rx.changed() => if r.is_err() { return },
                r = reloads.changed() => {
                    if r.is_err() { return }
                    reloads.borrow_and_update();
                    reloaded = true;
                }
            }
        }
    });
}

fn apply_binds(hub: &Hub, clips: &[Clip], reloaded: bool) {
    let mut binds = hub.sound.binds.lock().unwrap();
    if reloaded {
        binds.clear(); // Hyprland dropped them
    }
    let mut want: HashMap<String, String> = HashMap::new();
    for c in clips {
        if let Some((mods, key, _)) = hypr_combo(&c.hotkey) {
            want.insert(format!("{mods},{key}"), c.id.clone());
        }
    }
    if want.is_empty() && binds.is_empty() {
        return;
    }
    for (spec, (clip, unbind)) in binds.clone() {
        if want.get(&spec) != Some(&clip) {
            mira_platform::focus::hyprland_command(&unbind);
            binds.remove(&spec);
        }
    }
    // What's bound already (the user's own binds, which we never touch).
    let taken: Vec<(u32, String)> = mira_platform::focus::hyprland_command("j/binds")
        .and_then(|r| serde_json::from_str::<Value>(&r).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .map(|b| (b["modmask"].as_u64().unwrap_or(0) as u32, b["key"].as_str().unwrap_or_default().to_lowercase()))
        .collect();
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().trim_end_matches(" (deleted)").to_string()).unwrap_or_else(|_| "mirad".into());
    let admin = ADMIN.get().copied().unwrap_or_else(|| ([127, 0, 0, 1], 7700).into());
    for c in clips {
        let Some((mods, key, mask)) = hypr_combo(&c.hotkey) else { continue };
        let spec = format!("{mods},{key}");
        if binds.contains_key(&spec) || want.get(&spec) != Some(&c.id) {
            continue;
        }
        if taken.iter().any(|(m, k)| *m == mask && *k == key.to_lowercase()) {
            warn!(hotkey = %c.hotkey, "soundboard hotkey already bound in Hyprland; skipped");
            continue;
        }
        let exec = format!("'{}' --admin {admin} sound {}", exe.replace('\'', ""), c.id);
        // A hyprlang config takes `keyword bind`; a Lua config (0.55+)
        // refuses keywords and binds through `hl.bind` instead.
        let (bind, unbind) = hypr_bind_requests(&mods, &key, &exec, &c.name, false);
        let res = match mira_platform::focus::hyprland_command(&bind) {
            Some(r) if r.trim() == "ok" => Some(unbind),
            _ => {
                let (bind, unbind) = hypr_bind_requests(&mods, &key, &exec, &c.name, true);
                match mira_platform::focus::hyprland_command(&bind) {
                    Some(r) if r.trim() == "true" => Some(unbind),
                    r => {
                        warn!(?r, hotkey = %c.hotkey, "Hyprland refused the soundboard hotkey");
                        None
                    }
                }
            }
        };
        if let Some(unbind) = res {
            binds.insert(spec, (c.id.clone(), unbind));
        }
    }
}

/// The requests that add and remove one bind: hyprlang `keyword`s, or Lua
/// (`repl` answers "true" when `hl.bind` worked).
fn hypr_bind_requests(mods: &str, key: &str, exec: &str, name: &str, lua: bool) -> (String, String) {
    if !lua {
        return (format!("keyword bind {mods},{key},exec,{exec}"), format!("keyword unbind {mods},{key}"));
    }
    let keys = mods.split_whitespace().chain([key]).collect::<Vec<_>>().join(" + ");
    // Long brackets: no escaping inside (the level-3 closer can't occur in
    // a path we wrote, a clip id or a cleaned name).
    let name: String = name.chars().filter(|c| !c.is_control() && *c != ']').collect();
    (
        format!(
            "repl local ok = pcall(hl.bind, \"{keys}\", hl.dsp.exec_cmd([===[{exec}]===]), {{ description = [===[Mira soundboard: {name}]===] }}) return tostring(ok)"
        ),
        format!("eval hl.unbind(\"{keys}\")"),
    )
}

/// `mirad sound <clip|stop>`: asks the running daemon (hotkeys call it).
pub fn cli(admin: std::net::SocketAddr, clip: &str) -> Result<()> {
    use std::io::{Read, Write};
    let body = if clip == "stop" {
        serde_json::json!({ "type": "sound_stop" })
    } else {
        serde_json::json!({ "type": "sound", "clip": clip })
    }
    .to_string();
    let mut s = std::net::TcpStream::connect_timeout(&admin, Duration::from_secs(2)).context("is mirad running?")?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    write!(
        s,
        "POST /api/run HTTP/1.1\r\nHost: {admin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    let mut reply = String::new();
    let _ = s.read_to_string(&mut reply);
    let status = reply.split_whitespace().nth(1).unwrap_or_default();
    if status != "200" {
        bail!("{}", reply.split("\r\n\r\n").nth(1).unwrap_or(&reply).trim());
    }
    Ok(())
}

// ---- gallery ----------------------------------------------------------------------

/// The "Audio" gallery entries: soundboard, stop, emergency mute, sleep
/// timer, app routing, and one button per clip.
pub fn catalog_items(cfg: &SoundCfg) -> Vec<crate::catalog::Item> {
    use crate::config::{Action, TileCfg};
    use mira_proto::TileKind;
    let tile = |label: &str, icon: Option<&str>, kind: TileKind, bind: Option<String>, on_press: Option<Action>| TileCfg {
        id: String::new(),
        x: 0,
        y: 0,
        w: 1,
        h: 1,
        label: label.into(),
        icon: icon.map(Into::into),
        kind,
        bind,
        on_press,
        on_release: None,
        off_press: None,
    };
    let item = |id: String, name: &str, w, h, tile| crate::catalog::Item { id, name: name.into(), category: "Audio".into(), w, h, tile };
    let feed = |f: &str| TileKind::Feed { feed: f.into() };
    let mut v = vec![
        item("feed:soundboard:4x3".into(), "Soundboard", 4, 3, tile("Soundboard", None, feed("soundboard"), None, None)),
        item("sound:stop".into(), "Stop sounds", 1, 1, tile("Stop sounds", Some("stop"), TileKind::Button, None, Some(Action::SoundStop))),
        item(
            "sound:panic".into(),
            "Mute everything (emergency)",
            1,
            1,
            // Not "mic_off": the phone draws mic-icon toggles as the PC microphone.
            tile("Mute all", Some("panic_mute"), TileKind::Toggle, Some("sound:panic".into()), Some(Action::PanicMute)),
        ),
        item(
            "sound:sleep:30".into(),
            "Sleep timer (30 min)",
            1,
            1,
            tile("Sleep 30m", Some("bedtime"), TileKind::Toggle, Some("sound:sleep".into()), Some(Action::SleepTimer { minutes: 30, suspend: false })),
        ),
        item(
            "sound:sleep:60:suspend".into(),
            "Sleep timer (1 h, then suspend)",
            1,
            1,
            tile("Sleep 1h", Some("bedtime"), TileKind::Toggle, Some("sound:sleep".into()), Some(Action::SleepTimer { minutes: 60, suspend: true })),
        ),
        item("feed:audio:routes:4x3".into(), "App audio outputs", 4, 3, tile("App audio", None, feed("audio:routes"), None, None)),
    ];
    for c in &cfg.clips {
        v.push(item(
            format!("sound:clip:{}", c.id),
            &format!("Sound: {}", c.name),
            1,
            1,
            tile(&c.name, Some("campaign"), TileKind::Toggle, Some(format!("sound:clip:{}", c.id)), Some(Action::Sound { clip: c.id.clone() })),
        ));
    }
    v
}

// ---- admin API --------------------------------------------------------------------

/// Where uploaded clips go: next to the config.
pub fn sounds_dir(hub: &Hub) -> PathBuf {
    hub.config_path.parent().unwrap_or(Path::new(".")).join("sounds")
}

pub fn routes() -> axum::Router<Arc<crate::AppState>> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/api/sound", get(api_get).put(api_put))
        .route("/api/sound/mic", post(api_mic))
        .route("/api/sound/upload", post(api_upload).layer(axum::extract::DefaultBodyLimit::max(32 * 1024 * 1024)))
}

type St = axum::extract::State<Arc<crate::AppState>>;

fn api_err(code: axum::http::StatusCode, e: impl std::fmt::Display) -> axum::response::Response {
    use axum::response::IntoResponse;
    (code, axum::Json(serde_json::json!({ "error": e.to_string() }))).into_response()
}

async fn api_get(axum::extract::State(st): St) -> axum::Json<Value> {
    let hub = &st.hub;
    let cfg = hub.config.borrow().integrations.sound.clone();
    let state = hub.sound.state.borrow().clone();
    let missing: Vec<&str> = cfg.clips.iter().filter(|c| !Path::new(&c.file).is_file()).map(|c| c.id.as_str()).collect();
    let tools: Vec<&str> = ["pw-play", "pw-cat", "ffmpeg"].into_iter().filter(|t| !on_path(t)).collect();
    axum::Json(serde_json::json!({
        "config": cfg,
        "state": state,
        "dir": sounds_dir(hub),
        "missing": missing,
        "missing_tools": tools,
        "mic_label": SB_MIC_LABEL,
        "hyprland": mira_platform::focus::hyprland_reloads().is_some(),
        "hotkeys": hub.sound.binds.lock().unwrap().values().map(|(c, _)| c.clone()).collect::<Vec<_>>(),
    }))
}

async fn api_put(axum::extract::State(st): St, axum::Json(cfg): axum::Json<SoundCfg>) -> axum::response::Response {
    use axum::response::IntoResponse;
    if let Err(e) = cfg.validate() {
        return api_err(axum::http::StatusCode::BAD_REQUEST, e);
    }
    match st.hub.update_config(|c| {
        let changed = c.integrations.sound != cfg;
        c.integrations.sound = cfg;
        changed
    }) {
        Ok(()) => axum::Json(serde_json::json!({ "ok": true })).into_response(),
        Err(e) => api_err(axum::http::StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

async fn api_mic(axum::extract::State(st): St) -> axum::response::Response {
    use axum::response::IntoResponse;
    match st.hub.sound.ensure_mic(&st.hub).await {
        Ok(()) => axum::Json(serde_json::json!({ "ok": true, "mic": SB_MIC_LABEL })).into_response(),
        Err(e) => api_err(axum::http::StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")),
    }
}

#[derive(Deserialize)]
struct UploadQ {
    name: String,
}

/// Saves an uploaded clip (raw body). Only `application/octet-stream`: a
/// type a web page can't send cross-site without a preflight, which this
/// server never answers.
async fn api_upload(
    axum::extract::State(st): St,
    axum::extract::Query(q): axum::extract::Query<UploadQ>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let bad = axum::http::StatusCode::BAD_REQUEST;
    if headers.get(axum::http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()) != Some("application/octet-stream") {
        return api_err(axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE, "send the file as application/octet-stream");
    }
    let Some(name) = safe_file_name(&q.name) else {
        return api_err(bad, "that file name isn't usable");
    };
    if body.is_empty() {
        return api_err(bad, "empty file");
    }
    let dir = sounds_dir(&st.hub);
    let path = unique_path(&dir, &name);
    let res = async {
        tokio::fs::create_dir_all(&dir).await?;
        tokio::fs::write(&path, &body).await
    }
    .await;
    match res {
        Ok(()) => axum::Json(serde_json::json!({ "file": path })).into_response(),
        Err(e) => api_err(axum::http::StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// The last path component, with only plain characters and an audio
/// extension.
pub fn safe_file_name(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next()?.trim();
    let clean: String = base.chars().map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') { c } else { '_' }).collect();
    let clean = clean.trim_start_matches('.').trim().to_string();
    let ext = Path::new(&clean).extension()?.to_str()?.to_ascii_lowercase();
    let ok = matches!(ext.as_str(), "wav" | "flac" | "ogg" | "oga" | "opus" | "mp3" | "m4a" | "aac" | "webm" | "aiff" | "aif");
    (ok && clean.len() <= 120).then_some(clean)
}

fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    (2..1000).map(|n| dir.join(format!("{stem}-{n}.{ext}"))).find(|p| !p.exists()).unwrap_or(p)
}

fn on_path(exe: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(exe).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkeys_read_as_hyprland_binds() {
        assert_eq!(hypr_combo("ctrl+alt+1"), Some(("CTRL ALT".into(), "1".into(), 12)));
        assert_eq!(hypr_combo("Super+Shift+F5"), Some(("SUPER SHIFT".into(), "F5".into(), 65)));
        assert_eq!(hypr_combo("ctrl+enter").map(|c| c.1), Some("Return".into()));
        assert_eq!(hypr_combo("x"), Some((String::new(), "x".into(), 0)));
        assert_eq!(hypr_combo("hyper+x"), None);
        assert_eq!(hypr_combo("ctrl+"), None);
        assert_eq!(hypr_combo("ctrl+f99"), None);
    }

    #[test]
    fn bind_requests_for_both_config_kinds() {
        let (b, u) = hypr_bind_requests("CTRL ALT", "1", "'/usr/bin/mirad' --admin 127.0.0.1:7700 sound horn", "Horn", false);
        assert_eq!(b, "keyword bind CTRL ALT,1,exec,'/usr/bin/mirad' --admin 127.0.0.1:7700 sound horn");
        assert_eq!(u, "keyword unbind CTRL ALT,1");
        let (b, u) = hypr_bind_requests("CTRL ALT", "1", "'/usr/bin/mirad' sound horn", "Horn]]", true);
        assert_eq!(
            b,
            "repl local ok = pcall(hl.bind, \"CTRL + ALT + 1\", hl.dsp.exec_cmd([===['/usr/bin/mirad' sound horn]===]), { description = [===[Mira soundboard: Horn]===] }) return tostring(ok)"
        );
        assert_eq!(u, "eval hl.unbind(\"CTRL + ALT + 1\")");
        assert_eq!(hypr_bind_requests("", "F5", "x", "n", true).1, "eval hl.unbind(\"F5\")");
    }

    #[test]
    fn config_round_trips_and_validates() {
        let empty: SoundCfg = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(empty.is_empty() && empty.to_mic);
        assert_eq!(serde_json::to_value(&empty).unwrap(), serde_json::json!({}));
        let c: SoundCfg = serde_json::from_value(serde_json::json!({
            "clips": [{"id": "airhorn", "name": "Air horn", "file": "/tmp/a.mp3"}],
            "ducking": {}
        }))
        .unwrap();
        assert_eq!(c.clips[0].volume, 1.0);
        let d = c.ducking.clone().unwrap();
        assert!(d.meeting && d.discord_speaking && !d.discord_call && (d.level - 0.3).abs() < 1e-6);
        assert!(c.validate().is_ok());
        let mut bad = c.clone();
        bad.clips[0].id = "Air Horn".into();
        assert!(bad.validate().is_err());
        let mut dup = c.clone();
        dup.clips.push(c.clips[0].clone());
        assert!(dup.validate().is_err());
        let mut hk = c.clone();
        hk.clips[0].hotkey = "ctrl+nonsense".into();
        assert!(hk.validate().is_err());
    }

    #[test]
    fn actions_keep_their_json() {
        use crate::config::Action;
        for (a, j) in [
            (Action::Sound { clip: "x".into() }, serde_json::json!({"type":"sound","clip":"x"})),
            (Action::SoundStop, serde_json::json!({"type":"sound_stop"})),
            (Action::PanicMute, serde_json::json!({"type":"panic_mute"})),
            (Action::SleepTimer { minutes: 30, suspend: true }, serde_json::json!({"type":"sleep_timer","minutes":30,"suspend":true})),
            (Action::RouteApp { app: "Spotify".into(), output: "out:hdmi".into() }, serde_json::json!({"type":"route_app","app":"Spotify","output":"out:hdmi"})),
        ] {
            assert_eq!(serde_json::to_value(&a).unwrap(), j);
            assert_eq!(serde_json::from_value::<Action>(j).unwrap(), a);
        }
        assert_eq!(
            serde_json::from_value::<Action>(serde_json::json!({"type":"sleep_timer","minutes":5})).unwrap(),
            Action::SleepTimer { minutes: 5, suspend: false }
        );
    }

    #[test]
    fn what_ducks() {
        assert!(is_music("Spotify", &[], false));
        assert!(is_music("Firefox", &[], false));
        assert!(!is_music("Firefox", &[], true), "a Meet call is the browser");
        assert!(!is_music("Discord", &[], false));
        assert!(!is_music("WEBRTC VoiceEngine discord", &[], false));
        assert!(!is_music(APP_NAME, &[], false));
        assert!(!is_music("", &[], false));
        assert!(is_music("spotify", &["Spotify".into()], false));
        assert!(!is_music("Firefox", &["spotify".into()], false));
    }

    #[test]
    fn duck_triggers() {
        use crate::discord::{Channel, DiscordState, Member};
        let d: Ducking = serde_json::from_value(serde_json::json!({})).unwrap();
        let none = DiscordState::default();
        assert!(!duck_wanted(&d, false, &none));
        assert!(duck_wanted(&d, true, &none));
        let member = |speaking| Member { id: "1".into(), name: "a".into(), mute: false, deaf: false, speaking };
        let mut call = DiscordState::default();
        call.channel = Some(Channel { id: "c".into(), name: "c".into(), members: vec![member(false)] });
        assert!(!duck_wanted(&d, false, &call));
        call.channel.as_mut().unwrap().members[0].speaking = true;
        assert!(duck_wanted(&d, false, &call));
        call.channel.as_mut().unwrap().members[0].speaking = false;
        let whole_call = Ducking { discord_call: true, ..d.clone() };
        assert!(duck_wanted(&whole_call, false, &call));
        let off = Ducking { meeting: false, discord_speaking: false, ..d };
        assert!(!duck_wanted(&off, true, &call));
    }

    #[test]
    fn upload_names() {
        assert_eq!(safe_file_name("../../etc/passwd"), None);
        assert_eq!(safe_file_name("a/b/Air horn!.mp3").as_deref(), Some("Air horn_.mp3"));
        assert_eq!(safe_file_name("..hidden.wav").as_deref(), Some("hidden.wav"));
        assert_eq!(safe_file_name("x.exe"), None);
        assert_eq!(safe_file_name("C:\\Users\\me\\boom.WAV").as_deref(), Some("boom.WAV"));
    }

    #[test]
    fn streams_read_from_pulse_json() {
        let v = serde_json::json!({
            "index": 42, "sink": 3,
            "volume": {"ch0": {"value": 32768}, "ch1": {"value": 32768}},
            "properties": {"application.name": "Spotify", "media.name": "Song"}
        });
        let s = stream_of(&v).unwrap();
        assert_eq!((s.index, s.sink, s.app.as_str(), s.title.as_str()), (42, 3, "Spotify", "Song"));
        assert!((s.volume - 0.5).abs() < 1e-6);
    }

    #[test]
    fn feed_lists_clips() {
        let cfg: SoundCfg = serde_json::from_value(serde_json::json!({
            "clips": [{"id": "a", "name": "A", "file": "/x.wav", "hotkey": "ctrl+1"}, {"id": "b", "name": "B", "file": "/y.wav"}]
        }))
        .unwrap();
        let st = SoundState { playing: ["b".to_string()].into(), ..Default::default() };
        let f = soundboard_feed(&cfg, &st);
        assert_eq!(f.items.len(), 2);
        assert_eq!(f.items[0].tap.as_deref(), Some("play:a"));
        assert_eq!(f.items[0].sub, "ctrl+1");
        assert_eq!((f.items[0].accent.as_str(), f.items[1].accent.as_str()), ("", "green"));
        assert_eq!(f.status, "Playing");
    }
}

#[cfg(test)]
mod live {
    //! Against the real PipeWire / PulseAudio server. Creates the soundboard
    //! devices, plays clips into the (silent) mix only — never the
    //! speakers — and removes everything again; the default devices must be
    //! untouched. `MIRA_TEST_CLIPS=<dir with tone.wav, tone.mp3>
    //! cargo test -p mira-daemon soundboard_devices -- --ignored --nocapture`
    use super::*;

    async fn defaults() -> (String, String) {
        let get = |a: &'static str| async move {
            let o = Command::new("pactl").arg(a).output().await.unwrap();
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        };
        (get("get-default-sink").await, get("get-default-source").await)
    }

    async fn ours() -> Vec<String> {
        mira_platform::audio::pulse::modules()
            .await
            .unwrap()
            .iter()
            .filter(|m| m["argument"].as_str().unwrap_or_default().contains("mira_soundboard"))
            .map(|m| format!("{} {}", m["name"], m["argument"]))
            .collect()
    }

    #[tokio::test]
    #[ignore]
    async fn soundboard_devices() {
        let audio = mira_platform::audio::Audio::start().await.unwrap();
        let mut rx = audio.state();
        while rx.borrow().inputs.is_empty() {
            rx.changed().await.unwrap();
        }
        let before = defaults().await;
        let mic = rx.borrow().inputs.iter().find(|s| s.is_default).and_then(|s| s.id.strip_prefix("in:").map(String::from));
        println!("defaults {before:?}, mixing {mic:?}");
        let t = std::time::Instant::now();
        let dev = create_devices(mic.clone()).await.unwrap();
        println!("created in {:?}: {:#?}", t.elapsed(), ours().await);
        assert_eq!(dev.loopback.is_some(), mic.is_some());
        for o in mira_platform::audio::source_outputs().await.unwrap_or_default() {
            println!("source-output: {}", o["properties"]);
        }
        let sources = Command::new("pactl").args(["list", "short", "sources"]).output().await.unwrap();
        assert!(String::from_utf8_lossy(&sources.stdout).contains(SB_MIC));

        let dir = PathBuf::from(std::env::var("MIRA_TEST_CLIPS").expect("MIRA_TEST_CLIPS"));
        for f in ["tone.wav", "tone.mp3"] {
            let clip = Clip { id: "t".into(), name: "Test \"tone\"".into(), file: dir.join(f).display().to_string(), volume: 0.5, hotkey: String::new() };
            let mut kids = spawn_players(Path::new(&clip.file), &clip, &[Some(SB_SINK)]).unwrap();
            tokio::time::sleep(Duration::from_millis(600)).await;
            let raw = mira_platform::audio::pulse::sink_inputs().await.unwrap();
            let sinks = sinks().await.unwrap();
            let sb = sinks.iter().find(|(_, (n, _))| n == SB_SINK).map(|(i, _)| *i).unwrap();
            let mine: Vec<_> = raw.iter().filter_map(stream_of).filter(|s| s.app == APP_NAME).collect();
            println!("{f}: {mine:?}");
            assert!(mine.iter().any(|s| s.sink == sb), "{f} plays into the mix");
            assert!(streams().await.unwrap().iter().all(|s| s.app != APP_NAME), "own streams are hidden");
            for k in kids.iter_mut() {
                let st = tokio::time::timeout(Duration::from_secs(5), k.wait()).await.expect("clip ends").unwrap();
                assert!(st.success(), "{f}: {st:?}");
            }
        }

        // A crashed daemon's leftovers go first.
        unload_stale().await;
        assert!(ours().await.is_empty(), "stale cleanup");
        drop(dev);
        assert_eq!(defaults().await, before, "defaults untouched");

        let dev = create_devices(mic).await.unwrap();
        remove_devices(dev).await;
        assert!(ours().await.is_empty(), "removed");
        assert_eq!(defaults().await, before, "defaults untouched");
    }
}
