//! Raw PCM streams (s16le) to and from the system audio, for phone media
//! and the soundboard on platforms without a command-line audio stack
//! (Windows; macOS playback). Linux uses PipeWire tools from the daemon instead.

use crate::Result;

/// What to tell someone with no virtual audio cable.
pub const CABLE_HELP: &str = "No virtual microphone yet: install VB-CABLE from Mira's admin panel (Devices → Phone as microphone, \
one click), then pick “CABLE Output” as the microphone in your apps";

/// Captures audio. Dropping it stops capture.
pub struct Capture {
    #[allow(dead_code)]
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Plays PCM into an output device. Dropping it stops playback at once.
pub struct Playback {
    #[allow(dead_code)]
    pub(crate) tx: Option<std::sync::mpsc::SyncSender<Vec<u8>>>,
    /// Friendly name of the device it plays to.
    pub device: String,
    /// Signalled when the player thread is done (paced players: after
    /// playing out what was queued).
    #[allow(dead_code)]
    pub(crate) done: Option<std::sync::mpsc::Receiver<()>>,
    /// Set on drop: the player stops without playing out its queue.
    pub(crate) cut: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.cut.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Playback {
    /// Queues samples; dropped if the player is far behind (realtime).
    pub fn push(&self, pcm: Vec<u8>) {
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(pcm);
        }
    }

    /// Queues samples, waiting while the player has enough (clips, from
    /// [`play_paced`]). Blocking. False once the player is gone.
    pub fn send(&self, pcm: Vec<u8>) -> bool {
        self.tx.as_ref().is_some_and(|tx| tx.send(pcm).is_ok())
    }

    /// Ends the stream and waits (blocking, a few seconds at most) until
    /// what was queued has played.
    pub fn finish(mut self) {
        drop(self.tx.take());
        if let Some(d) = self.done.take() {
            let _ = d.recv_timeout(std::time::Duration::from_secs(5));
        }
    }
}

/// Loopback-captures the default output as s16le `rate`/`channels`, calling
/// `on_chunk` with ~20 ms chunks from a background thread.
pub fn capture_output(
    rate: u32,
    channels: u16,
    on_chunk: impl FnMut(&[u8]) + Send + 'static,
) -> Result<Capture> {
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    #[cfg(windows)]
    {
        crate::windows::pcm::capture(crate::windows::pcm::From::Loopback, rate, channels, stop.clone(), on_chunk)?;
        Ok(Capture { stop })
    }
    #[cfg(not(windows))]
    {
        let _ = (rate, channels, on_chunk, stop);
        Err(crate::PlatformError::Unsupported("PCM capture"))
    }
}

/// Microphones: (endpoint id, name). Windows only; elsewhere empty.
pub fn inputs() -> Vec<(String, String)> {
    #[cfg(windows)]
    {
        // COM on this thread (a no-op if it already has it).
        unsafe {
            let _ = ::windows::Win32::System::Com::CoInitializeEx(None, ::windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        crate::windows::pcm::endpoints(::windows::Win32::Media::Audio::eCapture).unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Records a microphone (endpoint id; None = the default one) as s16le,
/// ~20 ms chunks from a background thread.
pub fn capture_input(
    device: Option<&str>,
    rate: u32,
    channels: u16,
    on_chunk: impl FnMut(&[u8]) + Send + 'static,
) -> Result<Capture> {
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    #[cfg(windows)]
    {
        let from = crate::windows::pcm::From::Input(device.map(String::from));
        crate::windows::pcm::capture(from, rate, channels, stop.clone(), on_chunk)?;
        Ok(Capture { stop })
    }
    #[cfg(not(windows))]
    {
        let _ = (device, rate, channels, on_chunk, stop);
        Err(crate::PlatformError::Unsupported("PCM capture"))
    }
}

/// Plays realtime s16le PCM into the output device whose name contains
/// `hint` (case-insensitive) or whose id it is ("" = the default output),
/// e.g. the playback side of a virtual audio cable.
pub fn play_to(hint: &str, rate: u32, channels: u16) -> Result<Playback> {
    #[cfg(windows)]
    {
        crate::windows::pcm::play(hint, rate, channels, true)
    }
    #[cfg(target_os = "macos")]
    {
        crate::mac::pcm::play(hint, rate, channels)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (hint, rate, channels);
        Err(crate::PlatformError::Unsupported("PCM playback"))
    }
}

/// Like [`play_to`] for a whole clip: [`Playback::send`] waits instead of
/// dropping, and [`Playback::finish`] lets it play out.
pub fn play_paced(hint: &str, rate: u32, channels: u16) -> Result<Playback> {
    #[cfg(windows)]
    {
        crate::windows::pcm::play(hint, rate, channels, false)
    }
    #[cfg(not(windows))]
    {
        let _ = (hint, rate, channels);
        Err(crate::PlatformError::Unsupported("PCM playback"))
    }
}

/// A virtual audio cable: what's played into `render` comes out of
/// `capture`, a microphone apps can pick.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct VirtualCable {
    /// "VB-CABLE", "Virtual Audio Driver"…
    pub product: String,
    /// The playback side's name ("CABLE Input (VB-Audio Virtual Cable)").
    pub render: String,
    pub render_id: String,
    /// The microphone side's name, when found ("CABLE Output (…)").
    pub capture: Option<String>,
}

/// Installed virtual audio cables, best first (Windows; empty elsewhere).
pub fn virtual_cables() -> Vec<VirtualCable> {
    #[cfg(windows)]
    {
        // COM on a scratch thread: the caller's apartment stays as it was.
        std::thread::spawn(|| {
            // SAFETY: plain COM init on a fresh thread.
            unsafe {
                let _ = ::windows::Win32::System::Com::CoInitializeEx(None, ::windows::Win32::System::Com::COINIT_MULTITHREADED);
            }
            crate::windows::pcm::virtual_cables().unwrap_or_default()
        })
        .join()
        .unwrap_or_default()
    }
    #[cfg(not(windows))]
    Vec::new()
}

/// Decodes an audio file to 48 kHz s16le stereo (Windows: Media
/// Foundation, so mp3 / wav / m4a / wma / flac need no extra tools).
/// Not `Send`: use it on one thread.
pub struct Decoder {
    #[cfg(windows)]
    imp: crate::windows::decode::Decoder,
}

impl Decoder {
    /// Opens `path`, starting `start_ms` in.
    pub fn open(path: &std::path::Path, start_ms: u64) -> Result<Self> {
        #[cfg(windows)]
        return Ok(Self { imp: crate::windows::decode::Decoder::open(path, start_ms)? });
        #[cfg(not(windows))]
        {
            let _ = (path, start_ms);
            Err(crate::PlatformError::Unsupported("decoding audio files"))
        }
    }

    /// The file's whole length, when known.
    pub fn duration_ms(&self) -> Option<u64> {
        #[cfg(windows)]
        return self.imp.duration_ms;
        #[cfg(not(windows))]
        None
    }

    /// The next PCM; None at the end.
    pub fn read(&mut self) -> Result<Option<Vec<u8>>> {
        #[cfg(windows)]
        return self.imp.read();
        #[cfg(not(windows))]
        Ok(None)
    }
}
