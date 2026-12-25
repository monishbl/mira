//! OS integration for Mira. Every module has one public API; the
//! implementation is chosen per OS (Linux first, then Windows and macOS).

pub mod audio;
pub mod desktop;
pub mod focus;
pub mod fswatch;
pub mod gpu;
pub mod hotkeys;
pub mod input;
pub mod keys;
pub mod launch;
pub mod media;
pub mod notify;
pub mod pcm;
pub mod peripherals;
pub mod power;
pub mod presence;
pub mod procs;
pub mod radios;
pub mod hwinfo;
pub mod sensors;
pub mod stats;
pub mod vcam;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
mod stub;
#[cfg(windows)]
mod windows;

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error("not supported on this platform yet: {0}")]
    Unsupported(&'static str),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

impl PlatformError {
    pub(crate) fn other(e: impl std::fmt::Display) -> Self {
        Self::Other(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, PlatformError>;

impl From<serde_json::Error> for PlatformError {
    fn from(e: serde_json::Error) -> Self {
        PlatformError::other(e)
    }
}
