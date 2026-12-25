//! The desktop's notifications for phones: the list, what a phone may do
//! with each one still showing (dismiss, press a button, reply), and doing
//! it. A phone's own notifications that the desktop shows are left out.

use mira_platform::notify::{self, Reach, Seen};
use mira_proto::{NotifButton, NotifControl, PcNotification};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// As many as the phone's list holds.
const HELD: usize = 20;
const MAX_BUTTONS: usize = 4;
const LABEL_MAX: usize = 40;
/// Longest reply (characters).
const REPLY_MAX: usize = 2000;
/// How long what the desktop allows is remembered.
const REACH_FOR: Duration = Duration::from_secs(30);
/// The button key desktops with typed replies use.
const REPLY_KEY: &str = "inline-reply";

/// A notification that is (as far as we know) still showing.
#[derive(Debug, Clone)]
struct Held {
    /// Our number: the server may use its own again.
    call: u64,
    /// The server's, once it answered.
    id: Option<u32>,
    note: PcNotification,
    actions: Vec<(String, String)>,
    /// Stays after a button is pressed.
    resident: bool,
}

#[derive(Default)]
struct List {
    held: VecDeque<Held>,
    reach: Reach,
}

impl List {
    fn posted(&mut self, call: u64, note: PcNotification, actions: Vec<(String, String)>, resident: bool) {
        self.held.push_back(Held { call, id: None, note, actions, resident });
        while self.held.len() > HELD {
            self.held.pop_front();
        }
    }

    fn shown(&mut self, call: u64, id: u32) {
        // A replaced notification keeps its id: only the new one is there.
        self.held.retain(|h| h.id != Some(id));
        if let Some(h) = self.held.iter_mut().find(|h| h.call == call) {
            h.id = Some(id);
        }
    }

    fn closed(&mut self, id: u32) {
        self.held.retain(|h| h.id != Some(id));
    }

    fn controls(&self) -> Vec<NotifControl> {
        if !self.reach.close {
            return Vec::new();
        }
        let r = self.reach;
        self.held
            .iter()
            .filter(|h| h.id.is_some())
            .map(|h| NotifControl {
                id: h.call,
                app: h.note.app.clone(),
                title: h.note.title.clone(),
                time: h.note.time,
                buttons: h
                    .actions
                    .iter()
                    .filter(|(k, _)| r.press && k != REPLY_KEY)
                    .take(MAX_BUTTONS)
                    .map(|(k, l)| NotifButton { key: k.clone(), label: label(k, l) })
                    .collect(),
                reply: r.reply && h.actions.iter().any(|(k, _)| k == REPLY_KEY),
            })
            .collect()
    }

    /// What `act` means for the notification `call`, if it's allowed now.
    fn resolve(&self, call: u64, act: &str, text: &str) -> Result<(u32, Act), &'static str> {
        const GONE: &str = "That notification is gone from the PC";
        let c = self.controls().into_iter().find(|c| c.id == call).ok_or(GONE)?;
        let id = self.held.iter().find(|h| h.call == call).and_then(|h| h.id).ok_or(GONE)?;
        let text = text.trim();
        match act {
            "dismiss" => Ok((id, Act::Close)),
            "reply" if !c.reply => Err("This one takes no reply from the phone"),
            "reply" if text.is_empty() => Err("Nothing to send"),
            "reply" if text.chars().count() > REPLY_MAX => Err("That reply is too long"),
            "reply" => Ok((id, Act::Reply(text.to_string()))),
            k if c.buttons.iter().any(|b| b.key == k) => Ok((id, Act::Press(k.to_string()))),
            _ => Err("That button isn't there any more"),
        }
    }
}

#[derive(Debug, PartialEq)]
enum Act {
    Close,
    Press(String),
    Reply(String),
}

fn label(key: &str, l: &str) -> String {
    let l: String = l.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(LABEL_MAX).collect();
    match (l.is_empty(), key) {
        (false, _) => l,
        (true, "default") => "Open".into(),
        (true, k) => k.chars().take(LABEL_MAX).collect(),
    }
}

pub struct Notifs {
    list: Mutex<List>,
    /// For phones ([`mira_proto::ServerMsg::NotifControls`]).
    pub controls: watch::Sender<Vec<NotifControl>>,
}

impl Default for Notifs {
    fn default() -> Self {
        Self { list: Mutex::default(), controls: watch::Sender::new(Vec::new()) }
    }
}

impl Notifs {
    fn change(&self, f: impl FnOnce(&mut List)) {
        let new = {
            let mut l = self.list.lock().unwrap();
            f(&mut l);
            l.controls()
        };
        self.controls.send_if_modified(|c| {
            let changed = *c != new;
            *c = new;
            changed
        });
    }

    /// A phone pressed something ([`mira_proto::ClientMsg::NotifAct`]).
    /// Err: words for its user.
    pub async fn act(&self, call: u64, act: &str, text: &str) -> Result<(), String> {
        let (id, what, actions, resident) = {
            let l = self.list.lock().unwrap();
            let (id, what) = l.resolve(call, act, text)?;
            let (a, r) = l.held.iter().find(|h| h.call == call).map(|h| (h.actions.clone(), h.resident)).unwrap_or_default();
            (id, what, a, r)
        };
        let r = match &what {
            Act::Close => notify::close(id).await,
            Act::Press(k) => notify::press(id, k, &actions, resident).await,
            Act::Reply(t) => notify::reply(id, t).await,
        };
        r.map_err(|e| {
            tracing::info!("notification from the phone: {e}");
            "The PC couldn't do that".to_string()
        })
    }
}

/// Follows the desktop's notifications and passes them to phones.
pub fn spawn(hub: Arc<crate::hub::Hub>) {
    tokio::spawn(async move {
        let mut rx = notify::watch();
        let mut asked: Option<Instant> = None;
        while let Some(s) = rx.recv().await {
            match s {
                Seen::Posted { call, note, actions, resident } => {
                    // Mira's own (phone battery) aren't news to the phone,
                    // nor are its own notifications shown here.
                    if hub.config.borrow().integrations.notifications == Some(false)
                        || note.app == notify::APP_NAME
                        || hub.continuity.is_phones(&note)
                    {
                        continue;
                    }
                    if asked.is_none_or(|t| t.elapsed() > REACH_FOR) {
                        let reach = notify::reach().await;
                        hub.notifs.change(|l| l.reach = reach);
                        asked = Some(Instant::now());
                    }
                    {
                        let mut q = hub.notifications.lock().unwrap();
                        q.push_back(note.clone());
                        while q.len() > HELD {
                            q.pop_front();
                        }
                    }
                    hub.notifs.change(|l| l.posted(call, note.clone(), actions, resident));
                    if crate::everyday::messages::is_chat(&note.app) {
                        crate::everyday::refresh("day:messages");
                    }
                    let _ = hub.notify_tx.send(note);
                }
                Seen::Shown { call, id } => {
                    hub.notifs.change(|l| l.shown(call, id));
                    crate::everyday::refresh("day:messages");
                }
                Seen::Closed { id, .. } => hub.notifs.change(|l| l.closed(id)),
            }
        }
        // Nobody follows them now: nothing can be promised.
        hub.notifs.change(|l| l.held.clear());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(title: &str) -> PcNotification {
        PcNotification { app: "Chat".into(), title: title.into(), body: "hi".into(), time: 7 }
    }
    fn acts() -> Vec<(String, String)> {
        [("default", ""), ("mark-read", "Mark  as read"), (REPLY_KEY, "Reply")].map(|(k, l)| (k.into(), l.into())).to_vec()
    }
    const ALL: Reach = Reach { close: true, press: true, reply: true };

    #[test]
    fn buttons_only_where_the_desktop_lets_them_be_pressed() {
        let mut l = List { reach: ALL, ..Default::default() };
        l.posted(1, note("Alex"), acts(), false);
        assert!(l.controls().is_empty(), "no id yet: nothing can be done with it");
        l.shown(1, 41);
        let c = l.controls();
        assert_eq!((c[0].id, c[0].title.as_str(), c[0].time, c[0].reply), (1, "Alex", 7, true));
        assert_eq!(c[0].buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(), ["Open", "Mark as read"]);
        assert_eq!(l.resolve(1, "dismiss", ""), Ok((41, Act::Close)));
        assert_eq!(l.resolve(1, "mark-read", ""), Ok((41, Act::Press("mark-read".into()))));
        assert_eq!(l.resolve(1, "reply", " on my way "), Ok((41, Act::Reply("on my way".into()))));
        assert!(l.resolve(1, "reply", " ").is_err());
        assert!(l.resolve(1, "delete-everything", "").is_err(), "not one of its buttons");
        assert!(l.resolve(2, "dismiss", "").is_err());

        // A desktop with the standard only: dismissing.
        l.reach = Reach { close: true, ..Default::default() };
        let c = l.controls();
        assert!(c[0].buttons.is_empty() && !c[0].reply);
        assert!(l.resolve(1, "mark-read", "").is_err() && l.resolve(1, "reply", "x").is_err());
        assert!(l.resolve(1, "dismiss", "").is_ok());
        l.reach = Reach::default();
        assert!(l.controls().is_empty());
    }

    #[test]
    fn replaced_and_closed_ones_go() {
        let mut l = List { reach: ALL, ..Default::default() };
        l.posted(1, note("1 new message"), acts(), false);
        l.shown(1, 41);
        l.posted(2, note("2 new messages"), acts(), false);
        l.shown(2, 41);
        assert_eq!(l.controls().iter().map(|c| c.id).collect::<Vec<_>>(), [2]);
        l.closed(41);
        assert!(l.controls().is_empty());
        for n in 0..50u64 {
            l.posted(n, note("x"), vec![], false);
            l.shown(n, n as u32);
        }
        assert_eq!(l.controls().len(), HELD);
    }
}
