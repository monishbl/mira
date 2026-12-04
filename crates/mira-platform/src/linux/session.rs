//! Which desktop this is, from the environment (see `crate::desktop::detect`),
//! and the IPC sockets that aren't always in it: mirad often runs as a
//! systemd user service, which only has what the session exported.

use crate::desktop::{Compositor, SessionEnv, detect};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn runtime_dir() -> Option<PathBuf> {
    var("XDG_RUNTIME_DIR").map(PathBuf::from)
}

pub fn env() -> SessionEnv {
    SessionEnv {
        hyprland: var("HYPRLAND_INSTANCE_SIGNATURE").is_some(),
        sway_socket: sway_socket().is_some(),
        i3_socket: i3_socket().is_some(),
        desktop: var("XDG_CURRENT_DESKTOP").or_else(|| var("XDG_SESSION_DESKTOP")).unwrap_or_default(),
        kde: var("KDE_FULL_SESSION").is_some() || var("KDE_SESSION_VERSION").is_some(),
        wayland: var("WAYLAND_DISPLAY").is_some() || (var("DISPLAY").is_none() && super::vkbd::socket().is_some()),
        x11: var("DISPLAY").is_some(),
    }
}

/// Looked up once: the session doesn't change under a running daemon.
pub fn compositor() -> Compositor {
    static C: OnceLock<Compositor> = OnceLock::new();
    *C.get_or_init(|| detect(&env()))
}

/// Is `pid` alive?
fn alive(pid: &str) -> bool {
    !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()) && Path::new("/proc").join(pid).exists()
}

/// `sway-ipc.<uid>.<pid>.sock` files in `dir` whose sway still runs, newest
/// pid last.
pub(crate) fn find_sway_sockets(dir: &Path, uid: u32, alive: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let prefix = format!("sway-ipc.{uid}.");
    let mut found: Vec<(u64, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            let pid = name.strip_prefix(&prefix)?.strip_suffix(".sock")?.to_string();
            alive(&pid).then(|| (pid.parse().unwrap_or(0), e.path()))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, p)| p).collect()
}

/// Sway's IPC socket: `$SWAYSOCK`, else the one sway made in the runtime
/// dir (when the service manager never got the variable).
pub fn sway_socket() -> Option<PathBuf> {
    if let Some(s) = var("SWAYSOCK").map(PathBuf::from)
        && s.exists()
    {
        return Some(s);
    }
    // SAFETY: getuid has no failure mode.
    let uid = unsafe { libc::getuid() };
    find_sway_sockets(&runtime_dir()?, uid, alive).pop()
}

/// i3's IPC socket: `$I3SOCK`, else `$XDG_RUNTIME_DIR/i3/ipc-socket.<pid>`.
pub fn i3_socket() -> Option<PathBuf> {
    if let Some(s) = var("I3SOCK").map(PathBuf::from)
        && s.exists()
    {
        return Some(s);
    }
    let dir = runtime_dir()?.join("i3");
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_str().and_then(|n| n.strip_prefix("ipc-socket.")).is_some_and(alive))
        .map(|e| e.path())
        .collect();
    found.sort();
    found.pop()
}

/// The IPC socket for [Compositor::is_sway_ipc] desktops.
pub fn ipc_socket() -> Option<PathBuf> {
    match compositor() {
        Compositor::Sway => sway_socket(),
        Compositor::I3 => i3_socket(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{Compositor as C, SessionEnv as E, detect};

    #[test]
    fn detects_each_desktop() {
        let wl = |de: &str| E { desktop: de.into(), wayland: true, x11: true, ..Default::default() };
        let x = |de: &str| E { desktop: de.into(), x11: true, ..Default::default() };
        // This machine: Hyprland sets DISPLAY too (XWayland).
        assert_eq!(detect(&E { hyprland: true, ..wl("Hyprland") }), C::Hyprland);
        assert_eq!(detect(&E { sway_socket: true, ..wl("sway") }), C::Sway);
        assert_eq!(detect(&wl("sway")), C::Sway);
        assert_eq!(detect(&wl("KDE")), C::Kde);
        assert_eq!(detect(&x("KDE")), C::Kde);
        assert_eq!(detect(&E { kde: true, ..x("") }), C::Kde);
        assert_eq!(detect(&wl("ubuntu:GNOME")), C::Gnome);
        assert_eq!(detect(&x("GNOME-Flashback:GNOME")), C::Gnome);
        assert_eq!(detect(&wl("pop:GNOME")), C::Gnome);
        assert_eq!(detect(&x("Budgie:GNOME")), C::X11);
        assert_eq!(detect(&E { i3_socket: true, ..x("i3") }), C::I3);
        assert_eq!(detect(&x("i3")), C::I3);
        assert_eq!(detect(&x("XFCE")), C::X11);
        assert_eq!(detect(&x("X-Cinnamon")), C::X11);
        assert_eq!(detect(&x("MATE")), C::X11);
        assert_eq!(detect(&wl("river")), C::Wayland);
        assert_eq!(detect(&wl("niri")), C::Wayland);
        assert_eq!(detect(&wl("COSMIC")), C::Wayland);
        assert_eq!(detect(&wl("labwc:wlroots")), C::Wayland);
        assert_eq!(detect(&E::default()), C::Other);
        // A stale SWAYSOCK without Wayland isn't sway.
        assert_eq!(detect(&E { sway_socket: true, ..x("XFCE") }), C::X11);
    }

    #[test]
    fn finds_live_sway_sockets_only() {
        let dir = std::env::temp_dir().join(format!("mira-sway-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["sway-ipc.1000.10.sock", "sway-ipc.1000.20.sock", "sway-ipc.1001.30.sock", "wayland-1", "sway-ipc.1000.x.sock"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let live = |pid: &str| pid == "20" || pid == "30";
        let found = find_sway_sockets(&dir, 1000, live);
        assert_eq!(found, vec![dir.join("sway-ipc.1000.20.sock")]);
        assert!(find_sway_sockets(&dir, 1000, |_| false).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
