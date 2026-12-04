//! Volume, mute and per-app mixer (B1, B2, B3).
//!
//! Target ids: `out:default`, `in:default`, `out:<device>`, `in:<device>`,
//! `app:<application name>`. The current state streams through a watch channel.

use crate::Result;
use mira_proto::AudioState;
use tokio::sync::watch;

pub struct Audio {
    #[cfg(target_os = "linux")]
    imp: crate::linux::audio::Pactl,
    #[cfg(windows)]
    imp: crate::windows::audio::Wasapi,
    #[cfg(target_os = "macos")]
    imp: crate::mac::audio::AppleScriptAudio,
}

impl Audio {
    pub async fn start() -> Result<Self> {
        #[cfg(target_os = "linux")]
        return Ok(Self {
            imp: crate::linux::audio::Pactl::start().await?,
        });
        #[cfg(windows)]
        return Ok(Self {
            imp: crate::windows::audio::Wasapi::start().await?,
        });
        #[cfg(target_os = "macos")]
        return Ok(Self {
            imp: crate::mac::audio::AppleScriptAudio::start().await?,
        });
        #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
        Err(crate::PlatformError::Unsupported("audio"))
    }

    pub fn state(&self) -> watch::Receiver<AudioState> {
        self.imp.state()
    }

    /// `volume` is 0.0..=1.0 (values above 1.0 boost where supported).
    pub async fn set_volume(&self, target: &str, volume: f32) -> Result<()> {
        self.imp.set_volume(target, volume.clamp(0.0, 1.5)).await
    }

    /// Make `out:…` / `in:…` the default device.
    pub async fn set_default(&self, target: &str) -> Result<()> {
        #[cfg(any(target_os = "linux", windows))]
        return self.imp.set_default(target).await;
        #[cfg(not(any(target_os = "linux", windows)))]
        Err(crate::PlatformError::Other(format!(
            "can't switch to `{target}` here"
        )))
    }

    /// `None` toggles.
    pub async fn set_mute(&self, target: &str, mute: Option<bool>) -> Result<()> {
        self.imp.set_mute(target, mute).await
    }

    /// Current mute state of a target, if it exists.
    pub fn is_muted(&self, target: &str) -> Option<bool> {
        let st = self.state().borrow().clone();
        find(&st, target).map(|s| s.mute)
    }

    pub fn volume(&self, target: &str) -> Option<f32> {
        let st = self.state().borrow().clone();
        find(&st, target).map(|s| s.volume)
    }
}

/// Bumped when programs start or stop recording from a microphone (Linux:
/// `pactl subscribe`'s source-output events), so mic-user checks needn't
/// poll. None where there are no such events.
pub fn mic_changes() -> Option<watch::Receiver<u64>> {
    #[cfg(target_os = "linux")]
    return Some(crate::linux::audio::MIC.subscribe());
    #[cfg(not(target_os = "linux"))]
    None
}

/// Streams recording from a microphone, as `pactl -f json list
/// source-outputs` objects (natively where possible). None where Mira
/// can't tell (no Pulse/PipeWire, other systems).
pub async fn source_outputs() -> Option<Vec<serde_json::Value>> {
    #[cfg(target_os = "linux")]
    return crate::linux::audio::list("source-outputs").await.ok();
    #[cfg(windows)]
    return pulse::blocking(crate::windows::sessions::source_outputs).await.ok();
    #[cfg(not(any(target_os = "linux", windows)))]
    None
}

/// Virtual devices and stream routing (soundboard, per-app outputs).
/// Linux: PipeWire / PulseAudio. Windows: the stream calls (listing,
/// volume, moving, outputs) come from WASAPI sessions in the same JSON
/// shape; virtual devices (modules) are `Unsupported` there.
pub mod pulse {
    use crate::Result;
    use serde_json::Value;
    use tokio::sync::watch;

    #[cfg(windows)]
    pub(crate) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
        tokio::task::spawn_blocking(f).await.map_err(crate::PlatformError::other)?
    }

    /// Bumped when playback streams or outputs change (start, stop, move).
    pub fn stream_changes() -> Option<watch::Receiver<u64>> {
        #[cfg(target_os = "linux")]
        return Some(crate::linux::audio::STREAMS.subscribe());
        #[cfg(windows)]
        return Some(crate::windows::sessions::stream_changes());
        #[cfg(not(any(target_os = "linux", windows)))]
        None
    }

    /// Playback streams (sink inputs) as `pactl -f json` objects, each with
    /// its output's index in `sink`.
    pub async fn sink_inputs() -> Result<Vec<Value>> {
        #[cfg(target_os = "linux")]
        return crate::linux::audio::list("sink-inputs").await;
        #[cfg(windows)]
        return blocking(crate::windows::sessions::sink_inputs).await;
        #[cfg(not(any(target_os = "linux", windows)))]
        Err(crate::PlatformError::Unsupported("audio streams"))
    }

    /// Outputs (sinks) as `pactl -f json` objects (`index`, `name`,
    /// `description`…).
    pub async fn sinks() -> Result<Vec<Value>> {
        #[cfg(target_os = "linux")]
        return crate::linux::audio::list("sinks").await;
        #[cfg(windows)]
        return blocking(crate::windows::sessions::sinks).await;
        #[cfg(not(any(target_os = "linux", windows)))]
        Err(crate::PlatformError::Unsupported("audio outputs"))
    }

    /// Inputs (sources, monitors included) as `pactl -f json` objects.
    pub async fn sources() -> Result<Vec<Value>> {
        #[cfg(target_os = "linux")]
        return crate::linux::audio::list("sources").await;
        #[cfg(windows)]
        return blocking(crate::windows::sessions::sources).await;
        #[cfg(not(any(target_os = "linux", windows)))]
        Err(crate::PlatformError::Unsupported("audio inputs"))
    }

    /// Recording streams (source outputs), each with its input's index in
    /// `source`.
    pub async fn source_outputs() -> Result<Vec<Value>> {
        #[cfg(target_os = "linux")]
        return crate::linux::audio::list("source-outputs").await;
        #[cfg(windows)]
        return blocking(crate::windows::sessions::source_outputs).await;
        #[cfg(not(any(target_os = "linux", windows)))]
        Err(crate::PlatformError::Unsupported("recording streams"))
    }

    /// The default output and input, by name.
    pub async fn defaults() -> Result<(String, String)> {
        #[cfg(target_os = "linux")]
        return crate::linux::audio::default_names().await;
        #[cfg(windows)]
        return blocking(crate::windows::sessions::defaults).await;
        #[cfg(not(any(target_os = "linux", windows)))]
        Err(crate::PlatformError::Unsupported("default devices"))
    }

    /// Records stream `index` from input `source` (by name) from now on.
    pub async fn move_recording(index: u32, source: &str) -> Result<()> {
        #[cfg(target_os = "linux")]
        return crate::linux::audio::move_source_output(index, source).await;
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (index, source);
            Err(crate::PlatformError::Unsupported("moving audio streams"))
        }
    }

    /// Loaded modules: `{index, name, argument}`.
    pub async fn modules() -> Result<Vec<Value>> {
        #[cfg(target_os = "linux")]
        return crate::linux::audio::modules().await;
        #[cfg(not(target_os = "linux"))]
        Err(crate::PlatformError::Unsupported("audio modules"))
    }

    pub async fn load_module(name: &str, argument: &str) -> Result<u32> {
        #[cfg(target_os = "linux")]
        return crate::linux::audio::load_module(name, argument).await;
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (name, argument);
            Err(crate::PlatformError::Unsupported("virtual audio devices"))
        }
    }

    pub async fn unload_module(index: u32) -> Result<()> {
        #[cfg(target_os = "linux")]
        return crate::linux::audio::unload_module(index).await;
        #[cfg(not(target_os = "linux"))]
        {
            let _ = index;
            Err(crate::PlatformError::Unsupported("virtual audio devices"))
        }
    }

    /// Plays stream `index` on output `sink` (by name) from now on.
    pub async fn move_stream(index: u32, sink: &str) -> Result<()> {
        #[cfg(target_os = "linux")]
        return crate::linux::audio::move_sink_input(index, sink).await;
        #[cfg(windows)]
        return {
            let sink = sink.to_string();
            blocking(move || crate::windows::sessions::move_stream(index, &sink)).await
        };
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (index, sink);
            Err(crate::PlatformError::Unsupported("moving audio streams"))
        }
    }

    /// One stream's volume, 1.0 = 100%.
    pub async fn set_stream_volume(index: u32, volume: f32) -> Result<()> {
        #[cfg(target_os = "linux")]
        return crate::linux::audio::set_sink_input_volume(index, volume).await;
        #[cfg(windows)]
        return blocking(move || crate::windows::sessions::set_stream_volume(index, volume)).await;
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (index, volume);
            Err(crate::PlatformError::Unsupported("stream volume"))
        }
    }
}

pub(crate) fn find<'a>(st: &'a AudioState, target: &str) -> Option<&'a mira_proto::AudioStream> {
    match target {
        "out:default" => st.outputs.iter().find(|s| s.is_default),
        "in:default" => st.inputs.iter().find(|s| s.is_default),
        _ => st
            .outputs
            .iter()
            .chain(&st.inputs)
            .chain(&st.apps)
            .find(|s| s.id == target),
    }
}
