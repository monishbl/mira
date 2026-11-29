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
    #[cfg(not(target_os = "linux"))]
    None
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
