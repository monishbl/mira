//! Desktop notifications on the PC (D6: mirrored to the phone).
//!
//! Linux: a D-Bus monitor connection sees every
//! `org.freedesktop.Notifications.Notify` call (read-only). Windows'
//! notification listener needs a packaged app identity: not supported yet.

use mira_proto::PcNotification;
use tokio::sync::mpsc;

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
