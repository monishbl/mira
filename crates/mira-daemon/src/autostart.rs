//! Start at login (G6).
//!
//! Linux: a systemd user service bound to `graphical-session.target`, so
//! it starts with the desktop and inherits WAYLAND_DISPLAY etc. Works on
//! Hyprland (with systemd/uwsm session), KDE and GNOME.
//! Windows: the per-user `Run` registry key.

use anyhow::{Context, Result, bail};
use std::process::Command;

pub fn enabled() -> bool {
    imp::enabled()
}

pub fn set(on: bool) -> Result<()> {
    let exe = std::env::current_exe().context("finding own executable")?;
    let exe = exe.to_str().context("executable path is not UTF-8")?;
    if on { imp::enable(exe) } else { imp::disable() }
}

fn run(cmd: &mut Command) -> Result<()> {
    let out = cmd.output().with_context(|| format!("running {cmd:?}"))?;
    if !out.status.success() {
        bail!(
            "{cmd:?} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use std::path::PathBuf;

    const UNIT: &str = "mirad.service";

    fn unit_path() -> Option<PathBuf> {
        directories::BaseDirs::new().map(|d| d.config_dir().join("systemd/user").join(UNIT))
    }

    pub fn enabled() -> bool {
        Command::new("systemctl")
            .args(["--user", "is-enabled", "--quiet", UNIT])
            .status()
            .is_ok_and(|s| s.success())
    }

    pub fn enable(exe: &str) -> Result<()> {
        let path = unit_path().context("no home directory")?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(
            &path,
            format!(
                "[Unit]\n\
                 Description=Mira desktop daemon\n\
                 PartOf=graphical-session.target\n\
                 After=graphical-session.target\n\n\
                 [Service]\n\
                 ExecStart={exe}\n\
                 Environment=MIRA_SUPERVISED=1\n\
                 Restart=on-failure\n\
                 RestartSec=2\n\n\
                 [Install]\n\
                 WantedBy=graphical-session.target\n"
            ),
        )?;
        run(Command::new("systemctl").args(["--user", "daemon-reload"]))?;
        run(Command::new("systemctl").args(["--user", "enable", UNIT]))
    }

    pub fn disable() -> Result<()> {
        let _ = run(Command::new("systemctl").args(["--user", "disable", UNIT]));
        if let Some(p) = unit_path() {
            let _ = std::fs::remove_file(p);
        }
        run(Command::new("systemctl").args(["--user", "daemon-reload"]))
    }
}

#[cfg(windows)]
mod imp {
    use super::*;

    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

    pub fn enabled() -> bool {
        Command::new("reg")
            .args(["query", KEY, "/v", "Mira"])
            .output()
            .is_ok_and(|o| o.status.success())
    }

    pub fn enable(exe: &str) -> Result<()> {
        run(Command::new("reg").args([
            "add",
            KEY,
            "/v",
            "Mira",
            "/t",
            "REG_SZ",
            "/d",
            &format!("\"{exe}\""),
            "/f",
        ]))
    }

    pub fn disable() -> Result<()> {
        run(Command::new("reg").args(["delete", KEY, "/v", "Mira", "/f"]))
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    use super::*;
    pub fn enabled() -> bool {
        false
    }
    pub fn enable(_: &str) -> Result<()> {
        bail!("start at login isn't supported on this OS yet")
    }
    pub fn disable() -> Result<()> {
        Ok(())
    }
}
