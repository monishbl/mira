//! Automations (G5): when a trigger fires, run the rule's actions in order.

use crate::config::{Rule, Trigger};
use crate::hub::{Hub, HubEvent};
use chrono::{Datelike, Local, Timelike};
use mira_proto::PcNotification;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};

/// What happened, in a form triggers can match.
#[derive(Debug, Clone)]
pub enum Happening {
    Focused(String),
    Unfocused(String),
    PhoneConnected,
    PhoneDisconnected,
    Minute { hh: u32, mm: u32, weekday: u8 },
    Webhook(String),
    Notification(PcNotification),
    Recording(bool),
    Streaming(bool),
    Mqtt(String, String),
}

fn has(hay: &str, needle: &str) -> bool {
    hay.to_lowercase().contains(&needle.trim().to_lowercase())
}

pub fn matches(t: &Trigger, h: &Happening) -> bool {
    match (t, h) {
        (Trigger::AppFocused { app }, Happening::Focused(a)) => {
            !app.trim().is_empty() && has(a, app)
        }
        (Trigger::AppUnfocused { app }, Happening::Unfocused(a)) => {
            !app.trim().is_empty() && has(a, app)
        }
        (Trigger::PhoneConnected, Happening::PhoneConnected) => true,
        (Trigger::PhoneDisconnected, Happening::PhoneDisconnected) => true,
        (Trigger::Time { at, days }, Happening::Minute { hh, mm, weekday }) => {
            let ok_day = days.is_empty() || days.contains(weekday);
            let parsed = at.split_once(':').and_then(|(h, m)| {
                Some((h.trim().parse::<u32>().ok()?, m.trim().parse::<u32>().ok()?))
            });
            ok_day && parsed == Some((*hh, *mm))
        }
        (Trigger::Webhook { name }, Happening::Webhook(n)) => name == n,
        (Trigger::Notification { app, contains }, Happening::Notification(n)) => {
            app.as_deref().is_none_or(|a| has(&n.app, a))
                && contains
                    .as_deref()
                    .is_none_or(|c| has(&format!("{} {}", n.title, n.body), c))
        }
        (Trigger::ObsRecording { on }, Happening::Recording(r)) => on == r,
        (Trigger::ObsStreaming { on }, Happening::Streaming(s)) => on == s,
        (Trigger::Mqtt { topic, payload }, Happening::Mqtt(t, p)) => {
            crate::feeds::mqtt::topic_matches(topic, t)
                && payload.as_deref().is_none_or(|want| want == p)
        }
        _ => false,
    }
}

fn fire(hub: &Arc<Hub>, h: &Happening) {
    let rules: Vec<Rule> = hub.config.borrow().rules.clone();
    for r in rules
        .into_iter()
        .filter(|r| r.enabled && matches(&r.trigger, h))
    {
        info!(rule = %r.name, "rule triggered");
        let hub = hub.clone();
        tokio::spawn(async move {
            for a in r.actions {
                if let Err(e) = hub.run(a).await {
                    warn!(rule = %r.name, "rule action failed: {e:#}");
                    break;
                }
            }
        });
    }
}

pub fn spawn(hub: Arc<Hub>) {
    tokio::spawn(async move {
        let mut events = hub.events.subscribe();
        let mut focus = hub.focus.clone();
        let mut last_app: Option<String> =
            focus.borrow_and_update().as_ref().map(|f| f.app.clone());
        let mut notes = hub.notify_tx.subscribe();
        let mut obs = hub.obs.state.subscribe();
        let (mut rec, mut live) = {
            let s = obs.borrow_and_update();
            (s.recording, s.streaming)
        };
        let mut last_minute = None;
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        loop {
            tokio::select! {
                Ok(e) = events.recv() => match e {
                    HubEvent::PhoneConnected(_) => fire(&hub, &Happening::PhoneConnected),
                    HubEvent::PhoneDisconnected(_) => fire(&hub, &Happening::PhoneDisconnected),
                    HubEvent::Hook(n) => fire(&hub, &Happening::Webhook(n)),
                    HubEvent::Mqtt(t, p) => fire(&hub, &Happening::Mqtt(t, p)),
                    HubEvent::ShowPage(_) => {}
                },
                Ok(()) = focus.changed() => {
                    let app = focus.borrow_and_update().as_ref().map(|f| f.app.clone());
                    if app != last_app {
                        if let Some(old) = last_app.take() {
                            fire(&hub, &Happening::Unfocused(old));
                        }
                        if let Some(new) = &app {
                            fire(&hub, &Happening::Focused(new.clone()));
                        }
                        last_app = app;
                    }
                }
                Ok(n) = notes.recv() => fire(&hub, &Happening::Notification(n)),
                Ok(()) = obs.changed() => {
                    let (r, s) = {
                        let s = obs.borrow_and_update();
                        (s.recording, s.streaming)
                    };
                    if r != rec { rec = r; fire(&hub, &Happening::Recording(r)); }
                    if s != live { live = s; fire(&hub, &Happening::Streaming(s)); }
                }
                _ = tick.tick() => {
                    let now = Local::now();
                    let key = (now.hour(), now.minute());
                    if last_minute != Some(key) {
                        let first = last_minute.is_none();
                        last_minute = Some(key);
                        if !first {
                            let weekday = now.weekday().number_from_monday() as u8;
                            fire(&hub, &Happening::Minute { hh: key.0, mm: key.1, weekday });
                        }
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_matching() {
        let t = Trigger::AppFocused { app: "OBS".into() };
        assert!(matches(
            &t,
            &Happening::Focused("com.obsproject.studio".into())
        ));
        assert!(!matches(&t, &Happening::Unfocused("obs".into())));
        let t = Trigger::Time {
            at: "09:30".into(),
            days: vec![1, 2, 3, 4, 5],
        };
        assert!(matches(
            &t,
            &Happening::Minute {
                hh: 9,
                mm: 30,
                weekday: 3
            }
        ));
        assert!(!matches(
            &t,
            &Happening::Minute {
                hh: 9,
                mm: 30,
                weekday: 6
            }
        ));
        let t = Trigger::Notification {
            app: Some("slack".into()),
            contains: Some("urgent".into()),
        };
        let n = |app: &str, body: &str| {
            Happening::Notification(PcNotification {
                app: app.into(),
                title: "x".into(),
                body: body.into(),
                time: 0,
            })
        };
        assert!(matches(&t, &n("Slack", "URGENT: prod down")));
        assert!(!matches(&t, &n("Slack", "lunch?")));
        assert!(matches(
            &Trigger::ObsRecording { on: true },
            &Happening::Recording(true)
        ));
    }
}
