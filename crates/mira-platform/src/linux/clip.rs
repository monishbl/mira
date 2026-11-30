//! Clipboard history source: `wl-paste --watch` runs a tiny command each
//! time the clipboard changes (so nothing runs in between); after each
//! change the text is read once with `wl-paste`.

use std::process::Stdio;
use tokio::io::AsyncBufReadExt;
use tokio::sync::mpsc;
use tracing::debug;

/// Biggest text kept (longer copies are cut).
const MAX: usize = 16 * 1024;

pub fn watch() -> Option<mpsc::Receiver<String>> {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() || !crate::desktop::which("wl-paste") {
        return None;
    }
    let (tx, rx) = mpsc::channel(8);
    tokio::spawn(async move {
        // The command drains what wl-paste pipes to it and prints one line
        // per change; the read below picks the right type.
        let child = tokio::process::Command::new("wl-paste")
            .args(["--watch", "sh", "-c", "cat >/dev/null; echo"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => return debug!(%e, "clipboard watch"),
        };
        let Some(out) = child.stdout.take() else { return };
        let mut lines = tokio::io::BufReader::new(out).lines();
        loop {
            tokio::select! {
                l = lines.next_line() => match l {
                    Ok(Some(_)) => {}
                    _ => break,
                },
                _ = tx.closed() => break,
            }
            if let Some(t) = read_text().await
                && tx.send(t).await.is_err()
            {
                break;
            }
        }
        let _ = child.kill().await;
    });
    Some(rx)
}

/// The clipboard as text, unless it isn't text or a password manager
/// marked it secret.
async fn read_text() -> Option<String> {
    let types = tokio::process::Command::new("wl-paste").arg("--list-types").output().await.ok()?;
    let types = String::from_utf8_lossy(&types.stdout).to_string();
    if !is_plain_text(&types) {
        return None;
    }
    let o = tokio::process::Command::new("wl-paste").args(["--no-newline", "--type", "text/plain"]).output().await.ok()?;
    if !o.status.success() {
        return None;
    }
    let mut b = o.stdout;
    b.truncate(MAX);
    let t = String::from_utf8_lossy(&b).to_string();
    (!t.trim().is_empty()).then_some(t)
}

/// Text offered, and not a password manager's secret.
pub(crate) fn is_plain_text(types: &str) -> bool {
    let secret = types.lines().any(|t| t.trim() == "x-kde-passwordManagerHint");
    let text = types.lines().any(|t| {
        let t = t.trim();
        t.starts_with("text/plain") || t == "UTF8_STRING" || t == "STRING" || t == "TEXT"
    });
    text && !secret
}

#[cfg(test)]
mod tests {
    #[test]
    fn secrets_and_images_are_skipped() {
        assert!(super::is_plain_text("text/plain;charset=utf-8\nUTF8_STRING\n"));
        assert!(!super::is_plain_text("image/png\n"));
        assert!(!super::is_plain_text("text/plain\nx-kde-passwordManagerHint\n"));
    }
}
