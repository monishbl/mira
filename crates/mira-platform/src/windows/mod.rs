pub mod audio;
pub mod clip;
pub mod decode;
pub mod desktop;
pub mod focus;
pub mod gpu;
pub mod hotkeys;
pub mod icons;
pub mod input;
pub mod media;
pub mod pcm;
pub mod power;
pub mod presence;
pub mod sessions;
pub mod vcam;

use crate::PlatformError;

impl From<::windows::core::Error> for PlatformError {
    fn from(e: ::windows::core::Error) -> Self {
        PlatformError::Other(format!("windows: {e}"))
    }
}

/// Runs `f` on a dedicated thread with COM initialised (MTA). COM objects
/// aren't `Send`, so each backend owns one such thread.
pub(crate) fn com_thread<F: FnOnce() + Send + 'static>(name: &str, f: F) {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            use ::windows::Win32::System::Com::{
                COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
            };
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            f();
            unsafe { CoUninitialize() };
        })
        .expect("spawn COM thread");
}
