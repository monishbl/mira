//! The focused app: the owner of the frontmost normal window, from
//! CoreGraphics' window list (in-process, ~1 ms, every 750 ms). Titles need
//! the Screen Recording permission; without it only the app is known.

use super::desktop::cg_windows;
use mira_proto::FocusInfo;
use std::time::Duration;
use tokio::sync::watch;

pub async fn run(tx: watch::Sender<Option<FocusInfo>>) {
    while !tx.is_closed() {
        let info = tokio::task::spawn_blocking(|| {
            cg_windows().into_iter().next().map(|w| FocusInfo { app: w.owner.to_lowercase(), title: w.title })
        })
        .await
        .ok()
        .flatten();
        tx.send_if_modified(|c| {
            let changed = *c != info;
            *c = info;
            changed
        });
        tokio::time::sleep(Duration::from_millis(750)).await;
    }
}

/// Every normal window, for meeting detection and the like.
pub fn windows() -> Vec<crate::focus::Window> {
    cg_windows()
        .into_iter()
        .map(|w| crate::focus::Window { id: w.number.to_string(), app: w.owner.to_lowercase(), title: w.title })
        .collect()
}

pub fn active_id() -> Option<String> {
    cg_windows().into_iter().next().map(|w| w.number.to_string())
}
