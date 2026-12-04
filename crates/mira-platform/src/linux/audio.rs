//! PipeWire / PulseAudio: a native libpulse connection (see [super::pulse];
//! works with pipewire-pulse), with `pactl` as the fallback whenever that
//! connection isn't up. Change events say which object type changed; each
//! burst re-reads only those types.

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

/// The native connection, if it came up (once, at the first start).
static PULSE: std::sync::OnceLock<Option<super::pulse::Pulse>> = std::sync::OnceLock::new();

/// The native connection while it's up; None means "use pactl".
fn pulse() -> Option<&'static super::pulse::Pulse> {
    PULSE.get().and_then(Option::as_ref).filter(|p| p.connected())
}

impl Pactl {
    /// Returns at once; the state fills in from the background. Reading it
    /// takes five pactl calls (~40 ms), and while PipeWire is restarting or
    /// not up yet (e.g. a Bluetooth device just connected, or right after
    /// login) it can take seconds: the daemon shouldn't wait for either
    /// before it listens. Phones get the state as soon as it's read.
    pub async fn start() -> Result<Self> {
        // Without pactl only the native connection can do audio: find out
        // now (a quick local connect) so callers learn audio is unavailable.
        if !on_path("pactl") {
            if PULSE.get().is_none() {
                let p = tokio::task::spawn_blocking(super::pulse::Pulse::start).await.ok().flatten();
                let _ = PULSE.set(p);
            }
            if pulse().is_none() {
                return Err(PlatformError::Io(std::io::Error::new(std::io::ErrorKind::NotFound, "pactl not found")));
            }
        }
        let (tx, rx) = watch::channel(AudioState::default());
        tokio::spawn(async move {
            if PULSE.get().is_none() {
                let p = tokio::task::spawn_blocking(super::pulse::Pulse::start).await.ok().flatten();
                let _ = PULSE.set(p);
            }
            // PipeWire may be restarting right now (e.g. a Bluetooth device
            // just connected): retry for a few seconds; the watch loop keeps
            // trying after that.
            let mut initial = None;
            for attempt in 0..10 {
                match read_all().await {
                    Ok(raw) => {
                        initial = Some(raw);
                        break;
                    }
                    Err(e) => {
                        debug!(%e, attempt, "audio not ready yet");
                        tokio::time::sleep(Duration::from_millis(800)).await;
                    }
                }
            }
            if initial.is_none() {
                warn!("audio server not reachable yet; will keep trying");
            }
            let raw = initial.unwrap_or_default();
            tx.send_replace(build(&raw));
            watch_loop(tx, raw).await;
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
        let n = (volume * 100.0).round() as i32;
        for (kind, obj) in self.resolve(target).await? {
            if let Some(p) = pulse() {
                match p.set_volume(kind, &obj, n).await {
                    Ok(()) => continue,
                    Err(e) => debug!(%e, "native volume failed; trying pactl"),
                }
            }
            pactl(&[&format!("set-{kind}-volume"), &obj, &pct]).await?;
        }
        Ok(())
    }

    /// Make `out:<sink>` / `in:<source>` the default device.
    pub async fn set_default(&self, target: &str) -> Result<()> {
        let (sink, name) = match target.split_once(':') {
            Some(("out", name)) => (true, name),
            Some(("in", name)) => (false, name),
            _ => return Err(PlatformError::Other(format!("not a device: `{target}`"))),
        };
        if let Some(p) = pulse() {
            match p.set_default(sink, name).await {
                Ok(()) => return Ok(()),
                Err(e) => debug!(%e, "native default device failed; trying pactl"),
            }
        }
        let cmd = if sink { "set-default-sink" } else { "set-default-source" };
        pactl(&[cmd, name]).await.map(|_| ())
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
            if let Some(p) = pulse()
                && arg != "toggle"
            {
                match p.set_mute(kind, &obj, arg == "1").await {
                    Ok(()) => continue,
                    Err(e) => debug!(%e, "native mute failed; trying pactl"),
                }
            }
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

/// Bumped on microphone recording changes (source-output events), for
/// [crate::audio::mic_changes].
pub(crate) static MIC: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::Sender::new(0));

fn mic_changed() {
    MIC.send_modify(|n| *n = n.wrapping_add(1));
}

/// Bumped when playback streams or outputs change (a stream starts, stops
/// or moves to another output), for [crate::audio::stream_changes]. The
/// app mixer state alone doesn't show a move.
pub(crate) static STREAMS: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::Sender::new(0));

fn streams_changed() {
    STREAMS.send_modify(|n| *n = n.wrapping_add(1));
}

/// Loaded modules as `{index, name, argument}`.
pub(crate) async fn modules() -> Result<Vec<Value>> {
    if let Some(p) = pulse() {
        match p.list("modules").await {
            Ok(v) => return Ok(v),
            Err(e) => debug!(%e, "native module list failed; trying pactl"),
        }
    }
    // pactl's JSON list has no indexes: the short one does
    // ("<index>\t<name>\t<argument>\t…").
    let out = pactl(&["list", "short", "modules"]).await?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            let index: u32 = f.next()?.trim().parse().ok()?;
            let name = f.next().unwrap_or_default();
            let argument = f.next().unwrap_or_default();
            Some(serde_json::json!({ "index": index, "name": name, "argument": argument }))
        })
        .collect())
}

/// `pactl load-module <name> <argument>`: the module's index.
pub(crate) async fn load_module(name: &str, argument: &str) -> Result<u32> {
    if let Some(p) = pulse() {
        match p.load_module(name, argument).await {
            Ok(i) => return Ok(i),
            Err(e) => debug!(%e, "native load-module failed; trying pactl"),
        }
    }
    let out = pactl(&["load-module", name, argument]).await?;
    out.trim().parse().map_err(|_| PlatformError::Other(format!("pactl load-module {name}: unexpected answer `{}`", out.trim())))
}

pub(crate) async fn unload_module(index: u32) -> Result<()> {
    if let Some(p) = pulse() {
        match p.unload_module(index).await {
            Ok(()) => return Ok(()),
            Err(e) => debug!(%e, "native unload-module failed; trying pactl"),
        }
    }
    pactl(&["unload-module", &index.to_string()]).await.map(|_| ())
}

/// Moves playback stream (sink input) `index` to output `sink` (its name).
pub(crate) async fn move_sink_input(index: u32, sink: &str) -> Result<()> {
    if let Some(p) = pulse() {
        match p.move_sink_input(index, sink).await {
            Ok(()) => return Ok(()),
            Err(e) => debug!(%e, "native move failed; trying pactl"),
        }
    }
    pactl(&["move-sink-input", &index.to_string(), sink]).await.map(|_| ())
}

/// Moves recording stream (source output) `index` to input `source`.
pub(crate) async fn move_source_output(index: u32, source: &str) -> Result<()> {
    if let Some(p) = pulse() {
        match p.move_source_output(index, source).await {
            Ok(()) => return Ok(()),
            Err(e) => debug!(%e, "native move failed; trying pactl"),
        }
    }
    pactl(&["move-source-output", &index.to_string(), source]).await.map(|_| ())
}

/// The default output and input names (`out:`/`in:` without the prefix).
pub(crate) async fn default_names() -> Result<(String, String)> {
    defaults().await
}

/// One playback stream's volume (every channel), 1.0 = 100%.
pub(crate) async fn set_sink_input_volume(index: u32, volume: f32) -> Result<()> {
    let n = (volume.clamp(0.0, 1.5) * 100.0).round() as i32;
    if let Some(p) = pulse() {
        match p.set_volume("sink-input", &index.to_string(), n).await {
            Ok(()) => return Ok(()),
            Err(e) => debug!(%e, "native volume failed; trying pactl"),
        }
    }
    pactl(&["set-sink-input-volume", &index.to_string(), &format!("{n}%")]).await.map(|_| ())
}

/// What `pactl list` / `info` said last, per object type, so an event
/// re-reads only its own type.
#[derive(Default)]
struct Raw {
    sinks: Vec<Value>,
    sources: Vec<Value>,
    inputs: Vec<Value>,
    def_sink: String,
    def_source: String,
}

/// Object types to re-read after a burst of events.
#[derive(Default, Clone, Copy, PartialEq, Debug)]
struct Dirty {
    sinks: bool,
    sources: bool,
    inputs: bool,
    server: bool,
    mic: bool,
}

impl Dirty {
    /// One `pactl subscribe` line: "Event 'change' on sink-input #42".
    fn add(&mut self, line: &str) {
        let Some((head, rest)) = line.split_once(" on ") else { return };
        let what = rest.split(" #").next().unwrap_or(rest).trim();
        let added_or_removed = head.contains("'new'") || head.contains("'remove'");
        match what {
            "sink" => self.sinks = true,
            "source" => self.sources = true,
            "sink-input" => self.inputs = true,
            "server" => self.server = true,
            "source-output" => self.mic = true,
            _ => {}
        }
        // A device coming or going can move the default with it.
        if added_or_removed && matches!(what, "sink" | "source") {
            self.server = true;
        }
    }

    fn state(&self) -> bool {
        self.sinks || self.sources || self.inputs || self.server
    }
}

async fn watch_loop(tx: watch::Sender<AudioState>, mut raw: Raw) {
    if let Some(p) = PULSE.get().and_then(Option::as_ref) {
        // Native events: no `pactl subscribe` process at all. (The
        // connection reports ALL right away; start() just read it all.)
        p.take_changes();
        mic_changed();
        loop {
            let mut bits = p.changes().await;
            // Coalesce: one change usually comes as a burst of events.
            tokio::time::sleep(Duration::from_millis(50)).await;
            bits |= p.take_changes();
            use super::pulse as b;
            if bits & b::SOURCE_OUTPUTS != 0 {
                mic_changed();
            }
            if bits & (b::SINK_INPUTS | b::SINKS) != 0 {
                streams_changed();
            }
            let dirty = Dirty {
                sinks: bits & b::SINKS != 0,
                sources: bits & b::SOURCES != 0,
                inputs: bits & b::SINK_INPUTS != 0,
                server: bits & b::SERVER != 0,
                mic: false,
            };
            if dirty.state() {
                refresh(&tx, &mut raw, dirty).await;
            }
            if tx.is_closed() {
                return;
            }
        }
    }
    let mut first = true;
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
        // (Re)connected: read everything now, without waiting for an event
        // (start() just read it all for the first connection).
        let all = Dirty { sinks: true, sources: true, inputs: true, server: true, mic: true };
        if !first {
            refresh(&tx, &mut raw, all).await;
        }
        first = false;
        mic_changed();
        while let Ok(Some(line)) = lines.next_line().await {
            let mut dirty = Dirty::default();
            dirty.add(&line);
            if dirty == Dirty::default() {
                continue;
            }
            // Coalesce: one change usually comes as a burst of events.
            let _ = tokio::time::timeout(Duration::from_millis(50), async {
                while let Ok(Some(l)) = lines.next_line().await {
                    dirty.add(&l);
                }
            })
            .await;
            if dirty.mic {
                mic_changed();
            }
            if dirty.inputs || dirty.sinks {
                streams_changed();
            }
            if dirty.state() {
                refresh(&tx, &mut raw, dirty).await;
            }
        }
        // pactl exited (e.g. PipeWire restarted): resubscribe.
        if tx.is_closed() {
            return;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Re-reads only the types in `dirty` (one pactl call each, instead of all
/// five on every event), then rebuilds the state.
async fn refresh(tx: &watch::Sender<AudioState>, raw: &mut Raw, dirty: Dirty) {
    // One at a time: with some setups (e.g. Bluetooth audio connected)
    // pipewire-pulse drops parallel client connections.
    let res: Result<()> = async {
        if dirty.sinks {
            raw.sinks = list("sinks").await?;
        }
        if dirty.sources {
            raw.sources = list("sources").await?;
        }
        if dirty.inputs {
            raw.inputs = list("sink-inputs").await?;
        }
        if dirty.server {
            (raw.def_sink, raw.def_source) = defaults().await?;
        }
        Ok(())
    }
    .await;
    if let Err(e) = res {
        debug!(%e, "audio refresh failed");
        return;
    }
    let st = build(raw);
    tx.send_if_modified(|cur| {
        let changed = *cur != st;
        *cur = st;
        changed
    });
}

async fn read_all() -> Result<Raw> {
    // One at a time (see refresh).
    let sinks = list("sinks").await?;
    let sources = list("sources").await?;
    let inputs = list("sink-inputs").await?;
    let (def_sink, def_source) = defaults().await?;
    Ok(Raw { sinks, sources, inputs, def_sink, def_source })
}

/// The default sink and source: one `pactl info` (pactl ≥ 16 speaks JSON
/// there), else the two older get-default-* calls.
async fn defaults() -> Result<(String, String)> {
    if let Some(p) = pulse() {
        match p.defaults().await {
            Ok(d) => return Ok(d),
            Err(e) => debug!(%e, "native server info failed; trying pactl"),
        }
    }
    if let Ok(out) = pactl(&["-f", "json", "info"]).await
        && let Ok(v) = serde_json::from_str::<Value>(&out)
        && let (Some(sink), Some(source)) = (v["default_sink_name"].as_str(), v["default_source_name"].as_str())
    {
        return Ok((sink.to_string(), source.to_string()));
    }
    let def_sink = pactl(&["get-default-sink"]).await?;
    let def_source = pactl(&["get-default-source"]).await?;
    Ok((def_sink.trim().to_string(), def_source.trim().to_string()))
}

fn build(raw: &Raw) -> AudioState {
    let (def_sink, def_source) = (raw.def_sink.as_str(), raw.def_source.as_str());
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
    let outputs = raw.sinks.iter().map(|v| device("out", v, def_sink)).collect();
    let inputs_dev = raw
        .sources
        .iter()
        .filter(|v| !v["name"].as_str().unwrap_or_default().ends_with(".monitor"))
        .map(|v| device("in", v, def_source))
        .collect();

    // One row per application, even if it has several streams.
    let mut apps: Vec<AudioStream> = Vec::new();
    for s in &raw.inputs {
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
    AudioState {
        outputs,
        inputs: inputs_dev,
        apps,
    }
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

/// `pactl -f json list <what>`'s objects, natively while connected.
pub(crate) async fn list(what: &str) -> Result<Vec<Value>> {
    if let Some(p) = pulse() {
        match p.list(what).await {
            Ok(v) => return Ok(v),
            Err(e) => debug!(%e, what, "native list failed; trying pactl"),
        }
    }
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
mod tests {
    use super::Dirty;

    #[test]
    fn events_pick_what_to_reread() {
        let d = |lines: &[&str]| {
            let mut d = Dirty::default();
            for l in lines {
                d.add(l);
            }
            d
        };
        assert_eq!(d(&["Event 'change' on sink-input #42"]), Dirty { inputs: true, ..Default::default() });
        assert_eq!(d(&["Event 'change' on sink #45"]), Dirty { sinks: true, ..Default::default() });
        assert_eq!(d(&["Event 'new' on source #3"]), Dirty { sources: true, server: true, ..Default::default() });
        assert_eq!(d(&["Event 'remove' on source-output #9"]), Dirty { mic: true, ..Default::default() });
        assert_eq!(d(&["Event 'change' on server"]), Dirty { server: true, ..Default::default() });
        assert_eq!(d(&["Event 'change' on card #1", "Event 'new' on client #7"]), Dirty::default());
        assert!(!d(&["Event 'new' on source-output #1"]).state());
    }
}

#[cfg(test)]
mod live {
    /// How soon a native event arrives: a monitor recording (harmless,
    /// silent) starts and stops.
    /// `cargo test -p mira-platform native_event_latency -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn native_event_latency() {
        use super::super::pulse as b;
        let p = tokio::task::spawn_blocking(b::Pulse::start).await.unwrap().expect("native connection");
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        p.take_changes();
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let mut child = tokio::process::Command::new("parec")
                .args(["-d", "@DEFAULT_MONITOR@", "--raw"])
                .stdout(std::process::Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            loop {
                if p.changes().await & b::SOURCE_OUTPUTS != 0 {
                    break;
                }
            }
            println!("source-output event {:?} after spawning parec", t.elapsed());
            let _ = child.kill().await;
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            p.take_changes();
        }
    }

    /// Native and pactl read the same state.
    /// `cargo test -p mira-platform native_matches_pactl -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn native_matches_pactl() {
        let p = tokio::task::spawn_blocking(super::super::pulse::Pulse::start).await.unwrap().expect("native connection");
        let mut native = super::Raw::default();
        let t = std::time::Instant::now();
        native.sinks = p.list("sinks").await.unwrap();
        native.sources = p.list("sources").await.unwrap();
        native.inputs = p.list("sink-inputs").await.unwrap();
        (native.def_sink, native.def_source) = p.defaults().await.unwrap();
        let outs = p.list("source-outputs").await.unwrap();
        println!("native: {:?} ({} source-outputs)", t.elapsed(), outs.len());
        let t = std::time::Instant::now();
        let mut cli = super::Raw::default();
        for (what, dst) in [("sinks", &mut cli.sinks), ("sources", &mut cli.sources), ("sink-inputs", &mut cli.inputs)] {
            let out = super::pactl(&["-f", "json", "list", what]).await.unwrap();
            *dst = serde_json::from_str(&out).unwrap();
        }
        cli.def_sink = super::pactl(&["get-default-sink"]).await.unwrap().trim().into();
        cli.def_source = super::pactl(&["get-default-source"]).await.unwrap().trim().into();
        println!("pactl: {:?}", t.elapsed());
        assert_eq!(super::build(&native), super::build(&cli));
        println!("{:#?}", super::build(&native));
    }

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
            super::read_all().await.map(|r| super::build(&r).outputs.len())
        );
    }
}

/// Whether `exe` is a file in one of the PATH directories (what spawning it
/// would find), without spawning anything.
fn on_path(exe: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(exe).is_file()))
}
