//! PipeWire / PulseAudio through `pactl` (works with pipewire-pulse).
//! `pactl subscribe` pushes change events; on each burst we re-read the
//! state as JSON. No native libraries to link, nothing to break on upgrades.

use crate::{PlatformError, Result};
use mira_proto::{AudioState, AudioStream};
use serde_json::Value;
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex as StdMutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;
use tracing::{debug, warn};

pub struct Pactl {
    state: watch::Receiver<AudioState>,
}

impl Pactl {
    /// Returns at once; the state fills in from the background. Reading it
    /// takes five pactl calls (~40 ms), and while PipeWire is restarting or
    /// not up yet (e.g. a Bluetooth device just connected, or right after
    /// login) it can take seconds: the daemon shouldn't wait for either
    /// before it listens. Phones get the state as soon as it's read.
    pub async fn start() -> Result<Self> {
        // No pactl at all: audio control really isn't available.
        if !on_path("pactl") {
            return Err(PlatformError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "pactl not found",
            )));
        }
        let (tx, rx) = watch::channel(AudioState::default());
        tokio::spawn(async move {
            // Retry for a few seconds rather than give up on audio; the
            // watch loop keeps trying after that.
            for attempt in 0..10 {
                match read_state().await {
                    Ok(st) => {
                        tx.send_replace(st);
                        break;
                    }
                    Err(e) if attempt == 9 => {
                        debug!(%e, "audio not ready yet");
                        warn!("audio server not reachable yet; will keep trying");
                    }
                    Err(e) => {
                        debug!(%e, attempt, "audio not ready yet");
                        tokio::time::sleep(Duration::from_millis(800)).await;
                    }
                }
            }
            watch_loop(tx).await;
        });
        Ok(Self { state: rx })
    }

    pub fn state(&self) -> watch::Receiver<AudioState> {
        self.state.clone()
    }

    pub async fn set_volume(&self, target: &str, volume: f32) -> Result<()> {
        let pct = format!("{}%", (volume * 100.0).round() as i32);
        // A slider drag sends dozens of these: only the newest one runs.
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        LATEST.lock().unwrap().insert(target.to_string(), seq);
        let _turn = TURN.lock().await;
        if LATEST.lock().unwrap().get(target) != Some(&seq) {
            return Ok(());
        }
        for (kind, obj) in self.resolve(target).await? {
            pactl(&[&format!("set-{kind}-volume"), &obj, &pct]).await?;
        }
        Ok(())
    }

    /// Make `out:<sink>` / `in:<source>` the default device.
    pub async fn set_default(&self, target: &str) -> Result<()> {
        match target.split_once(':') {
            Some(("out", name)) => pactl(&["set-default-sink", name]).await.map(|_| ()),
            Some(("in", name)) => pactl(&["set-default-source", name]).await.map(|_| ()),
            _ => Err(PlatformError::Other(format!("not a device: `{target}`"))),
        }
    }

    pub async fn set_mute(&self, target: &str, mute: Option<bool>) -> Result<()> {
        let arg = match mute {
            Some(true) => "1".to_string(),
            Some(false) => "0".to_string(),
            None => {
                // Toggle per app as a whole, not per stream.
                let cur = crate::audio::find(&self.state.borrow(), target).map(|s| s.mute);
                match cur {
                    Some(m) => if m { "0" } else { "1" }.to_string(),
                    None => "toggle".to_string(),
                }
            }
        };
        for (kind, obj) in self.resolve(target).await? {
            pactl(&[&format!("set-{kind}-mute"), &obj, &arg]).await?;
        }
        Ok(())
    }

    /// Target id -> list of (pactl object kind, object name/index).
    async fn resolve(&self, target: &str) -> Result<Vec<(&'static str, String)>> {
        Ok(match target {
            "out:default" => vec![("sink", "@DEFAULT_SINK@".into())],
            "in:default" => vec![("source", "@DEFAULT_SOURCE@".into())],
            t if t.starts_with("out:") => vec![("sink", t[4..].to_string())],
            t if t.starts_with("in:") => vec![("source", t[3..].to_string())],
            t if t.starts_with("app:") => {
                let app = &t[4..];
                let streams = list("sink-inputs").await?;
                let idx: Vec<_> = streams
                    .iter()
                    .filter(|s| app_name(s) == app)
                    .filter_map(|s| s["index"].as_u64())
                    .map(|i| ("sink-input", i.to_string()))
                    .collect();
                if idx.is_empty() {
                    return Err(PlatformError::Other(format!(
                        "no audio stream for app `{app}`"
                    )));
                }
                idx
            }
            other => {
                return Err(PlatformError::Other(format!(
                    "unknown audio target `{other}`"
                )));
            }
        })
    }
}

/// Whether `exe` is a file in one of the PATH directories (what spawning it
/// would find), without spawning anything.
fn on_path(exe: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(exe).is_file()))
}

async fn watch_loop(tx: watch::Sender<AudioState>) {
    loop {
        let mut cmd = Command::new("pactl");
        cmd.arg("subscribe")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // Dies with us however we die (kill, crash): a leftover subscriber
        // holds one of PipeWire's few client slots, and once they're gone
        // every volume/mute call is refused.
        // SAFETY: prctl is async-signal-safe; nothing else runs here.
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        let child = cmd.spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                warn!(%e, "pactl subscribe failed; audio state won't update live");
                return;
            }
        };
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        // (Re)connected: read everything now, without waiting for an event.
        refresh(&tx).await;
        while let Ok(Some(line)) = lines.next_line().await {
            if !(line.contains("sink") || line.contains("source") || line.contains("server")) {
                continue;
            }
            // Debounce: one change usually comes as a burst of events.
            let _ = tokio::time::timeout(Duration::from_millis(40), async {
                while let Ok(Some(_)) = lines.next_line().await {}
            })
            .await;
            refresh(&tx).await;
        }
        // pactl exited (e.g. PipeWire restarted): resubscribe.
        if tx.is_closed() {
            return;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn refresh(tx: &watch::Sender<AudioState>) {
    match read_state().await {
        Ok(st) => {
            tx.send_if_modified(|cur| {
                let changed = *cur != st;
                *cur = st;
                changed
            });
        }
        Err(e) => debug!(%e, "audio refresh failed"),
    }
}

async fn read_state() -> Result<AudioState> {
    // One at a time: with some setups (e.g. Bluetooth audio connected)
    // pipewire-pulse drops parallel client connections.
    let sinks = list("sinks").await?;
    let sources = list("sources").await?;
    let inputs = list("sink-inputs").await?;
    let def_sink = pactl(&["get-default-sink"]).await?;
    let def_source = pactl(&["get-default-source"]).await?;
    let (def_sink, def_source) = (def_sink.trim().to_string(), def_source.trim().to_string());

    let device = |prefix: &str, v: &Value, default: &str| {
        let name = v["name"].as_str().unwrap_or_default();
        AudioStream {
            id: format!("{prefix}:{name}"),
            label: v["description"].as_str().unwrap_or(name).to_string(),
            volume: volume(v),
            mute: v["mute"].as_bool().unwrap_or(false),
            is_default: name == default,
        }
    };
    let outputs = sinks.iter().map(|v| device("out", v, &def_sink)).collect();
    let inputs_dev = sources
        .iter()
        .filter(|v| !v["name"].as_str().unwrap_or_default().ends_with(".monitor"))
        .map(|v| device("in", v, &def_source))
        .collect();

    // One row per application, even if it has several streams.
    let mut apps: Vec<AudioStream> = Vec::new();
    for s in &inputs {
        let name = app_name(s);
        if name.is_empty() {
            continue;
        }
        if apps.iter().any(|a| a.id == format!("app:{name}")) {
            continue;
        }
        apps.push(AudioStream {
            id: format!("app:{name}"),
            label: name.to_string(),
            volume: volume(s),
            mute: s["mute"].as_bool().unwrap_or(false),
            is_default: false,
        });
    }
    Ok(AudioState {
        outputs,
        inputs: inputs_dev,
        apps,
    })
}

fn app_name(v: &Value) -> &str {
    let p = &v["properties"];
    p["application.name"]
        .as_str()
        .or_else(|| p["application.process.binary"].as_str())
        .unwrap_or_default()
}

/// Average channel volume, 1.0 = 100%.
fn volume(v: &Value) -> f32 {
    let Some(chans) = v["volume"].as_object() else {
        return 0.0;
    };
    let vals: Vec<f64> = chans.values().filter_map(|c| c["value"].as_f64()).collect();
    if vals.is_empty() {
        return 0.0;
    }
    (vals.iter().sum::<f64>() / vals.len() as f64 / 65536.0) as f32
}

async fn list(what: &str) -> Result<Vec<Value>> {
    let out = pactl(&["-f", "json", "list", what]).await?;
    match serde_json::from_str(&out)? {
        Value::Array(a) => Ok(a),
        _ => Ok(vec![]),
    }
}

/// Volume changes in arrival order, newest wins (see [`Pactl::set_volume`]).
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static SEQ: AtomicU64 = AtomicU64::new(0);
static LATEST: LazyLock<StdMutex<HashMap<String, u64>>> = LazyLock::new(Default::default);

async fn pactl(args: &[&str]) -> Result<String> {
    // PipeWire refuses bursts of parallel clients: retry briefly.
    let mut last = None;
    for attempt in 0..3 {
        match pactl_once(args).await {
            Err(PlatformError::Other(m)) if m.contains("Connection") && attempt < 2 => {
                last = Some(m);
                tokio::time::sleep(Duration::from_millis(80 * (attempt + 1))).await;
            }
            r => return r,
        }
    }
    Err(PlatformError::Other(last.unwrap_or_default()))
}

async fn pactl_once(args: &[&str]) -> Result<String> {
    let out = Command::new("pactl")
        .args(args)
        .output()
        .await
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                PlatformError::Other(
                    "`pactl` not found (install libpulse / pulseaudio-utils)".into(),
                )
            } else {
                e.into()
            }
        })?;
    if !out.status.success() {
        return Err(PlatformError::Other(format!(
            "pactl {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod live {
    /// `cargo test -p mira-platform live_audio -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_audio() {
        for what in ["sinks", "sources", "sink-inputs"] {
            let t = std::time::Instant::now();
            let r = super::list(what).await.map(|v| v.len());
            println!("{what}: {r:?} in {:?}", t.elapsed());
        }
        for a in [&["get-default-sink"][..], &["get-default-source"][..]] {
            println!("{a:?}: {:?}", super::pactl(a).await);
        }
        println!(
            "state: {:?}",
            super::read_state().await.map(|s| s.outputs.len())
        );
    }
}
