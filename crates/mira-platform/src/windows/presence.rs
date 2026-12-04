//! See `crate::presence`. Best effort, polled every 5 s: input idle from
//! `GetLastInputInfo` (its tick only moves on input, so the time since it
//! last moved is the idle time, to within a poll), and the lock screen
//! (the input desktop is Winlogon's then, which a user process can't open).
//! Displays off and suspend aren't reported here (yet).

use crate::presence::Signals;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use windows::Win32::System::StationsAndDesktops::{CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_SWITCHDESKTOP, OpenInputDesktop};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

fn last_input_tick() -> Option<u32> {
    let mut i = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: a correctly sized struct on the stack.
    unsafe { GetLastInputInfo(&mut i) }.as_bool().then_some(i.dwTime)
}

fn locked() -> bool {
    // SAFETY: plain calls; the handle is closed right away.
    unsafe {
        match OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_SWITCHDESKTOP) {
            Ok(h) => {
                let _ = CloseDesktop(h);
                false
            }
            Err(_) => true,
        }
    }
}

pub fn watch(idle_secs: watch::Receiver<u32>) -> watch::Receiver<Signals> {
    let (tx, rx) = watch::channel(Signals::default());
    tokio::spawn(async move {
        let mut tick = last_input_tick();
        let mut since = Instant::now();
        loop {
            let now = last_input_tick();
            if now != tick {
                tick = now;
                since = Instant::now();
            }
            let secs = *idle_secs.borrow();
            let s = Signals {
                locked: tokio::task::spawn_blocking(locked).await.unwrap_or(false),
                idle: secs > 0 && since.elapsed() >= Duration::from_secs(secs as u64),
                ..Default::default()
            };
            tx.send_if_modified(|v| std::mem::replace(v, s) != s);
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
    rx
}
