//! macOS backends. Public, stable APIs first (CoreAudio, CoreGraphics,
//! IOKit, AppKit's pasteboard, all in-process), then Apple's own tools
//! (`osascript`, `pmset`, `screencapture`, `caffeinate`), and two private
//! frameworks loaded at run time with a fallback when they're missing
//! (MediaRemote for media keys, DisplayServices for built-in brightness).
//!
//! Permissions macOS asks for (System Settings → Privacy & Security):
//! Accessibility (input, moving/closing windows), Automation (Music,
//! Spotify, System Events), Screen Recording (window titles of other apps,
//! screenshots). See docs/TESTING-MACOS.md.

pub mod audio;
pub mod cf;
pub mod desktop;
pub mod focus;
pub mod input;
pub mod media;
pub mod pcm;
pub mod power;
pub mod presence;

/// Runs a short AppleScript and returns its output.
pub(crate) async fn osascript(script: &str) -> crate::Result<String> {
    let out = tokio::process::Command::new("osascript")
        .args(["-e", script])
        .kill_on_drop(true)
        .output()
        .await?;
    if !out.status.success() {
        return Err(crate::PlatformError::Other(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Runs a JavaScript for Automation script (`osascript -l JavaScript`).
pub(crate) async fn jxa(script: &str) -> crate::Result<String> {
    let out = tokio::process::Command::new("osascript")
        .args(["-l", "JavaScript", "-e", script])
        .kill_on_drop(true)
        .output()
        .await?;
    if !out.status.success() {
        return Err(crate::PlatformError::Other(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// A string as an AppleScript / JavaScript string literal.
pub(crate) fn quote(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' | '\r' => o.push(' '),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Every process's pid and executable path, from the kernel (libproc), in
/// a fraction of a millisecond. Processes of other users are skipped.
pub(crate) fn process_paths() -> Vec<(i32, String)> {
    // SAFETY: a size query, then a buffer of the size asked for (plus room
    // for processes started in between); paths go into a fixed buffer.
    unsafe {
        let n = libc::proc_listallpids(std::ptr::null_mut(), 0);
        if n <= 0 {
            return vec![];
        }
        let mut pids = vec![0i32; n as usize + 32];
        let got = libc::proc_listallpids(pids.as_mut_ptr().cast(), (pids.len() * std::mem::size_of::<i32>()) as libc::c_int);
        if got <= 0 {
            return vec![];
        }
        pids.truncate(got as usize);
        let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        pids.into_iter()
            .filter(|&p| p > 0)
            .filter_map(|p| {
                let len = libc::proc_pidpath(p, buf.as_mut_ptr().cast(), buf.len() as u32);
                (len > 0).then(|| (p, String::from_utf8_lossy(&buf[..len as usize]).into_owned()))
            })
            .collect()
    }
}

/// A symbol from a (private) framework, loaded once and kept loaded. None
/// when the framework or symbol isn't there (older or newer macOS).
pub(crate) fn private_symbol(lib: &std::ffi::CStr, sym: &std::ffi::CStr) -> Option<*mut std::ffi::c_void> {
    // SAFETY: dlopen/dlsym with NUL-terminated strings; the handle is never
    // closed, so the symbol stays valid.
    unsafe {
        let h = libc::dlopen(lib.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
        if h.is_null() {
            return None;
        }
        let f = libc::dlsym(h, sym.as_ptr());
        (!f.is_null()).then_some(f)
    }
}

/// Is `tool` installed (on the PATH or in Homebrew's usual places)? The
/// daemon runs from launchd with a minimal PATH, so Homebrew is checked too.
pub(crate) fn find_tool(tool: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/opt/homebrew/bin", "/usr/local/bin"].map(std::path::PathBuf::from))
        .map(|d| d.join(tool))
        .find(|p| p.is_file())
}
