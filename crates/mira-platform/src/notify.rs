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

/// A notification with buttons: `actions` are (key, label); the key
/// `"default"` is a click on the notification itself. Resolves with the key
/// the user picked, or `None` once it was dismissed or expired (after an
/// hour at most). Buttons need a freedesktop notification server (Linux);
/// elsewhere this is a plain [`send`] and resolves to `None` at once.
/// `body` is plain text (escaped for servers that read markup).
pub async fn send_with_actions(title: &str, body: &str, icon: &str, actions: &[(&str, &str)]) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        match linux::send_with_actions(title, body, icon, actions).await {
            Ok(a) => return a,
            Err(e) => tracing::debug!(%e, "desktop notification failed"),
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (icon, actions);
        send(title, body).await;
        None
    }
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

    pub async fn send_with_actions(
        title: &str,
        body: &str,
        icon: &str,
        actions: &[(&str, &str)],
    ) -> zbus::Result<Option<String>> {
        let conn = zbus::Connection::session().await?;
        // Subscribe before showing it, so a quick click isn't missed.
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.Notifications")?
            .path("/org/freedesktop/Notifications")?
            .build();
        let mut stream = zbus::MessageStream::for_match_rule(rule, &conn, Some(16)).await?;
        let acts: Vec<&str> = actions.iter().flat_map(|(k, l)| [*k, *l]).collect();
        let hints: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
        let body = escape(body);
        let reply = conn
            .call_method(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                Some("org.freedesktop.Notifications"),
                "Notify",
                &(super::APP_NAME, 0u32, icon, title, body.as_str(), acts, hints, -1i32),
            )
            .await?;
        let id: u32 = reply.body().deserialize()?;
        let wait = async {
            while let Some(Ok(msg)) = stream.next().await {
                match msg.header().member().map(|m| m.to_string()).as_deref() {
                    Some("ActionInvoked") => {
                        if let Ok((n, key)) = msg.body().deserialize::<(u32, String)>()
                            && n == id
                        {
                            return Some(key);
                        }
                    }
                    Some("NotificationClosed") => {
                        if let Ok((n, _)) = msg.body().deserialize::<(u32, u32)>()
                            && n == id
                        {
                            return None;
                        }
                    }
                    _ => {}
                }
            }
            None
        };
        Ok(tokio::time::timeout(std::time::Duration::from_secs(3600), wait).await.ok().flatten())
    }

    /// Bodies may be read as markup: names from a phone stay text.
    fn escape(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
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
