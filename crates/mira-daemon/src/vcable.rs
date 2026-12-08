//! Windows: VB-CABLE, the virtual microphone the phone's mic plays into
//! (Windows has no user-mode virtual microphone). Mira's Setup carries
//! VB-Audio's package (donationware, www.vb-cable.com) and installs it when
//! ticked; Admin can install it later with one click: from Mira's folder,
//! or downloaded from VB-Audio (pinned by checksum) when it isn't there
//! (MSI or zip installs).

use anyhow::{Context, Result, bail};
use std::path::PathBuf;

pub const URL: &str = "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip";
pub const SHA256: &str = "bc44e8974191a5a2427d6c979e2dab08dbb09925f3f435dfa2f0ba3e45b6eb90";
/// Its VBCABLE_Setup_x64.exe (the part that runs with admin rights). The
/// drivers next to it are signed by VB-Audio, which Windows checks.
pub const SETUP_SHA256: &str = "734c35dfa6d98f48782a451633ceb471166ec70d60482fd89a1123d0ee3c4f41";

/// Virtual cables Mira can play the phone mic into (names of their playback side).
pub fn installed() -> Vec<String> {
    mira_platform::pcm::virtual_cables().into_iter().map(|c| c.render).collect()
}

/// The VB-CABLE setup next to mirad.exe (from Mira's Setup), if there.
fn bundled() -> Option<PathBuf> {
    let p = std::env::current_exe().ok()?.parent()?.join("vbcable").join("VBCABLE_Setup_x64.exe");
    p.is_file().then_some(p)
}

/// Installs VB-CABLE (Windows asks for admin rights) and waits for it.
pub async fn install(http: &crate::net::Net, dir: &std::path::Path) -> Result<()> {
    if !cfg!(windows) {
        bail!("only needed on Windows");
    }
    let setup = match bundled() {
        Some(p) => p,
        None => {
            let bytes = http.get(URL).send().await?.error_for_status()?.bytes().await?;
            let got = crate::update::sha256_hex(&bytes);
            if got != SHA256 {
                bail!("the VB-CABLE download doesn't match its checksum");
            }
            let zip = dir.join("vbcable.zip");
            let out = dir.join("vbcable");
            let _ = std::fs::remove_dir_all(&out);
            std::fs::write(&zip, &bytes)?;
            let cmd = format!(
                "Expand-Archive -Force -LiteralPath '{}' -DestinationPath '{}'",
                zip.display().to_string().replace('\'', "''"),
                out.display().to_string().replace('\'', "''")
            );
            let ok = tokio::process::Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", &cmd])
                .status()
                .await?
                .success();
            if !ok {
                bail!("couldn't unpack VB-CABLE");
            }
            out.join("VBCABLE_Setup_x64.exe")
        }
    };
    let code = tokio::task::spawn_blocking(move || crate::update::run_elevated(&setup, SETUP_SHA256, &["-i", "-h"], true))
        .await?
        .context("the VB-CABLE setup")?;
    if code != 0 {
        bail!("VB-CABLE wasn't installed (the Windows prompt was declined?)");
    }
    Ok(())
}
