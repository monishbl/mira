//! Phone media on the PC (M5): phone mic → virtual microphone, phone camera
//! → virtual webcam, PC audio → phone.
//!
//! Linux: PipeWire (virtual source via pactl + pw-cat), v4l2loopback +
//! ffmpeg for the camera, parec for the speaker monitor.
//! Windows: WASAPI loopback for PC audio; the phone mic plays into a
//! virtual audio driver's output (its input is the mic apps pick). The
//! camera is a Windows 11 virtual camera ("Mira Phone Camera",
//! `MFCreateVirtualCamera` + Mira's media source DLL, crates/mira-vcam):
//! mirad decodes the H.264 with Media Foundation and hands NV12 frames to
//! the source (see mira_platform::vcam).

use anyhow::{Context, Result, anyhow, bail};
use bytes::Bytes;
use std::process::Stdio;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

/// Hidden sink the phone's audio plays into; its monitor feeds the mic.
pub const MIC_SINK: &str = "mira_phone_mic_sink";
/// The microphone apps see.
pub const MIC_NODE: &str = "mira_phone_mic";
pub const CAMERA_LABEL: &str = "Mira Phone Camera";

/// A running media sink. Dropping it stops the helper process and removes
/// any virtual device it created.
pub struct Sink {
    tx: mpsc::Sender<Bytes>,
    child: Option<Child>,
    modules: Vec<String>,
    /// Human-readable target, e.g. "Mira Phone Mic".
    pub target: String,
    /// H.264 (the camera): after a lost packet nothing decodes until the
    /// next key frame, so the rest is skipped rather than shown broken.
    video: bool,
    broken: std::sync::atomic::AtomicBool,
    /// The phone mic's turn (see [`MIC_TURN`]); 0 for anything else.
    turn: u64,
}

/// Phones using the PC's mic, camera or sound right now.
static LIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Counts one while held.
pub struct Live(());

impl Live {
    pub fn new() -> Self {
        LIVE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self(())
    }

    pub fn any() -> bool {
        LIVE.load(std::sync::atomic::Ordering::Relaxed) > 0
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// There is one "Mira Phone Mic": the last phone to open it has it.
static MIC_TURN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn next_mic_turn() -> u64 {
    MIC_TURN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

/// Does this Annex-B packet start a new picture sequence (SPS or IDR)?
fn starts_picture(b: &[u8]) -> bool {
    b.windows(4).any(|w| w[..3] == [0, 0, 1] && matches!(w[3] & 0x1f, 5 | 7))
}

impl Sink {
    /// Queues one datagram. Drops it when the helper falls behind (media is
    /// realtime; stale data is worse than a gap).
    /// `Err` = this stream is over (why): its helper stopped, or another
    /// phone took the microphone.
    pub fn push(&self, payload: Bytes) -> Result<(), &'static str> {
        use std::sync::atomic::Ordering::Relaxed;
        if self.turn != 0 && self.turn != MIC_TURN.load(Relaxed) {
            return Err("Another phone is the PC's microphone now");
        }
        if self.video && self.broken.load(Relaxed) {
            if !starts_picture(&payload) {
                return Ok(());
            }
            self.broken.store(false, Relaxed);
        }
        match self.tx.try_send(payload) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.broken.store(true, Relaxed);
                Ok(())
            }
            Err(mpsc::error::TrySendError::Closed(_)) => Err("It stopped on the PC. Turn it on again"),
        }
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.start_kill();
        }
        // Remove the virtual mic (remap source first, then its sink).
        for m in self.modules.drain(..).rev() {
            let _ = std::process::Command::new("pactl")
                .args(["unload-module", &m])
                .output();
        }
    }
}

fn spawn_writer(mut child: Child, cap: usize) -> Result<(mpsc::Sender<Bytes>, Child)> {
    let mut stdin = child.stdin.take().context("helper has no stdin")?;
    let (tx, mut rx) = mpsc::channel::<Bytes>(cap);
    tokio::spawn(async move {
        while let Some(b) = rx.recv().await {
            if stdin.write_all(&b).await.is_err() {
                return;
            }
        }
    });
    Ok((tx, child))
}

/// Phone mic packets are 20 ms. More than this many waiting is delay the
/// caller hears, and it would stay: the helper plays exactly as fast as
/// the phone records.
const PCM_HIGH: usize = 8;
const PCM_KEEP: usize = 3;

/// Drops the oldest packets when too many wait.
fn catch_up(rx: &mut mpsc::Receiver<Bytes>, mut b: Bytes) -> Bytes {
    if rx.len() > PCM_HIGH {
        while rx.len() > PCM_KEEP {
            match rx.try_recv() {
                Ok(next) => b = next,
                Err(_) => break,
            }
        }
    }
    b
}

/// Like [`spawn_writer`], for live sound: what's late is skipped.
fn spawn_pcm_writer(mut child: Child) -> Result<(mpsc::Sender<Bytes>, Child)> {
    let mut stdin = child.stdin.take().context("helper has no stdin")?;
    // A pipe holds 64 KiB by default: most of a second of sound, unseen.
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: a plain fcntl on a pipe we own; a refusal changes nothing.
        unsafe { libc::fcntl(stdin.as_raw_fd(), libc::F_SETPIPE_SZ, 8192) };
    }
    let (tx, mut rx) = mpsc::channel::<Bytes>(64);
    tokio::spawn(async move {
        while let Some(b) = rx.recv().await {
            let b = catch_up(&mut rx, b);
            if stdin.write_all(&b).await.is_err() {
                return;
            }
        }
    });
    Ok((tx, child))
}

async fn run(cmd: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(cmd)
        .args(args)
        .output()
        .await
        .with_context(|| format!("running {cmd}"))?;
    if !out.status.success() {
        bail!(
            "{cmd} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Removes virtual mics left behind by a crashed daemon.
async fn unload_stale_mic() {
    let Ok(list) = run("pactl", &["list", "short", "modules"]).await else {
        return;
    };
    for line in list
        .lines()
        .filter(|l| l.contains(MIC_NODE) || l.contains(MIC_SINK))
    {
        if let Some(id) = line.split_whitespace().next() {
            let _ = run("pactl", &["unload-module", id]).await;
        }
    }
}

/// Phone mic → "Mira Phone Mic" (a PipeWire virtual source any app can use).
pub async fn open_mic(rate: u32, channels: u8, windows_device: &str) -> Result<Sink> {
    if cfg!(any(windows, target_os = "macos")) {
        return open_mic_wasapi(rate, channels, windows_device);
    }
    if !cfg!(target_os = "linux") {
        bail!("phone mic isn't supported on this OS yet");
    }
    let (rate, channels) = (rate.clamp(8000, 96000), channels.clamp(1, 2));
    unload_stale_mic().await;
    let map = if channels == 1 {
        "mono"
    } else {
        "front-left,front-right"
    };
    let sink = run(
        "pactl",
        &[
            "load-module",
            "module-null-sink",
            &format!("sink_name={MIC_SINK}"),
            "sink_properties=device.description=Mira\\ Phone\\ Mic\\ (input)",
            &format!("channel_map={map}"),
            &format!("rate={rate}"),
        ],
    )
    .await
    .context("creating the virtual microphone sink")?;
    let source = run(
        "pactl",
        &[
            "load-module",
            "module-remap-source",
            &format!("master={MIC_SINK}.monitor"),
            &format!("source_name={MIC_NODE}"),
            "source_properties=device.description=Mira\\ Phone\\ Mic",
            &format!("channel_map={map}"),
        ],
    )
    .await;
    let source = match source {
        Ok(s) => s,
        Err(e) => {
            let _ = run("pactl", &["unload-module", &sink]).await;
            return Err(e.context("creating the virtual microphone"));
        }
    };
    let modules = vec![sink, source];
    let child = Command::new("pw-cat")
        .args(["-p", "-a", "--target", MIC_SINK, "--format", "s16"])
        .args([
            "--rate",
            &rate.to_string(),
            "--channels",
            &channels.to_string(),
            "--latency",
            "40ms",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn();
    let child = match child {
        Ok(c) => c,
        Err(e) => {
            for m in modules.iter().rev() {
                let _ = run("pactl", &["unload-module", m]).await;
            }
            return Err(anyhow!("starting pw-cat: {e}"));
        }
    };
    let (tx, child) = spawn_pcm_writer(child)?;
    info!(rate, channels, "phone mic streaming to 'Mira Phone Mic'");
    Ok(Sink {
        tx,
        child: Some(child),
        modules,
        target: "Mira Phone Mic".into(),
        video: false,
        broken: Default::default(),
        turn: next_mic_turn(),
    })
}

/// Windows (WASAPI) and macOS (an AudioQueue): play the phone mic into a
/// virtual audio cable's playback side; apps pick its microphone side.
/// `device` (config) names the output; empty = Windows: the first cable
/// found (VB-CABLE, Virtual-Audio-Driver…); macOS: BlackHole (its
/// "BlackHole 2ch" input is then the mic to pick).
fn open_mic_wasapi(rate: u32, channels: u8, device: &str) -> Result<Sink> {
    let (hint, mic) = if !device.trim().is_empty() {
        (device.to_string(), String::new())
    } else if cfg!(target_os = "macos") {
        ("BlackHole".to_string(), String::new())
    } else {
        let c = mira_platform::pcm::virtual_cables()
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("No virtual microphone found. {}", mira_platform::pcm::CABLE_HELP))?;
        (c.render_id, c.capture.unwrap_or(c.render))
    };
    let play =
        mira_platform::pcm::play_to(&hint, rate.clamp(8000, 96000), channels.clamp(1, 2) as u16)
            .map_err(|e| anyhow!("{e}"))?;
    let (tx, mut rx) = mpsc::channel::<Bytes>(64);
    let target = if mic.is_empty() { format!("{} (virtual mic)", play.device) } else { format!("{mic} (pick it as the microphone)") };
    tokio::spawn(async move {
        while let Some(b) = rx.recv().await {
            play.push(b.to_vec());
        }
    });
    info!(%target, "phone mic streaming");
    Ok(Sink {
        tx,
        child: None,
        modules: vec![],
        target,
        video: false,
        broken: Default::default(),
        turn: next_mic_turn(),
    })
}

/// Finds the v4l2loopback device created for Mira.
fn find_camera_device() -> Option<String> {
    let dir = std::fs::read_dir("/sys/class/video4linux").ok()?;
    for e in dir.flatten() {
        let name = std::fs::read_to_string(e.path().join("name")).unwrap_or_default();
        if name.trim() == CAMERA_LABEL {
            return Some(format!("/dev/{}", e.file_name().to_string_lossy()));
        }
    }
    None
}

/// Phone camera (H.264) → "Mira Phone Camera" (v4l2loopback) via ffmpeg.
pub async fn open_camera(width: u32, height: u32, fps: u32) -> Result<Sink> {
    if cfg!(target_os = "macos") {
        bail!(
            "phone camera on macOS needs a signed CoreMediaIO camera extension, which Mira doesn't ship yet. \
             For now use the phone as a camera through OBS (Media Source + OBS Virtual Camera) or Continuity Camera"
        );
    }
    if cfg!(windows) {
        return open_camera_mf(width, height, fps).await;
    }
    if !cfg!(target_os = "linux") {
        bail!("phone camera isn't supported on this OS yet");
    }
    let dev = find_camera_device().ok_or_else(|| {
        anyhow!(
            "no virtual webcam. Install v4l2loopback and load it: \
             sudo modprobe v4l2loopback exclusive_caps=1 card_label=\"{CAMERA_LABEL}\""
        )
    })?;
    let child = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "warning",
            "-fflags",
            "nobuffer",
            "-flags",
            "low_delay",
        ])
        .args([
            "-probesize",
            "32",
            "-analyzeduration",
            "0",
            "-f",
            "h264",
            "-i",
            "pipe:0",
        ])
        // Raw H.264 has no timestamps: pass frames through as they come.
        .args([
            "-fps_mode",
            "passthrough",
            "-f",
            "v4l2",
            "-pix_fmt",
            "yuv420p",
            &dev,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("starting ffmpeg (is it installed?)")?;
    let mut child = child;
    if let Some(err) = child.stderr.take() {
        tokio::spawn(async move {
            use tokio::io::AsyncBufReadExt;
            let mut lines = tokio::io::BufReader::new(err).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                warn!(ffmpeg = %l, "camera pipeline");
            }
        });
    }
    let (tx, child) = spawn_writer(child, 32)?;
    // Debug: MIRA_CAMERA_DUMP=/path.h264 also saves the raw stream.
    let tx = match std::env::var_os("MIRA_CAMERA_DUMP") {
        Some(path) => {
            let (dtx, mut drx) = mpsc::channel::<Bytes>(64);
            let mut f = tokio::fs::File::create(path).await?;
            let fwd = tx.clone();
            tokio::spawn(async move {
                while let Some(b) = drx.recv().await {
                    let _ = f.write_all(&b).await;
                    let _ = fwd.try_send(b);
                }
            });
            dtx
        }
        None => tx,
    };
    info!(%dev, width, height, fps, "phone camera streaming to virtual webcam");
    Ok(Sink {
        tx,
        child: Some(child),
        modules: vec![],
        target: format!("{CAMERA_LABEL} ({dev})"),
        video: true,
        broken: Default::default(),
        turn: 0,
    })
}

/// Windows 11: phone camera (H.264) → "Mira Phone Camera" (a Media
/// Foundation virtual camera; decoding happens in mira-platform).
async fn open_camera_mf(width: u32, height: u32, fps: u32) -> Result<Sink> {
    use mira_platform::vcam;
    let cam = tokio::task::spawn_blocking(move || vcam::Camera::open(width, height, fps))
        .await?
        .map_err(|e| anyhow!("{e}"))?;
    let (tx, mut rx) = mpsc::channel::<Bytes>(32);
    tokio::spawn(async move {
        while let Some(b) = rx.recv().await {
            cam.push(b);
        }
    });
    info!(width, height, fps, "phone camera streaming to the virtual webcam");
    Ok(Sink {
        tx,
        child: None,
        modules: vec![],
        target: vcam::NAME.into(),
        video: true,
        broken: Default::default(),
        turn: 0,
    })
}

/// PC audio (default output's monitor) → phone, 20 ms datagrams.
pub struct PcAudio {
    _child: Option<Child>,
    _task: Option<tokio::task::JoinHandle<()>>,
    _capture: Option<mira_platform::pcm::Capture>,
}

pub const PC_AUDIO_RATE: u32 = 48_000;
pub const PC_AUDIO_CHANNELS: u8 = 2;

pub fn start_pc_audio(session: mira_link::SessionHandle) -> Result<PcAudio> {
    if cfg!(windows) {
        let capture = mira_platform::pcm::capture_output(
            PC_AUDIO_RATE,
            PC_AUDIO_CHANNELS as u16,
            move |chunk| {
                session.send_datagram(mira_proto::STREAM_PC_AUDIO, Bytes::copy_from_slice(chunk));
            },
        )
        .map_err(|e| anyhow!("{e}"))?;
        info!("streaming PC audio to phone (WASAPI loopback)");
        return Ok(PcAudio {
            _child: None,
            _task: None,
            _capture: Some(capture),
        });
    }
    if cfg!(target_os = "macos") {
        bail!("PC audio to phone isn't supported on macOS yet (it needs a loopback device such as BlackHole set as a multi-output)");
    }
    if !cfg!(target_os = "linux") {
        bail!("PC audio to phone isn't supported on this OS yet");
    }
    let mut child = Command::new("parec")
        .args(["-d", "@DEFAULT_MONITOR@", "--raw", "--format=s16le"])
        .args([
            format!("--rate={PC_AUDIO_RATE}"),
            format!("--channels={PC_AUDIO_CHANNELS}"),
            "--latency-msec=20".into(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("starting parec")?;
    let mut out = child.stdout.take().context("parec has no stdout")?;
    let frame = (PC_AUDIO_RATE as usize / 50) * PC_AUDIO_CHANNELS as usize * 2; // 20 ms
    let task = tokio::spawn(async move {
        let mut buf = vec![0u8; frame];
        loop {
            if out.read_exact(&mut buf).await.is_err() {
                debug!("parec ended");
                return;
            }
            session.send_datagram(mira_proto::STREAM_PC_AUDIO, Bytes::copy_from_slice(&buf));
        }
    });
    info!("streaming PC audio to phone");
    Ok(PcAudio {
        _child: Some(child),
        _task: Some(task),
        _capture: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn late_sound_is_skipped() {
        let (tx, mut rx) = mpsc::channel::<Bytes>(64);
        for i in 0..40u8 {
            tx.try_send(Bytes::from(vec![i])).unwrap();
        }
        let first = rx.recv().await.unwrap();
        let b = catch_up(&mut rx, first);
        assert_eq!((b[0], rx.len()), (36, PCM_KEEP));
        // A little jitter is left alone.
        let next = rx.recv().await.unwrap();
        assert_eq!(catch_up(&mut rx, next)[0], 37);
    }

    fn sink(video: bool, turn: u64, cap: usize) -> (Sink, mpsc::Receiver<Bytes>) {
        let (tx, rx) = mpsc::channel(cap);
        (Sink { tx, child: None, modules: vec![], target: String::new(), video, broken: Default::default(), turn }, rx)
    }

    #[test]
    fn a_lost_camera_packet_skips_to_the_next_key_frame() {
        let delta = Bytes::from_static(&[0, 0, 0, 1, 0x41, 9]);
        let key = Bytes::from_static(&[0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x65, 2]);
        let (s, mut rx) = sink(true, 0, 1);
        s.push(delta.clone()).unwrap();
        s.push(delta.clone()).unwrap(); // full: lost
        assert_eq!(rx.try_recv().unwrap(), delta);
        s.push(delta).unwrap(); // useless without the lost one
        assert!(rx.try_recv().is_err());
        s.push(key.clone()).unwrap();
        assert_eq!(rx.try_recv().unwrap(), key);
    }

    #[test]
    fn a_stopped_helper_and_a_taken_mic_are_reported() {
        let (s, rx) = sink(false, 0, 1);
        drop(rx);
        assert!(s.push(Bytes::from_static(b"x")).is_err());
        let (first, _rx1) = sink(false, next_mic_turn(), 4);
        assert!(first.push(Bytes::from_static(b"x")).is_ok());
        let (second, _rx2) = sink(false, next_mic_turn(), 4);
        assert!(first.push(Bytes::from_static(b"x")).is_err());
        assert!(second.push(Bytes::from_static(b"x")).is_ok());
    }
}
