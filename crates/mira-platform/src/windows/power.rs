//! See `crate::power`.

use crate::Result;

pub fn suspend() -> Result<()> {
    // SAFETY: plain call. Hibernate = false, force = false, wake events on.
    let ok = unsafe { windows::Win32::System::Power::SetSuspendState(false, false, false) };
    if ok { Ok(()) } else { Err(windows::core::Error::from_thread().into()) }
}
