//! Focused app, window list and focusing, per desktop: Hyprland's sockets
//! (below), Sway / i3 IPC (`sway.rs`), a KWin script (`kwin.rs`), the
//! GNOME Shell extension (`gnome.rs`) or EWMH tools on X11 (`x11.rs`).

use crate::desktop::Compositor;
use mira_proto::FocusInfo;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::watch;
use tracing::{debug, info};

pub(crate) fn hypr_dir() -> Option<PathBuf> {
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let runtime = std::env::var("XDG_RUNTIME_DIR").ok()?;
    Some(PathBuf::from(runtime).join("hypr").join(sig))
}

fn compositor() -> Compositor {
    super::session::compositor()
}

/// This desktop tells when windows / workspaces change (so readers needn't
/// poll).
fn has_events() -> bool {
    match compositor() {
        Compositor::Hyprland => hypr_dir().is_some(),
        Compositor::Sway | Compositor::I3 => super::session::ipc_socket().is_some(),
        Compositor::Kde | Compositor::Gnome => true,
        Compositor::X11 => crate::desktop::which("xprop") && crate::desktop::which("wmctrl"),
        Compositor::Wayland | Compositor::MacOs | Compositor::Windows | Compositor::Other => false,
    }
}

/// Bumped when a window opens, closes or changes title (the desktop's
/// events), so window-list readers needn't poll.
static WINDOWS: std::sync::LazyLock<watch::Sender<u64>> = std::sync::LazyLock::new(|| watch::Sender::new(0));

pub fn window_changes() -> Option<watch::Receiver<u64>> {
    has_events().then(|| WINDOWS.subscribe())
}

pub(crate) fn windows_changed() {
    WINDOWS.send_modify(|n| *n = n.wrapping_add(1));
}

/// Bumped on anything the desktop views show: windows, focus, workspaces,
/// monitors (a superset of [WINDOWS]).
static DESKTOP: std::sync::LazyLock<watch::Sender<u64>> = std::sync::LazyLock::new(|| watch::Sender::new(0));

pub fn desktop_changes() -> Option<watch::Receiver<u64>> {
    has_events().then(|| DESKTOP.subscribe())
}

pub(crate) fn desktop_changed() {
    DESKTOP.send_modify(|n| *n = n.wrapping_add(1));
}

/// Bumped when Sway reloads its config (runtime binds are gone).
static SWAY_RELOADS: std::sync::LazyLock<watch::Sender<u64>> = std::sync::LazyLock::new(|| watch::Sender::new(0));

pub fn sway_reloads() -> Option<watch::Receiver<u64>> {
    (compositor() == Compositor::Sway).then(|| SWAY_RELOADS.subscribe())
}

/// Runs a future to completion from sync code (D-Bus backends), on a
/// helper thread so it works on and off the runtime's threads. None
/// without a runtime.
pub(crate) fn block<F>(f: F) -> Option<F::Output>
where
    F: std::future::Future + Send,
    F::Output: Send,
{
    let h = tokio::runtime::Handle::try_current().ok()?;
    std::thread::scope(|s| s.spawn(|| h.block_on(f)).join().ok())
}

/// Hyprland events that change the window list, focus or workspaces.
pub(crate) fn desktop_event(ev: &str) -> bool {
    let base = ev.strip_suffix("v2").unwrap_or(ev);
    matches!(
        base,
        "openwindow"
            | "closewindow"
            | "windowtitle"
            | "movewindow"
            | "activewindow"
            | "workspace"
            | "createworkspace"
            | "destroyworkspace"
            | "renameworkspace"
            | "moveworkspace"
            | "focusedmon"
            | "activespecial"
            | "changefloatingmode"
            | "fullscreen"
            | "monitoradded"
            | "monitorremoved"
            | "minimized"
    )
}

/// Bumped on Hyprland's `configreloaded` event (runtime binds are gone).
static RELOADS: std::sync::LazyLock<watch::Sender<u64>> = std::sync::LazyLock::new(|| watch::Sender::new(0));

pub fn reloads() -> Option<watch::Receiver<u64>> {
    hypr_dir().map(|_| RELOADS.subscribe())
}

pub fn hypr_command(cmd: &str) -> Option<String> {
    hypr_request(cmd)
}

/// Follows the focused app (and feeds the change counters) for as long as
/// anyone listens.
pub async fn run(tx: watch::Sender<Option<FocusInfo>>) {
    let c = compositor();
    info!(desktop = c.name(), "desktop backend");
    match c {
        Compositor::Hyprland => run_hyprland(tx).await,
        Compositor::Sway | Compositor::I3 => loop {
            let bump = |ch: super::sway::Change| match ch {
                super::sway::Change::Windows => windows_changed(),
                super::sway::Change::Desktop => desktop_changed(),
                super::sway::Change::Reload => SWAY_RELOADS.send_modify(|n| *n = n.wrapping_add(1)),
            };
            let ok = super::sway::follow(&tx, bump).await;
            if tx.is_closed() {
                return;
            }
            // Gone (sway restarting, or not up yet): look again.
            tokio::time::sleep(Duration::from_secs(if ok { 2 } else { 10 })).await;
        },
        Compositor::Kde => super::kwin::run(tx).await,
        Compositor::Gnome => super::gnome::run(tx).await,
        Compositor::X11 if crate::desktop::which("xprop") => loop {
            let ok = super::x11::follow(&tx).await;
            if tx.is_closed() || !ok {
                return;
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        },
        _ => info!("focused-app tracking isn't available on this desktop"),
    }
}

async fn run_hyprland(tx: watch::Sender<Option<FocusInfo>>) {
    let Some(dir) = hypr_dir() else { return };
    loop {
        // Current window first, then follow events.
        if let Some(f) = active_window(&dir).await {
            tx.send_replace(Some(f));
        }
        match UnixStream::connect(dir.join(".socket2.sock")).await {
            Ok(sock) => {
                windows_changed(); // anything may have changed while disconnected
                desktop_changed();
                let mut lines = BufReader::new(sock).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let ev = line.split_once(">>").map_or(line.as_str(), |(e, _)| e);
                    if matches!(ev, "openwindow" | "closewindow" | "windowtitle" | "windowtitlev2" | "movewindow" | "movewindowv2") {
                        windows_changed();
                    }
                    if desktop_event(ev) {
                        desktop_changed();
                    }
                    if ev == "configreloaded" {
                        RELOADS.send_modify(|n| *n = n.wrapping_add(1));
                    }
                    if let Some(rest) = line.strip_prefix("activewindow>>") {
                        let (class, title) = rest.split_once(',').unwrap_or((rest, ""));
                        let info = (!class.is_empty()).then(|| FocusInfo {
                            app: class.to_lowercase(),
                            title: title.to_string(),
                        });
                        tx.send_if_modified(|cur| {
                            let changed = *cur != info;
                            *cur = info;
                            changed
                        });
                    }
                }
            }
            Err(e) => debug!(%e, "hyprland event socket"),
        }
        if tx.is_closed() {
            return;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

/// `hyprctl activewindow -j` over the request socket.
async fn active_window(dir: &std::path::Path) -> Option<FocusInfo> {
    let mut s = UnixStream::connect(dir.join(".socket.sock")).await.ok()?;
    s.write_all(b"j/activewindow").await.ok()?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.ok()?;
    let v: serde_json::Value = serde_json::from_slice(&buf).ok()?;
    let class = v["class"].as_str()?.to_lowercase();
    Some(FocusInfo {
        app: class,
        title: v["title"].as_str().unwrap_or_default().to_string(),
    })
}

/// The parent of `pid` (from /proc).
fn parent_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // "pid (comm) state ppid ...": comm may hold spaces and parens.
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

/// The first of `pid` and its parents (up to 16 levels) that `has_window`.
pub(crate) fn window_owner(pid: u32, has_window: impl Fn(u32) -> bool, parent: impl Fn(u32) -> Option<u32>) -> Option<u32> {
    let mut p = Some(pid);
    for _ in 0..16 {
        let cur = p.filter(|&x| x > 1)?;
        if has_window(cur) {
            return Some(cur);
        }
        p = parent(cur);
    }
    None
}

/// Focuses the window of `pid` or of its nearest parent that owns one
/// (e.g. the terminal a CLI runs in).
pub fn focus_process(pid: u32) -> bool {
    if compositor() != Compositor::Hyprland {
        let wins = crate::desktop::windows();
        let Some(owner) = window_owner(pid, |p| wins.iter().any(|w| w.pid == p), parent_of) else { return false };
        return wins.iter().find(|w| w.pid == owner).is_some_and(|w| focus_id(&w.id));
    }
    if hypr_dir().is_none() {
        return false;
    }
    let mut p = Some(pid);
    for _ in 0..16 {
        let Some(cur) = p.filter(|&x| x > 1) else { break };
        if dispatch(&format!("hl.dsp.focus({{ window = \"pid:{cur}\" }})"), &format!("focuswindow pid:{cur}")) {
            return true;
        }
        p = parent_of(cur);
    }
    false
}

/// Which dispatch syntax this Hyprland takes: 0 unknown, 1 Lua
/// (`hl.dsp.*`: 0.55+ with a Lua config), 2 the classic one.
static SYNTAX: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Runs a dispatcher in whichever syntax this Hyprland speaks: `lua` is
/// the `hl.dsp.…(…)` expression, `legacy` the classic `name args`. Each
/// side refuses the other's syntax outright (a Lua parse error, or
/// "invalid dispatcher"), so trying the second after the first is
/// harmless. Every call must name its target explicitly: Lua dispatchers
/// ignore unknown keys and fall back to the active window.
pub(crate) fn dispatch(lua: &str, legacy: &str) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let order: [u8; 2] = if SYNTAX.load(Relaxed) == 2 { [2, 1] } else { [1, 2] };
    for mode in order {
        let cmd = if mode == 1 { lua } else { legacy };
        if cmd.is_empty() {
            continue;
        }
        let Some(reply) = hypr_request(&format!("dispatch {cmd}")) else { return false };
        if reply.trim() == "ok" {
            SYNTAX.store(mode, Relaxed);
            return true;
        }
        debug!(cmd, reply = reply.trim(), "hyprland dispatch refused");
    }
    false
}

/// A config change: Lua (`eval`, Lua configs) or a classic `keyword`.
/// Like [dispatch], each side refuses the other's form.
pub(crate) fn config_call(lua: &str, keyword: &str) -> bool {
    for cmd in [format!("eval {lua}"), format!("keyword {keyword}")] {
        match hypr_request(&cmd) {
            Some(r) if r.trim() == "ok" => return true,
            Some(r) => debug!(cmd, reply = r.trim(), "hyprland refused"),
            None => return false,
        }
    }
    false
}

/// One request on Hyprland's command socket (blocking).
pub(crate) fn hypr_request(cmd: &str) -> Option<String> {
    use std::io::{Read, Write};
    let dir = hypr_dir()?;
    let mut s = std::os::unix::net::UnixStream::connect(dir.join(".socket.sock")).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
    s.write_all(cmd.as_bytes()).ok()?;
    let mut reply = String::new();
    s.read_to_string(&mut reply).ok()?;
    Some(reply)
}

pub fn windows() -> Vec<crate::focus::Window> {
    if compositor() != Compositor::Hyprland {
        return crate::desktop::windows().into_iter().map(|w| crate::focus::Window { id: w.id, app: w.app, title: w.title }).collect();
    }
    let Some(reply) = hypr_request("j/clients") else {
        return Vec::new();
    };
    let v: serde_json::Value = serde_json::from_str(&reply).unwrap_or_default();
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["mapped"].as_bool() != Some(false))
        .filter_map(|c| {
            Some(crate::focus::Window {
                id: c["address"].as_str()?.to_string(),
                app: c["class"].as_str().unwrap_or_default().to_lowercase(),
                title: c["title"].as_str().unwrap_or_default().to_string(),
            })
        })
        .collect()
}

pub fn active_id() -> Option<String> {
    if compositor() != Compositor::Hyprland {
        return crate::desktop::windows().into_iter().find(|w| w.focused).map(|w| w.id);
    }
    let v: serde_json::Value = serde_json::from_str(&hypr_request("j/activewindow")?).ok()?;
    v["address"].as_str().map(String::from)
}

/// A Hyprland window address ("0x5a3f…"): anything else could smuggle a
/// command into a dispatch.
pub(crate) fn valid_address(id: &str) -> bool {
    id.len() > 2 && id.starts_with("0x") && id[2..].chars().all(|c| c.is_ascii_hexdigit())
}

pub fn focus_id(id: &str) -> bool {
    use crate::desktop::WinOp;
    match compositor() {
        Compositor::Hyprland => {}
        Compositor::Sway | Compositor::I3 => return super::sway::window_op(Some(id), WinOp::Focus).is_ok(),
        Compositor::X11 => return super::x11::focus_id(id),
        Compositor::Kde => return block(super::kwin::window_op(id, &WinOp::Focus, None)).is_some_and(|r| r.is_ok()),
        Compositor::Gnome => return block(super::gnome::window_op(Some(id), WinOp::Focus)).is_some_and(|r| r.is_ok()),
        Compositor::Wayland | Compositor::MacOs | Compositor::Windows | Compositor::Other => return false,
    }
    if !valid_address(id) {
        return false;
    }
    dispatch(&format!("hl.dsp.focus({{ window = \"address:{id}\" }})"), &format!("focuswindow address:{id}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn addresses() {
        assert!(super::valid_address("0x55f943541690"));
        assert!(!super::valid_address("0x"));
        assert!(!super::valid_address("0x12,workspace 3"));
        assert!(!super::valid_address("12"));
    }

    #[test]
    fn window_owner_walks_up_to_a_window() {
        // 300 (a CLI) → 200 (shell) → 100 (terminal, has the window).
        let parent = |p: u32| match p {
            300 => Some(200),
            200 => Some(100),
            100 => Some(1),
            _ => None,
        };
        assert_eq!(super::window_owner(300, |p| p == 100, parent), Some(100));
        assert_eq!(super::window_owner(300, |p| p == 300, parent), Some(300));
        assert_eq!(super::window_owner(300, |_| false, parent), None);
    }

    #[test]
    fn desktop_events() {
        assert!(super::desktop_event("workspacev2"));
        assert!(super::desktop_event("activewindow"));
        assert!(!super::desktop_event("submap"));
    }
}
