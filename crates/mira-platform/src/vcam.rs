//! Phone camera → a virtual webcam. Windows 11 only here: Linux uses
//! v4l2loopback + ffmpeg from the daemon (crates/mira-daemon/src/media.rs).
//!
//! Windows: `MFCreateVirtualCamera` with Mira's own media source
//! (`mira_vcam.dll`, crates/mira-vcam). No driver and no signing, but the
//! source is a COM class the Camera Frame Server (LocalService) loads, so
//! it has to be registered machine-wide once, elevated, from a folder that
//! service can read (`%ProgramFiles%\Mira`): scripts/build-windows.ps1
//! `-Install`, or `mirad vcam register` from an administrator prompt.

use crate::{PlatformError, Result};
use bytes::Bytes;

/// What apps list the camera as.
pub const NAME: &str = "Mira Phone Camera";

/// Can a virtual camera be made here?
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Yes; the registered source DLL.
    Ready { dll: String },
    /// The source DLL isn't registered yet (one elevated step).
    NotRegistered,
    /// Not on this system, and why.
    Unavailable(String),
}

pub fn status() -> Status {
    #[cfg(windows)]
    return crate::windows::vcam::status();
    #[cfg(not(windows))]
    Status::Unavailable("the Windows virtual camera is Windows-only".into())
}

/// A phone camera session feeding the virtual camera. Dropping it stops
/// the feed (the camera stays, showing black, until mirad exits).
pub struct Camera {
    #[cfg(windows)]
    imp: crate::windows::vcam::Feed,
}

impl Camera {
    /// Creates the camera if needed and starts a decoder for an H.264
    /// stream of this size. Blocking (up to a few seconds): call it off the
    /// async runtime.
    pub fn open(width: u32, height: u32, fps: u32) -> Result<Self> {
        #[cfg(windows)]
        return Ok(Self { imp: crate::windows::vcam::Feed::open(width, height, fps)? });
        #[cfg(not(windows))]
        {
            let _ = (width, height, fps);
            Err(PlatformError::Unsupported("virtual camera"))
        }
    }

    /// One chunk of H.264 (Annex B). Dropped when the decoder is behind.
    pub fn push(&self, data: Bytes) {
        #[cfg(windows)]
        self.imp.push(data);
        #[cfg(not(windows))]
        let _ = data;
    }
}

/// The source DLL next to the running executable (`mira_vcam.dll`).
pub fn bundled_dll() -> Option<std::path::PathBuf> {
    let p = std::env::current_exe().ok()?.parent()?.join("mira_vcam.dll");
    p.is_file().then_some(p)
}

/// Registers (`on`) or unregisters the source DLL with `regsvr32`. Needs
/// an elevated prompt; the DLL must sit where LocalService can read it.
pub fn register(dll: &std::path::Path, on: bool) -> Result<()> {
    if on
        && let Some(home) = std::env::var_os("USERPROFILE")
        && dll.starts_with(home)
    {
        return Err(PlatformError::Other(format!(
            "{} is inside your user folder, which the Camera Frame Server can't read. Copy it to %ProgramFiles%\\Mira first",
            dll.display()
        )));
    }
    let mut cmd = std::process::Command::new("regsvr32");
    cmd.arg("/s");
    if !on {
        cmd.arg("/u");
    }
    let st = cmd.arg(dll).status()?;
    if st.success() {
        Ok(())
    } else {
        Err(PlatformError::Other(format!(
            "regsvr32 failed ({st}); run it from an administrator prompt"
        )))
    }
}
