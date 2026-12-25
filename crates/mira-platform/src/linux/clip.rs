//! Clipboard history source. Wayland: `wl-paste --watch` runs a tiny
//! command each time the clipboard changes (so nothing runs in between);
//! after each change the text is read once with `wl-paste`. That needs a
//! data-control protocol, which GNOME doesn't offer: there (and on X11)
//! `clipnotify` blocks until a selection changes, then `xclip` reads it.

use crate::desktop::Compositor;
use std::process::Stdio;
use tokio::io::AsyncBufReadExt;
use tokio::sync::mpsc;
use tracing::debug;

/// Biggest text kept (longer copies are cut).
const MAX: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Mode {
    WlPaste,
    /// clipnotify + xclip (X11, or XWayland on GNOME).
    Xclip,
}

pub(crate) fn mode(c: Compositor, has: &dyn Fn(&str) -> bool, wayland: bool, x11: bool) -> Option<Mode> {
    if wayland && c != Compositor::Gnome && has("wl-paste") {
        Some(Mode::WlPaste)
    } else if x11 && has("clipnotify") && has("xclip") {
        Some(Mode::Xclip)
    } else {
        None
    }
}

pub(crate) fn can_watch(c: Compositor, has: &dyn Fn(&str) -> bool) -> bool {
    mode(c, has, std::env::var_os("WAYLAND_DISPLAY").is_some(), std::env::var_os("DISPLAY").is_some()).is_some()
}

pub fn watch() -> Option<mpsc::Receiver<String>> {
    let c = super::session::compositor();
    match mode(c, &crate::desktop::which, std::env::var_os("WAYLAND_DISPLAY").is_some(), std::env::var_os("DISPLAY").is_some())? {
        Mode::WlPaste => wl_watch(),
        Mode::Xclip => Some(x_watch()),
    }
}

/// clipnotify exits when a selection changes; then the clipboard is read
/// (unchanged text, e.g. a PRIMARY selection, is skipped).
fn x_watch() -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel(8);
    tokio::spawn(async move {
        let mut last = x_read().await;
        loop {
            let child = tokio::process::Command::new("clipnotify").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true).spawn();
            let Ok(mut child) = child else { return };
            tokio::select! {
                st = child.wait() => {
                    if !st.is_ok_and(|s| s.success()) {
                        debug!("clipboard watch: clipnotify failed");
                        return;
                    }
                }
                _ = tx.closed() => return,
            }
            let t = x_read().await;
            if t.is_some() && t != last {
                last = t.clone();
                if tx.send(t.unwrap_or_default()).await.is_err() {
                    return;
                }
            }
        }
    });
    rx
}

async fn x_read() -> Option<String> {
    let types = tokio::process::Command::new("xclip").args(["-o", "-selection", "clipboard", "-t", "TARGETS"]).output().await.ok()?;
    if !is_plain_text(&String::from_utf8_lossy(&types.stdout)) {
        return None;
    }
    let o = tokio::process::Command::new("xclip").args(["-o", "-selection", "clipboard", "-t", "UTF8_STRING"]).output().await.ok()?;
    if !o.status.success() {
        return None;
    }
    let mut b = o.stdout;
    b.truncate(MAX);
    let t = String::from_utf8_lossy(&b).to_string();
    (!t.trim().is_empty()).then_some(t)
}

fn wl_watch() -> Option<mpsc::Receiver<String>> {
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

/// Types password managers add to mark a copy secret: KDE's hint
/// (KeePassXC, KWallet), and the nspasteboard.org ones some cross-platform
/// managers set on Linux too.
const SECRET_TYPES: &[&str] = &["x-kde-passwordManagerHint", "org.nspasteboard.ConcealedType", "org.nspasteboard.TransientType"];

/// Text offered, and not a password manager's secret.
pub(crate) fn is_plain_text(types: &str) -> bool {
    let secret = types.lines().any(|t| SECRET_TYPES.contains(&t.trim()));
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
        assert!(!super::is_plain_text("text/plain;charset=utf-8\norg.nspasteboard.ConcealedType\n"));
        assert!(!super::is_plain_text("UTF8_STRING\norg.nspasteboard.TransientType\n"));
        // xclip's TARGETS list.
        assert!(super::is_plain_text("TARGETS\nTIMESTAMP\nUTF8_STRING\nTEXT\n"));
    }

    #[test]
    fn watch_mode_per_desktop() {
        use super::{Compositor as C, Mode, mode};
        let all = |_: &str| true;
        let x_only = |t: &str| t == "clipnotify" || t == "xclip";
        assert_eq!(mode(C::Hyprland, &all, true, true), Some(Mode::WlPaste));
        // GNOME has no data-control: XWayland instead.
        assert_eq!(mode(C::Gnome, &all, true, true), Some(Mode::Xclip));
        assert_eq!(mode(C::X11, &all, false, true), Some(Mode::Xclip));
        assert_eq!(mode(C::Kde, &x_only, true, true), Some(Mode::Xclip));
        assert_eq!(mode(C::Gnome, &|t: &str| t == "wl-paste", true, true), None);
    }
}
