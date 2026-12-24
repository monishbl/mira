//! Start at login (G6).
//!
//! Linux: a systemd user service bound to `graphical-session.target`, so
//! it starts with the desktop and inherits WAYLAND_DISPLAY etc. Works on
//! Hyprland (with systemd/uwsm session), KDE and GNOME.
//! Windows: the per-user `Run` registry key, under a headless conhost (no
//! console window).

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
        // Installed by a package, which brings its own unit: one written
        // here would hide it, and every update to it.
        if exe == "/usr/bin/mirad" && !path.exists() && PathBuf::from("/usr/lib/systemd/user").join(UNIT).exists() {
            return run(Command::new("systemctl").args(["--user", "enable", UNIT]));
        }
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
                 Environment=MALLOC_ARENA_MAX=2\n\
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

    /// mirad is a console program (Claude Code reads `mirad hook`'s
    /// stdout), so at login it runs under a headless conhost: no window,
    /// not even in Windows Terminal, and the helpers it starts (adb…)
    /// share that hidden console instead of flashing their own.
    pub fn command_line(exe: &str) -> String {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        format!("\"{root}\\System32\\conhost.exe\" --headless \"{exe}\"")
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
            &command_line(exe),
            "/f",
        ]))
    }

    pub fn disable() -> Result<()> {
        run(Command::new("reg").args(["delete", KEY, "/v", "Mira", "/f"]))
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use std::path::PathBuf;

    const LABEL: &str = "dev.mira.mirad";

    fn plist() -> Option<PathBuf> {
        directories::BaseDirs::new().map(|d| {
            d.home_dir()
                .join("Library/LaunchAgents")
                .join(format!("{LABEL}.plist"))
        })
    }

    pub fn enabled() -> bool {
        plist().is_some_and(|p| p.exists())
    }

    pub fn enable(exe: &str) -> Result<()> {
        let path = plist().context("no home directory")?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        // Same file as packaging/macos/dev.mira.mirad.plist.
        let exe = exe.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        std::fs::write(
            &path,
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key><array><string>{exe}</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ProcessType</key><string>Interactive</string>
  <key>EnvironmentVariables</key><dict><key>MIRA_SUPERVISED</key><string>1</string></dict>
</dict></plist>
"#
            ),
        )?;
        run(Command::new("launchctl").args(["load", "-w"]).arg(&path))
    }

    pub fn disable() -> Result<()> {
        if let Some(p) = plist() {
            let _ = run(Command::new("launchctl").args(["unload", "-w"]).arg(&p));
            let _ = std::fs::remove_file(p);
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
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
