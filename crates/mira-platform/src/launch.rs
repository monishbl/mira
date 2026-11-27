//! Launch apps, files, folders and URLs (A3).

use crate::Result;
use std::path::Path;
use std::process::{Command, Stdio};

/// Launches `target`.
///
/// * URLs (`https://`, `spotify:`, `steam://`...) and plain files/folders open
///   with the default handler.
/// * `*.desktop` (Linux) starts through `gtk-launch`.
/// * Anything else runs as a program with `args`, detached from the daemon.
pub fn launch(target: &str, args: &[String]) -> Result<()> {
    let looks_like_uri =
        target.contains("://") || (target.contains(':') && !target.contains(['/', '\\']));
    let is_plain_path = Path::new(target).exists() && !is_executable(Path::new(target));
    if args.is_empty() && (looks_like_uri || is_plain_path) {
        return Ok(open::that_detached(target)?);
    }
    #[cfg(target_os = "linux")]
    if target.ends_with(".desktop") {
        let name = Path::new(target)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(target);
        return spawn_detached(Command::new("gtk-launch").arg(name).args(args));
    }
    spawn_detached(Command::new(target).args(args))
}

fn spawn_detached(cmd: &mut Command) -> Result<()> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0); // survives a daemon restart, no stray signals
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    let mut child = cmd.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait(); // reap, no zombies
    });
    Ok(())
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.is_file()
            && p.metadata()
                .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(windows)]
    {
        p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "exe" | "bat" | "cmd" | "com"
            )
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = p;
        false
    }
}
