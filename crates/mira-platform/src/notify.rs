//! Desktop notifications on the PC (D6: mirrored to the phone).
//!
//! Linux: a D-Bus monitor connection sees every
//! `org.freedesktop.Notifications.Notify` call (read-only). Windows'
//! notification listener needs a packaged app identity: not supported yet.
//! macOS has no API to read other apps' notifications (only the private
//! database behind Full Disk Access): not mirrored.

use mira_proto::PcNotification;
use tokio::sync::mpsc;

/// The app name Mira's own notifications carry (so they aren't mirrored
/// back to the phones).
pub const APP_NAME: &str = "Mira";

/// Shows a desktop notification on the PC (Linux: the freedesktop
/// notification service; Windows: a toast; macOS: Notification Center via
/// `osascript`, shown as "Script Editor"). Best effort: errors are logged
/// at debug level only.
pub async fn send(title: &str, body: &str) {
    #[cfg(target_os = "linux")]
    if let Err(e) = linux::send(title, body).await {
        tracing::debug!(%e, "desktop notification failed");
    }
    #[cfg(windows)]
    {
        let (t, b) = (title.to_string(), body.to_string());
        let r = tokio::task::spawn_blocking(move || win::send(&t, &b)).await;
        if let Ok(Err(e)) = r {
            tracing::debug!(%e, "desktop notification failed");
        }
    }
    #[cfg(target_os = "macos")]
    {
        use crate::mac::quote;
        let script = format!("display notification {} with title {}", quote(body), quote(title));
        if let Err(e) = crate::mac::osascript(&script).await {
            tracing::debug!(%e, "desktop notification failed");
        }
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    let _ = (title, body);
}

#[cfg(windows)]
mod win {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::core::HSTRING;

    /// Toasts need a registered app id; an unpackaged program borrows
    /// PowerShell's (shown as "Windows PowerShell"), as many tools do.
    const AUMID: &str = "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe";

    fn esc(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    }

    pub fn send(title: &str, body: &str) -> windows::core::Result<()> {
        let xml = format!(
            "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
            esc(title),
            esc(body)
        );
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(xml))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?.Show(&toast)
    }
}

/// Notifications as they're posted. Ends if monitoring isn't possible.
pub fn watch() -> mpsc::Receiver<PcNotification> {
    let (tx, rx) = mpsc::channel(64);
    #[cfg(target_os = "linux")]
    tokio::spawn(linux::run(tx));
    #[cfg(not(target_os = "linux"))]
    drop(tx);
    rx
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use futures::StreamExt;
    use std::collections::HashMap;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tracing::{debug, info};
    use zbus::zvariant::OwnedValue;

    pub async fn send(title: &str, body: &str) -> zbus::Result<()> {
        let conn = zbus::Connection::session().await?;
        let hints: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
        conn.call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(super::APP_NAME, 0u32, "phone", title, body, Vec::<&str>::new(), hints, -1i32),
        )
        .await?;
        Ok(())
    }

    pub async fn run(tx: mpsc::Sender<PcNotification>) {
        let conn = match zbus::connection::Builder::session() {
            Ok(b) => match b.build().await {
                Ok(c) => c,
                Err(e) => return debug!(%e, "notifications: no session bus"),
            },
            Err(e) => return debug!(%e, "notifications: no session bus"),
        };
        let rule = "type='method_call',interface='org.freedesktop.Notifications',member='Notify'";
        let res = conn
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus.Monitoring"),
                "BecomeMonitor",
                &(vec![rule], 0u32),
            )
            .await;
        if let Err(e) = res {
            return debug!(%e, "notifications: can't monitor the session bus");
        }
        info!("mirroring desktop notifications to phones");
        let mut stream = zbus::MessageStream::from(&conn);
        while let Some(Ok(msg)) = stream.next().await {
            let h = msg.header();
            if h.member().map(|m| m.as_str()) != Some("Notify") {
                continue;
            }
            type Body = (
                String,
                u32,
                String,
                String,
                String,
                Vec<String>,
                HashMap<String, OwnedValue>,
                i32,
            );
            let Ok((app, _, _, title, body, _, _, _)) = msg.body().deserialize::<Body>() else {
                continue;
            };
            let n = PcNotification {
                app,
                title,
                body: strip_markup(&body),
                time: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
            };
            if tx.send(n).await.is_err() {
                return;
            }
        }
    }

    /// Notification bodies may carry a little HTML-ish markup.
    fn strip_markup(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut in_tag = false;
        for c in s.chars() {
            match c {
                '<' => in_tag = true,
                '>' => in_tag = false,
                _ if !in_tag => out.push(c),
                _ => {}
            }
        }
        out.replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
    }
}
