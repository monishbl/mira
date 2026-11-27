//! macOS: best effort and free. Input via CoreGraphics events (needs the
//! Accessibility permission), volume via AppleScript, focused app via
//! AppleScript. Now playing isn't available (Apple restricted MediaRemote).

pub mod audio;
pub mod focus;
pub mod input;

/// Runs a short AppleScript and returns its output.
pub(crate) async fn osascript(script: &str) -> crate::Result<String> {
    let out = tokio::process::Command::new("osascript")
        .args(["-e", script])
        .output()
        .await?;
    if !out.status.success() {
        return Err(crate::PlatformError::Other(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
