use mira_proto::FocusInfo;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::watch;
use tracing::{debug, info};

fn hypr_dir() -> Option<PathBuf> {
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let runtime = std::env::var("XDG_RUNTIME_DIR").ok()?;
    Some(PathBuf::from(runtime).join("hypr").join(sig))
}

/// Bumped when a window opens, closes or changes title (Hyprland's
/// events), so window-list readers needn't poll `j/clients`.
static WINDOWS: std::sync::LazyLock<watch::Sender<u64>> = std::sync::LazyLock::new(|| watch::Sender::new(0));

pub fn window_changes() -> Option<watch::Receiver<u64>> {
    hypr_dir().map(|_| WINDOWS.subscribe())
}

fn windows_changed() {
    WINDOWS.send_modify(|n| *n = n.wrapping_add(1));
}

/// Bumped on Hyprland's `configreloaded` event (runtime binds are gone).
static RELOADS: std::sync::LazyLock<watch::Sender<u64>> = std::sync::LazyLock::new(|| watch::Sender::new(0));

pub fn reloads() -> Option<watch::Receiver<u64>> {
    hypr_dir().map(|_| RELOADS.subscribe())
}

pub fn hypr_command(cmd: &str) -> Option<String> {
    hypr_request(cmd)
}

pub async fn run(tx: watch::Sender<Option<FocusInfo>>) {
    let Some(dir) = hypr_dir() else {
        info!("focused-app tracking: only Hyprland is supported on Linux so far");
        return;
    };
    loop {
        // Current window first, then follow events.
        if let Some(f) = active_window(&dir).await {
            tx.send_replace(Some(f));
        }
        match UnixStream::connect(dir.join(".socket2.sock")).await {
            Ok(sock) => {
                windows_changed(); // anything may have changed while disconnected
                let mut lines = BufReader::new(sock).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let ev = line.split_once(">>").map_or(line.as_str(), |(e, _)| e);
                    if matches!(ev, "openwindow" | "closewindow" | "windowtitle" | "windowtitlev2" | "movewindow" | "movewindowv2") {
                        windows_changed();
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

/// `hyprctl dispatch focuswindow pid:N` for `pid` and its parents, nearest
/// first, until one owns a window.
pub fn focus_process(pid: u32) -> bool {
    use std::io::{Read, Write};
    let Some(dir) = hypr_dir() else {
        return false;
    };
    let mut p = Some(pid);
    for _ in 0..16 {
        let Some(cur) = p.filter(|&x| x > 1) else { break };
        if let Ok(mut s) = std::os::unix::net::UnixStream::connect(dir.join(".socket.sock")) {
            let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
            let mut reply = String::new();
            if s.write_all(format!("dispatch focuswindow pid:{cur}").as_bytes()).is_ok()
                && s.read_to_string(&mut reply).is_ok()
                && reply.trim() == "ok"
            {
                return true;
            }
        }
        p = parent_of(cur);
    }
    false
}

/// One request on Hyprland's command socket (blocking).
fn hypr_request(cmd: &str) -> Option<String> {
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
    let v: serde_json::Value = serde_json::from_str(&hypr_request("j/activewindow")?).ok()?;
    v["address"].as_str().map(String::from)
}

pub fn focus_id(id: &str) -> bool {
    // Addresses are hex ("0x5a3f…"); anything else could smuggle a command.
    if !id.starts_with("0x") || !id[2..].chars().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    hypr_request(&format!("dispatch focuswindow address:{id}")).is_some_and(|r| r.trim() == "ok")
}
