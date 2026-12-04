//! PC quick actions from the phone: lock, display off/on, do not disturb.

use mira_proto::SystemCmd;
use tracing::warn;

/// The command line for [cmd] on this PC (first that exists wins).
pub fn commands(cmd: SystemCmd) -> Vec<Vec<&'static str>> {
    if cfg!(windows) {
        // SC_MONITORPOWER: 2 = off, -1 = on (any input also turns it on).
        const OFF: &str = r#"(Add-Type -MemberDefinition '[DllImport("user32.dll")]public static extern int SendMessage(int h,int m,int w,int l);' -Name M -PassThru)::SendMessage(-1,0x0112,0xF170,2)"#;
        const ON: &str = r#"(Add-Type -MemberDefinition '[DllImport("user32.dll")]public static extern int SendMessage(int h,int m,int w,int l);' -Name M -PassThru)::SendMessage(-1,0x0112,0xF170,-1)"#;
        return match cmd {
            SystemCmd::Lock => vec![vec!["rundll32.exe", "user32.dll,LockWorkStation"]],
            SystemCmd::DisplayOff => vec![vec!["powershell", "-NoProfile", "-Command", OFF]],
            SystemCmd::DisplayOn => vec![vec!["powershell", "-NoProfile", "-Command", ON]],
            // Focus assist has no public API.
            SystemCmd::DndOn | SystemCmd::DndOff => vec![],
        };
    }
    if cfg!(target_os = "macos") {
        return match cmd {
            // Normally done in-process (see [run]); this is the fallback.
            SystemCmd::Lock => vec![vec!["osascript", "-e", r#"tell application "System Events" to keystroke "q" using {control down, command down}"#]],
            SystemCmd::DisplayOff => vec![vec!["pmset", "displaysleepnow"]],
            // Declaring user activity wakes the displays.
            SystemCmd::DisplayOn => vec![vec!["caffeinate", "-u", "-t", "2"]],
            // Focus modes have no API: Shortcuts the user made, if any
            // (docs/TESTING-MACOS.md says how).
            SystemCmd::DndOn => vec![vec!["shortcuts", "run", "Mira DND On"]],
            SystemCmd::DndOff => vec![vec!["shortcuts", "run", "Mira DND Off"]],
        };
    }
    let hypr = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some();
    let desk = mira_platform::desktop::compositor();
    use mira_platform::desktop::Compositor;
    // GNOME: Mutter's display power (3 = off) over D-Bus.
    const GNOME_POWER: [&str; 8] =
        ["busctl", "--user", "set-property", "org.gnome.Mutter.DisplayConfig", "/org/gnome/Mutter/DisplayConfig", "org.gnome.Mutter.DisplayConfig", "PowerSaveMode", "i"];
    match cmd {
        // The session's own locker (hypridle/xss-lock/DE) handles the lock signal.
        SystemCmd::Lock => vec![vec!["loginctl", "lock-session"]],
        SystemCmd::DisplayOff if hypr => vec![vec!["hyprctl", "dispatch", "dpms", "off"]],
        SystemCmd::DisplayOn if hypr => vec![vec!["hyprctl", "dispatch", "dpms", "on"]],
        // Sway 1.8+ `power`, older `dpms`.
        SystemCmd::DisplayOff if desk == Compositor::Sway => vec![vec!["swaymsg", "output * power off"], vec!["swaymsg", "output * dpms off"]],
        SystemCmd::DisplayOn if desk == Compositor::Sway => vec![vec!["swaymsg", "output * power on"], vec!["swaymsg", "output * dpms on"]],
        SystemCmd::DisplayOff if desk == Compositor::Gnome => vec![[&GNOME_POWER[..], &["3"]].concat(), vec!["xset", "dpms", "force", "off"]],
        SystemCmd::DisplayOn if desk == Compositor::Gnome => vec![[&GNOME_POWER[..], &["0"]].concat(), vec!["xset", "dpms", "force", "on"]],
        SystemCmd::DisplayOff => vec![
            vec!["kscreen-doctor", "--dpms", "off"],
            vec!["xset", "dpms", "force", "off"],
        ],
        SystemCmd::DisplayOn => vec![
            vec!["kscreen-doctor", "--dpms", "on"],
            vec!["xset", "dpms", "force", "on"],
        ],
        // Tessera: its own IPC socket (see [tessera_call]); others: dunst, swaync, mako.
        SystemCmd::DndOn => vec![
            vec!["dunstctl", "set-paused", "true"],
            vec!["swaync-client", "--dnd-on"],
            vec!["makoctl", "mode", "-a", "do-not-disturb"],
        ],
        SystemCmd::DndOff => vec![
            vec!["dunstctl", "set-paused", "false"],
            vec!["swaync-client", "--dnd-off"],
            vec!["makoctl", "mode", "-r", "do-not-disturb"],
        ],
    }
}

/// Tessera's focus file ($XDG_CONFIG_HOME/tessera/focus.json): `active` is the focus mode on, if any.
fn tessera_focus() -> Option<std::path::PathBuf> {
    let cfg = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".config")))?;
    let p = cfg.join("tessera/focus.json");
    p.exists().then_some(p)
}

/// One call on Tessera's IPC socket (one JSON line, like `tessera-ui ipc call …`).
#[cfg(unix)]
fn tessera_call(args: &[&str]) -> bool {
    use std::io::{Read, Write};
    let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") else { return false };
    let path = std::path::Path::new(&dir).join("tessera/ipc.sock");
    let Ok(mut s) = std::os::unix::net::UnixStream::connect(path) else { return false };
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(3)));
    let line = format!("{}\n", serde_json::to_string(args).unwrap_or_default());
    if s.write_all(line.as_bytes()).is_err() {
        return false;
    }
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    !out.contains("ipc:") // its errors start with "tessera-ui ipc:"
}
#[cfg(not(unix))]
fn tessera_call(_: &[&str]) -> bool {
    false
}

/// Whether do-not-disturb is on, if this PC has a way to tell.
fn dnd_now() -> Option<bool> {
    if let Some(p) = tessera_focus() {
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()?;
        return Some(v["active"].as_str().is_some_and(|a| !a.is_empty()));
    }
    let out = std::process::Command::new("dunstctl").arg("is-paused").output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim() == "true")
}

/// Re-check do-not-disturb now (after Mira changed it).
fn dnd_kick() -> &'static tokio::sync::Notify {
    static N: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();
    N.get_or_init(tokio::sync::Notify::new)
}

/// Keeps do-not-disturb fresh (toggled from the PC too). Tessera's focus
/// file is watched (inotify: nothing runs until it changes); dunst has no
/// events, so `dunstctl` is asked every 30 s, and right after Mira itself
/// switches it.
pub fn watch_dnd() -> tokio::sync::watch::Sender<Option<bool>> {
    // Windows and macOS have no do-not-disturb state to read.
    let readable = !cfg!(any(windows, target_os = "macos"));
    let tx = tokio::sync::watch::Sender::new(if readable { dnd_now() } else { None });
    if readable {
        let t = tx.clone();
        tokio::spawn(async move {
            let dir = tessera_focus().and_then(|p| p.parent().map(std::path::Path::to_path_buf));
            let mut file_rx = dir.and_then(|d| mira_platform::fswatch::watch_dir(&d, &["focus.json"]));
            loop {
                // With the watch, the timer is only a backstop.
                let every = std::time::Duration::from_secs(if file_rx.is_some() { 300 } else { 30 });
                tokio::select! {
                    r = async { file_rx.as_mut().unwrap().recv().await }, if file_rx.is_some() => {
                        if r.is_none() {
                            file_rx = None; // the watch thread ended: poll
                        }
                    }
                    _ = tokio::time::sleep(every) => {}
                    _ = dnd_kick().notified() => {}
                }
                let now = tokio::task::spawn_blocking(dnd_now).await.ok().flatten();
                t.send_if_modified(|v| std::mem::replace(v, now) != now);
            }
        });
    }
    tx
}

pub fn run(cmd: SystemCmd) {
    tokio::spawn(async move {
        if cfg!(target_os = "macos") && cmd == SystemCmd::Lock {
            match mira_platform::power::lock_screen().await {
                Ok(()) => {
                    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                    mira_platform::presence::recheck();
                    return;
                }
                Err(e) => warn!(%e, "lock"),
            }
        }
        if matches!(cmd, SystemCmd::DndOn | SystemCmd::DndOff) && tessera_focus().is_some() {
            let on = cmd == SystemCmd::DndOn;
            let args: &[&str] = if on { &["call", "focus", "on", "dnd"] } else { &["call", "focus", "off"] };
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            let ok = tokio::task::spawn_blocking(move || tessera_call(&args.iter().map(String::as_str).collect::<Vec<_>>())).await.unwrap_or(false);
            if ok {
                return; // the focus file changes: the watch sees it
            }
            warn!(?cmd, "tessera didn't answer");
        }
        // Windows: straight API calls instead of a PowerShell per tap.
        if cfg!(windows) {
            let native = match cmd {
                SystemCmd::Lock => Some(mira_platform::power::lock_native()),
                SystemCmd::DisplayOff => Some(mira_platform::power::displays_native(false)),
                SystemCmd::DisplayOn => Some(mira_platform::power::displays_native(true)),
                SystemCmd::DndOn | SystemCmd::DndOff => None,
            };
            match native {
                Some(Ok(())) => {
                    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                    mira_platform::presence::recheck();
                    return;
                }
                Some(Err(e)) => warn!(?cmd, %e, "system action failed natively; trying the command"),
                None => {}
            }
        }
        for argv in commands(cmd) {
            match tokio::process::Command::new(argv[0])
                .args(&argv[1..])
                .status()
                .await
            {
                Ok(s) if s.success() => {
                    if matches!(cmd, SystemCmd::DndOn | SystemCmd::DndOff) {
                        dnd_kick().notify_one();
                    }
                    if matches!(cmd, SystemCmd::Lock | SystemCmd::DisplayOff | SystemCmd::DisplayOn) {
                        // The locker / displays settle a moment later.
                        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                        mira_platform::presence::recheck();
                    }
                    return;
                }
                Ok(s) => warn!(?cmd, ?argv, %s, "system action failed"),
                Err(_) => continue, // not installed: try the next
            }
        }
        warn!(?cmd, "no way to do this on this PC");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_has_a_command() {
        for c in [SystemCmd::Lock, SystemCmd::DisplayOff, SystemCmd::DisplayOn, SystemCmd::DndOn, SystemCmd::DndOff] {
            // Windows' Focus assist has no public API: no command, and the
            // phone gets `Dnd { on: None }` (no way to toggle it).
            let dnd = matches!(c, SystemCmd::DndOn | SystemCmd::DndOff);
            assert_eq!(commands(c).is_empty(), dnd && cfg!(windows), "{c:?}");
        }
    }

    #[test]
    fn wire_format() {
        let m: mira_proto::ClientMsg =
            serde_json::from_str(r#"{"System":{"cmd":"DisplayOff"}}"#).unwrap();
        assert_eq!(
            m,
            mira_proto::ClientMsg::System {
                cmd: SystemCmd::DisplayOff
            }
        );
    }
}
