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
                let mut lines = BufReader::new(sock).lines();
                while let Ok(Some(line)) = lines.next_line().await {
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
