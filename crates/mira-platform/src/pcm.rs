//! Raw PCM streams (s16le) to and from the system audio, for phone media on
//! platforms without a command-line audio stack (Windows; macOS playback).
//! Linux uses PipeWire tools from the daemon instead.

use crate::Result;

/// Captures what the default output plays. Dropping it stops capture.
pub struct Capture {
    #[allow(dead_code)]
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Plays PCM into an output device. Dropping it stops playback.
pub struct Playback {
    pub(crate) tx: std::sync::mpsc::SyncSender<Vec<u8>>,
    /// Friendly name of the device it plays to.
    pub device: String,
}

impl Playback {
    /// Queues samples; dropped if the player is far behind.
    pub fn push(&self, pcm: Vec<u8>) {
        let _ = self.tx.try_send(pcm);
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
        crate::windows::pcm::capture(rate, channels, stop.clone(), on_chunk)?;
        Ok(Capture { stop })
    }
    #[cfg(not(windows))]
    {
        let _ = (rate, channels, on_chunk, stop);
        Err(crate::PlatformError::Unsupported("PCM capture"))
    }
}

/// Plays s16le PCM into the output device whose name contains `hint`
/// (case-insensitive), e.g. the render side of a virtual audio cable.
pub fn play_to(hint: &str, rate: u32, channels: u16) -> Result<Playback> {
    #[cfg(windows)]
    {
        crate::windows::pcm::play(hint, rate, channels)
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
