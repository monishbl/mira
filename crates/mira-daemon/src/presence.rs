//! "Sleep with the PC": is anyone at it? The platform reports locks,
//! displays, suspend and input idle; this boils them down to one
//! [PcPresence] every phone gets (on connect and on each change). The
//! phone decides what to do with it (its own setting, its own grace for a
//! link that's gone). Read-only: nothing here locks or blanks the PC.

use crate::hub::Hub;
use mira_platform::presence::Signals;
use mira_proto::PcPresence;
use std::sync::Arc;
use tokio::sync::watch;
use tracing::info;

/// The one state phones get. Suspend wins (the link is about to go), then
/// the lock, dark displays, and idle input; otherwise someone is there.
pub fn presence_of(s: Signals) -> PcPresence {
    if s.sleeping {
        PcPresence::Sleeping
    } else if s.locked {
        PcPresence::Locked
    } else if s.display_off {
        PcPresence::DisplayOff
    } else if s.idle {
        PcPresence::Idle
    } else {
        PcPresence::Active
    }
}

pub fn spawn(hub: Arc<Hub>) {
    let mut cfg = hub.config.subscribe();
    let secs = cfg.borrow_and_update().integrations.phone_sleep_idle_secs();
    let (secs_tx, secs_rx) = watch::channel(secs);
    let mut signals = mira_platform::presence::watch(secs_rx);
    tokio::spawn(async move {
        loop {
            let now = presence_of(*signals.borrow_and_update());
            if hub.presence.send_if_modified(|p| std::mem::replace(p, now) != now) {
                info!(?now, "PC presence");
            }
            tokio::select! {
                r = signals.changed() => if r.is_err() { break },
                r = cfg.changed() => {
                    if r.is_err() { break }
                    let s = cfg.borrow_and_update().integrations.phone_sleep_idle_secs();
                    secs_tx.send_if_modified(|v| std::mem::replace(v, s) != s);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_state_from_many() {
        let s = |locked, display_off, sleeping, idle| Signals { locked, display_off, sleeping, idle };
        assert_eq!(presence_of(Signals::default()), PcPresence::Active);
        assert_eq!(presence_of(s(false, false, false, true)), PcPresence::Idle);
        assert_eq!(presence_of(s(false, true, false, true)), PcPresence::DisplayOff);
        assert_eq!(presence_of(s(true, true, false, true)), PcPresence::Locked);
        // Going to sleep beats everything: phones must hear it first.
        assert_eq!(presence_of(s(true, true, true, true)), PcPresence::Sleeping);
        assert_eq!(presence_of(s(false, false, true, false)), PcPresence::Sleeping);
    }

    #[test]
    fn idle_minutes_from_config() {
        let mut i = crate::config::Integrations::default();
        assert_eq!(i.phone_sleep_idle_secs(), 600); // default 10 min
        i.phone_sleep_idle_min = Some(0);
        assert_eq!(i.phone_sleep_idle_secs(), 0); // idle off
        i.phone_sleep_idle_min = Some(3);
        assert_eq!(i.phone_sleep_idle_secs(), 180);
        i.phone_sleep_idle_min = Some(u32::MAX);
        assert_eq!(i.phone_sleep_idle_secs(), 24 * 3600); // capped
        let j: crate::config::Integrations = serde_json::from_str(r#"{"phone_sleep_idle_min":5}"#).unwrap();
        assert_eq!(j.phone_sleep_idle_secs(), 300);
    }
}
