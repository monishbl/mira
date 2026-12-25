//! Desktop notifications on the PC (D6: mirrored to the phone).
//!
//! Linux: a D-Bus monitor connection sees every
//! `org.freedesktop.Notifications.Notify` call (read-only). Windows: the
//! notification listener, asked every two seconds; it can list and dismiss,
//! never press a button.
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
    use super::{PcNotification, Seen};
    use std::collections::{HashMap, VecDeque};
    use std::sync::Mutex;
    use std::time::Duration;
    use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus as Access};
    use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, ToastNotification, ToastNotificationManager, UserNotification};
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    use windows::core::HSTRING;

    /// What Mira showed lately: its toasts carry PowerShell's name, so they
    /// are known by their words.
    static OURS: Mutex<VecDeque<(String, String)>> = Mutex::new(VecDeque::new());

    /// Toasts need a registered app id; an unpackaged program borrows
    /// PowerShell's (shown as "Windows PowerShell"), as many tools do.
    const AUMID: &str = "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe";

    fn esc(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    }

    pub fn send(title: &str, body: &str) -> windows::core::Result<()> {
        {
            let mut o = OURS.lock().unwrap();
            o.push_back((title.to_string(), body.to_string()));
            while o.len() > 32 {
                o.pop_front();
            }
        }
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

    pub fn allowed() -> bool {
        UserNotificationListener::Current().and_then(|l| l.GetAccessStatus()).is_ok_and(|s| s == Access::Allowed)
    }

    pub fn close(id: u32) -> windows::core::Result<()> {
        UserNotificationListener::Current()?.RemoveNotification(id)
    }

    fn read(n: &UserNotification) -> windows::core::Result<PcNotification> {
        let binding = n.Notification()?.Visual()?.GetBinding(&KnownNotificationBindings::ToastGeneric()?)?;
        let mut lines = Vec::new();
        for t in binding.GetTextElements()? {
            lines.push(t.Text()?.to_string());
        }
        let title = if lines.is_empty() { String::new() } else { lines.remove(0) };
        // Some apps' notifications say no app.
        let app = n.AppInfo().and_then(|a| a.DisplayInfo()).and_then(|d| d.DisplayName()).map(|s| s.to_string()).unwrap_or_default();
        // 100 ns steps since 1601.
        let time = (n.CreationTime()?.UniversalTime / 10_000_000 - 11_644_473_600).max(0) as u64;
        Ok(PcNotification { app, title, body: lines.join("\n"), time })
    }

    /// Follows Notification Center until nobody listens (its change event
    /// isn't there for programs without a package).
    pub fn run(tx: &tokio::sync::mpsc::Sender<Seen>) -> windows::core::Result<()> {
        // SAFETY: this thread's own COM; it lives as long as the thread.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        let l = UserNotificationListener::Current()?;
        if l.GetAccessStatus()? != Access::Allowed {
            l.RequestAccessAsync()?.join()?;
        }
        let mut known: HashMap<u32, i64> = HashMap::new();
        let mut first = true;
        let mut call = 0u64;
        loop {
            // Switched off in Windows' settings: an empty list, no error.
            let mut now = HashMap::new();
            for n in l.GetNotificationsAsync(NotificationKinds::Toast)?.join()? {
                let (id, at) = (n.Id()?, n.CreationTime()?.UniversalTime);
                now.insert(id, at);
                // What was there before Mira isn't news.
                if first || known.get(&id) == Some(&at) {
                    continue;
                }
                let Ok(note) = read(&n) else { continue };
                if OURS.lock().unwrap().iter().any(|(t, b)| *t == note.title && *b == note.body) {
                    continue;
                }
                call += 1;
                for s in [Seen::Posted { call, note, actions: Vec::new(), resident: false }, Seen::Shown { call, id }] {
                    if tx.blocking_send(s).is_err() {
                        return Ok(());
                    }
                }
            }
            for id in known.keys().filter(|id| !now.contains_key(id)) {
                if tx.blocking_send(Seen::Closed { id: *id, by_user: true }).is_err() {
                    return Ok(());
                }
            }
            (known, first) = (now, false);
            std::thread::sleep(Duration::from_secs(2));
        }
    }
}

/// What happens to the desktop's notifications.
#[derive(Debug, Clone, PartialEq)]
pub enum Seen {
    /// `call`: names this Notify call until [`Seen::Shown`] tells its id.
    /// `actions`: (key, label) as the app gave them. `resident`: it stays
    /// after one is pressed.
    Posted { call: u64, note: PcNotification, actions: Vec<(String, String)>, resident: bool },
    /// The server's id for that call.
    Shown { call: u64, id: u32 },
    /// Gone from the desktop. `by_user`: dismissed, not timed out.
    Closed { id: u32, by_user: bool },
}

/// What this desktop lets another program do with an app's notification.
/// Closing is in the standard; pressing its buttons isn't.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reach {
    pub close: bool,
    pub press: bool,
    pub reply: bool,
}

pub async fn reach() -> Reach {
    #[cfg(target_os = "linux")]
    return linux::reach().await;
    #[cfg(windows)]
    return Reach { close: win::allowed(), ..Reach::default() };
    #[cfg(not(any(target_os = "linux", windows)))]
    Reach::default()
}

/// Dismisses a notification.
pub async fn close(id: u32) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    return linux::close(id).await;
    #[cfg(windows)]
    return tokio::task::spawn_blocking(move || win::close(id)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string());
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = id;
        Err("not on this system".into())
    }
}

/// Presses the button `key` ("default": the notification itself) of the
/// notification `id`, which came with `actions` and `resident`.
pub async fn press(id: u32, key: &str, actions: &[(String, String)], resident: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    return linux::press(id, key, actions, resident).await;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (id, key, actions, resident);
        Err("not on this system".into())
    }
}

/// Sends `text` as its typed reply.
pub async fn reply(id: u32, text: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    return linux::reply(id, text).await;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (id, text);
        Err("not on this system".into())
    }
}

/// Notifications as they come and go. Ends if monitoring isn't possible.
pub fn watch() -> mpsc::Receiver<Seen> {
    let (tx, rx) = mpsc::channel(64);
    #[cfg(target_os = "linux")]
    tokio::spawn(linux::run(tx));
    #[cfg(windows)]
    std::thread::spawn(move || {
        if let Err(e) = win::run(&tx) {
            tracing::info!(%e, "Windows doesn't let Mira read its notifications");
        }
    });
    #[cfg(not(any(target_os = "linux", windows)))]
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

    const NAME: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";
    /// On the same object (docs/DESKTOP-API.md): `Invoke(u id, s key) -> b`
    /// and `Reply(u id, s text) -> b` do what a click or a typed reply does.
    const TESSERA: &str = "org.tessera.Notifications1";
    /// Plasma, on the same object: `InvokeAction(u id, s key)`.
    const KDE: &str = "org.kde.NotificationManager";
    const MAKO: &str = "fr.emersion.Mako";
    const MAKO_PATH: &str = "/fr/emersion/Mako";

    /// How a button can be pressed here. Only ways that name both the
    /// notification and the button count: dunst (a place in its queue) and
    /// swaync (the newest one) could press the wrong one.
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Way {
        No,
        /// GNOME without the extension: only the app itself may even close it.
        Nothing,
        Tessera,
        Kde,
        Mako,
        /// Mira's own GNOME extension.
        Gnome,
    }

    async fn way(c: &zbus::Connection) -> Option<Way> {
        let info = c.call_method(Some(NAME), PATH, Some(NAME), "GetServerInformation", &()).await.ok()?;
        let (server, ..): (String, String, String, String) = info.body().deserialize().ok()?;
        match server.to_ascii_lowercase().as_str() {
            "mako" => return Some(Way::Mako),
            "gnome-shell" => return Some(if crate::linux::gnome::can_press(c).await { Way::Gnome } else { Way::Nothing }),
            _ => {}
        }
        let xml = c.call_method(Some(NAME), PATH, Some("org.freedesktop.DBus.Introspectable"), "Introspect", &()).await.ok();
        let xml = xml.and_then(|m| m.body().deserialize::<String>().ok()).unwrap_or_default();
        let has = |i: &str| xml.contains(&format!("\"{i}\""));
        Some(if has(TESSERA) {
            Way::Tessera
        } else if has(KDE) {
            Way::Kde
        } else {
            Way::No
        })
    }

    pub async fn reach() -> Reach {
        let Ok(c) = zbus::Connection::session().await else { return Reach::default() };
        match way(&c).await {
            None => Reach::default(),
            Some(w) => Reach { close: w != Way::Nothing, press: !matches!(w, Way::No | Way::Nothing), reply: w == Way::Tessera },
        }
    }

    pub async fn close(id: u32) -> Result<(), String> {
        let c = zbus::Connection::session().await.map_err(|e| e.to_string())?;
        if way(&c).await == Some(Way::Gnome) {
            return crate::linux::gnome::dismiss(&c, id).await;
        }
        c.call_method(Some(NAME), PATH, Some(NAME), "CloseNotification", &(id,)).await.map_err(|e| e.to_string())?;
        Ok(())
    }

    async fn tessera(c: &zbus::Connection, method: &str, id: u32, text: &str) -> Result<(), String> {
        let m = c.call_method(Some(NAME), PATH, Some(TESSERA), method, &(id, text)).await.map_err(|e| e.to_string())?;
        match m.body().deserialize::<bool>() {
            Ok(true) => Ok(()),
            _ => Err("that notification is gone".into()),
        }
    }

    pub async fn press(id: u32, key: &str, actions: &[(String, String)], resident: bool) -> Result<(), String> {
        let c = zbus::Connection::session().await.map_err(|e| e.to_string())?;
        match way(&c).await {
            Some(Way::Tessera) => return tessera(&c, "Invoke", id, key).await,
            // Closes it by itself, as a click does.
            Some(Way::Gnome) => return crate::linux::gnome::press(&c, id, key, actions).await,
            Some(Way::Kde) => c.call_method(Some(NAME), PATH, Some(KDE), "InvokeAction", &(id, key)).await,
            Some(Way::Mako) => c.call_method(Some(NAME), MAKO_PATH, Some(MAKO), "InvokeAction", &(id, key)).await,
            _ => return Err("this desktop doesn't let other programs press its buttons".into()),
        }
        .map_err(|e| e.to_string())?;
        // These two only tell the app; a click there also closes it.
        if !resident {
            let _ = c.call_method(Some(NAME), PATH, Some(NAME), "CloseNotification", &(id,)).await;
        }
        Ok(())
    }

    pub async fn reply(id: u32, text: &str) -> Result<(), String> {
        let c = zbus::Connection::session().await.map_err(|e| e.to_string())?;
        match way(&c).await {
            Some(Way::Tessera) => tessera(&c, "Reply", id, text).await,
            _ => Err("this desktop doesn't take replies from other programs".into()),
        }
    }

    /// Calls whose id hasn't come yet: at most this many are remembered.
    const PENDING: usize = 64;

    pub async fn run(tx: mpsc::Sender<Seen>) {
        let conn = match zbus::connection::Builder::session() {
            Ok(b) => match b.build().await {
                Ok(c) => c,
                Err(e) => return debug!(%e, "notifications: no session bus"),
            },
            Err(e) => return debug!(%e, "notifications: no session bus"),
        };
        let rules = vec![
            "type='method_call',interface='org.freedesktop.Notifications',member='Notify'",
            // Its answers (the ids), and what closed.
            "type='method_return',sender='org.freedesktop.Notifications'",
            "type='signal',interface='org.freedesktop.Notifications',member='NotificationClosed'",
        ];
        let res = conn
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus.Monitoring"),
                "BecomeMonitor",
                &(rules, 0u32),
            )
            .await;
        if let Err(e) = res {
            return debug!(%e, "notifications: can't monitor the session bus");
        }
        info!("mirroring desktop notifications to phones");
        let mut stream = zbus::MessageStream::from(&conn);
        // Who asked with which serial, and the number we gave that call.
        let mut pending: std::collections::VecDeque<(String, u32, u64)> = Default::default();
        let mut next = 0u64;
        while let Some(Ok(msg)) = stream.next().await {
            let h = msg.header();
            match h.message_type() {
                zbus::message::Type::MethodReturn => {
                    let (Some(to), Some(serial)) = (h.destination(), h.reply_serial()) else { continue };
                    let Some(i) = pending.iter().position(|(who, s, _)| *s == serial.get() && who == to.as_str()) else { continue };
                    let Some((_, _, call)) = pending.remove(i) else { continue };
                    if let Ok(id) = msg.body().deserialize::<u32>()
                        && tx.send(Seen::Shown { call, id }).await.is_err()
                    {
                        return;
                    }
                    continue;
                }
                zbus::message::Type::Signal => {
                    if h.member().map(|m| m.as_str()) == Some("NotificationClosed")
                        && let Ok((id, reason)) = msg.body().deserialize::<(u32, u32)>()
                        && tx.send(Seen::Closed { id, by_user: reason == 2 }).await.is_err()
                    {
                        return;
                    }
                    continue;
                }
                _ => {}
            }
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
            let Ok((app, _, _, title, body, actions, hints, _)) = msg.body().deserialize::<Body>() else {
                continue;
            };
            // GNOME passes every call on to the Shell: that's the same one again.
            if hints.contains_key("x-shell-sender") {
                continue;
            }
            let resident = hints.get("resident").is_some_and(|v| matches!(**v, zbus::zvariant::Value::Bool(true)));
            let note = PcNotification {
                app,
                title,
                body: strip_markup(&body),
                time: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
            };
            next += 1;
            if let Some(who) = h.sender() {
                pending.push_back((who.to_string(), msg.primary_header().serial_num().get(), next));
                if pending.len() > PENDING {
                    pending.pop_front();
                }
            }
            let actions = actions.chunks_exact(2).map(|p| (p[0].clone(), p[1].clone())).collect();
            if tx.send(Seen::Posted { call: next, note, actions, resident }).await.is_err() {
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

    #[cfg(test)]
    mod tests {
        use super::*;

        /// A stand-in server: numbers from 41, one app's buttons.
        struct Server(mpsc::UnboundedSender<String>);
        #[zbus::interface(name = "org.freedesktop.Notifications")]
        impl Server {
            #[allow(clippy::too_many_arguments)]
            fn notify(&self, _a: &str, _r: u32, _i: &str, _s: &str, _b: &str, _x: Vec<String>, _h: HashMap<String, OwnedValue>, _t: i32) -> u32 {
                41
            }
            async fn close_notification(&self, id: u32, #[zbus(signal_emitter)] e: zbus::object_server::SignalEmitter<'_>) {
                let _ = self.0.send(format!("close {id}"));
                let _ = Self::notification_closed(&e, id, 2).await;
            }
            #[zbus(out_args("name", "vendor", "version", "spec_version"))]
            fn get_server_information(&self) -> (String, String, String, String) {
                ("stand-in".into(), "x".into(), "1".into(), "1.2".into())
            }
            #[zbus(signal)]
            async fn notification_closed(e: &zbus::object_server::SignalEmitter<'_>, id: u32, reason: u32) -> zbus::Result<()>;
        }
        struct Buttons(mpsc::UnboundedSender<String>);
        #[zbus::interface(name = "org.tessera.Notifications1")]
        impl Buttons {
            fn invoke(&self, id: u32, key: &str) -> bool {
                let _ = self.0.send(format!("invoke {id} {key}"));
                id == 41
            }
            fn reply(&self, id: u32, text: &str) -> bool {
                let _ = self.0.send(format!("reply {id} {text}"));
                id == 41
            }
        }

        /// Against a real desktop started on a bus of its own: an app's button
        /// is pressed, the app hears which, and the notification goes.
        #[tokio::test(flavor = "multi_thread")]
        #[ignore]
        async fn a_real_desktop() {
            assert!(std::env::var_os("MIRA_TEST_BUS").is_some(), "only on a throwaway bus");
            let app = zbus::Connection::session().await.unwrap();
            for _ in 0..80 {
                if reach().await.close {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
            // (a Shell still starting: its extension comes a moment later)
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            let r = reach().await;
            println!("desktop: {:?} {r:?}", way(&app).await);
            let (tx, mut rx) = mpsc::channel(64);
            tokio::spawn(run(tx));
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(NAME).unwrap().member("ActionInvoked").unwrap().build();
            let mut heard = zbus::MessageStream::for_match_rule(rule, &app, Some(16)).await.unwrap();
            let actions = ["default", "Open", "read", "Mark as read", "mute", "Mute"];
            let mut ids = Vec::new();
            for title in ["One", "Two", "Three"] {
                let hints: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
                app.call_method(Some(NAME), PATH, Some(NAME), "Notify", &("Chat", 0u32, "", title, "hi", actions.to_vec(), hints, 60_000i32)).await.unwrap();
                let Some(Seen::Posted { call, note, actions, resident }) = rx.recv().await else { panic!("not seen once") };
                assert_eq!((note.title.as_str(), resident), (title, false));
                let Some(Seen::Shown { call: c, id }) = rx.recv().await else { panic!("no id, or seen twice") };
                assert_eq!(c, call);
                ids.push((id, actions));
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            assert!(rx.try_recv().is_err(), "each is seen once");
            let gone = async |rx: &mut mpsc::Receiver<Seen>, want: u32| {
                loop {
                    match tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await.expect("it stays on the desktop") {
                        Some(Seen::Closed { id, .. }) if id == want => return,
                        Some(Seen::Closed { .. }) => {}
                        o => panic!("{o:?}"),
                    }
                }
            };
            if r.press {
                // The oldest first: not simply the newest one there.
                for (i, key) in [(0, "mute"), (2, "default")] {
                    let (id, actions) = &ids[i];
                    if way(&app).await == Some(Way::Gnome) {
                        assert!(press(*id, "delete", &[("delete".into(), "Delete".into())], false).await.is_err(), "another label there");
                    }
                    press(*id, key, actions, false).await.unwrap();
                    let m = tokio::time::timeout(std::time::Duration::from_secs(5), heard.next()).await.expect("the app heard nothing").unwrap().unwrap();
                    assert_eq!(m.body().deserialize::<(u32, String)>().unwrap(), (*id, key.to_string()));
                    gone(&mut rx, *id).await;
                    println!("pressed {key} on {id}: the app heard it, and it's gone");
                }
            }
            if r.reply {
                let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(NAME).unwrap().member("NotificationReplied").unwrap().build();
                let mut heard = zbus::MessageStream::for_match_rule(rule, &app, Some(16)).await.unwrap();
                let hints: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
                let m = app.call_method(Some(NAME), PATH, Some(NAME), "Notify", &("Chat", 0u32, "", "Four", "hi", vec!["inline-reply", "Reply"], hints, 60_000i32)).await.unwrap();
                let id: u32 = m.body().deserialize().unwrap();
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                reply(id, "on my way").await.unwrap();
                let m = tokio::time::timeout(std::time::Duration::from_secs(5), heard.next()).await.expect("the app heard no reply").unwrap().unwrap();
                assert_eq!(m.body().deserialize::<(u32, String)>().unwrap(), (id, "on my way".to_string()));
                while rx.recv().await.is_some_and(|s| !matches!(s, Seen::Closed { id: i, .. } if i == id)) {}
                println!("replied to {id}: the app heard it, and it's gone");
            }
            close(ids[1].0).await.unwrap();
            gone(&mut rx, ids[1].0).await;
            println!("dismissed {}", ids[1].0);
        }

        /// Needs a bus of its own, never the desktop's:
        /// `MIRA_TEST_BUS=1 dbus-run-session -- cargo test -p mira-platform notifications_on_a_bus -- --ignored`
        #[tokio::test(flavor = "multi_thread")]
        #[ignore]
        async fn notifications_on_a_bus() {
            assert!(std::env::var_os("MIRA_TEST_BUS").is_some(), "only on a throwaway bus");
            let (tx, mut did) = mpsc::unbounded_channel();
            let server = zbus::connection::Builder::session().unwrap().serve_at(PATH, Server(tx.clone())).unwrap().name(NAME).unwrap().build().await.unwrap();
            assert_eq!(reach().await, Reach { close: true, press: false, reply: false });
            assert!(press(41, "default", &[], false).await.is_err());
            server.object_server().at(PATH, Buttons(tx)).await.unwrap();
            assert_eq!(reach().await, Reach { close: true, press: true, reply: true });

            let (tx, mut rx) = mpsc::channel(16);
            tokio::spawn(run(tx));
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let app = zbus::Connection::session().await.unwrap();
            let hints: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
            app.call_method(Some(NAME), PATH, Some(NAME), "Notify", &("Chat", 0u32, "", "Alex", "<b>hi</b>", vec!["default", "Open", "inline-reply", "Reply"], hints, -1i32))
                .await
                .unwrap();
            let Some(Seen::Posted { call, note, actions, .. }) = rx.recv().await else { panic!() };
            assert_eq!((note.app.as_str(), note.title.as_str(), note.body.as_str()), ("Chat", "Alex", "hi"));
            assert_eq!(actions, [("default".into(), "Open".into()), ("inline-reply".to_string(), "Reply".to_string())]);
            assert_eq!(rx.recv().await, Some(Seen::Shown { call, id: 41 }));

            press(41, "default", &[], false).await.unwrap();
            reply(41, "on my way").await.unwrap();
            assert!(press(9, "default", &[], false).await.is_err(), "one that's gone");
            close(41).await.unwrap();
            assert_eq!(rx.recv().await, Some(Seen::Closed { id: 41, by_user: true }));
            for want in ["invoke 41 default", "reply 41 on my way", "invoke 9 default", "close 41"] {
                assert_eq!(did.recv().await.as_deref(), Some(want));
            }
        }
    }
}
