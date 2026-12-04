//! See `crate::presence`. All in-process, no helper processes:
//! - input idle: `CGEventSourceSecondsSinceLastEventType` (HID idle time);
//! - lock: the session dictionary's `CGSSessionScreenIsLocked`;
//! - displays off: every active display reports `CGDisplayIsAsleep`;
//! - sleep: IOKit's system power notifications. Before a sleep the watcher
//!   holds it back about a second (it answers `IOAllowPowerChange` late),
//!   so phones hear about it before the network goes.
//!
//! Lock, idle and displays are read every 2 s (each read is microseconds).

use crate::presence::Signals;
use core_foundation::dictionary::CFDictionaryRef;
use core_foundation::runloop::{CFRunLoopAddSource, CFRunLoopGetCurrent, CFRunLoopRun, CFRunLoopSourceRef, kCFRunLoopDefaultMode};
use core_graphics::display::CGDisplay;
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::{Notify, watch};

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
    fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
}

type IoObject = u32;
type IoConnect = u32;
type PortRef = *mut c_void;
type InterestCallback = extern "C" fn(refcon: *mut c_void, service: IoObject, msg: u32, arg: *mut c_void);

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IORegisterForSystemPower(refcon: *mut c_void, port: *mut PortRef, cb: InterestCallback, notifier: *mut IoObject) -> IoConnect;
    fn IONotificationPortGetRunLoopSource(port: PortRef) -> CFRunLoopSourceRef;
    fn IOAllowPowerChange(kernel_port: IoConnect, notification_id: isize) -> i32;
}

const MSG_CAN_SLEEP: u32 = 0xE000_0270;
const MSG_WILL_SLEEP: u32 = 0xE000_0280;
const MSG_WILL_POWER_ON: u32 = 0xE000_0320;
const MSG_HAS_POWERED_ON: u32 = 0xE000_0300;

/// Seconds since the last keyboard, mouse or trackpad input.
pub fn idle_seconds() -> f64 {
    // kCGEventSourceStateCombinedSessionState = 0, kCGAnyInputEventType = ~0.
    // SAFETY: a plain query.
    unsafe { CGEventSourceSecondsSinceLastEventType(0, u32::MAX) }
}

pub fn locked() -> bool {
    // SAFETY: an owned dictionary (or null outside a GUI session).
    let raw = unsafe { CGSessionCopyCurrentDictionary() };
    if raw.is_null() {
        return false;
    }
    // SAFETY: non-null, owned, string keys.
    let d = unsafe { super::cf::dict_create_rule(raw) };
    super::cf::boolean(&d, "CGSSessionScreenIsLocked").unwrap_or(false)
}

fn displays_off() -> bool {
    let ids = CGDisplay::active_displays().unwrap_or_default();
    !ids.is_empty() && ids.into_iter().all(|id| CGDisplay::new(id).is_asleep())
}

static SLEEPING: AtomicBool = AtomicBool::new(false);
static ROOT_PORT: AtomicU32 = AtomicU32::new(0);

fn kick() -> &'static Notify {
    static N: OnceLock<Notify> = OnceLock::new();
    N.get_or_init(Notify::new)
}

pub fn recheck() {
    kick().notify_one();
}

extern "C" fn on_power(_: *mut c_void, _: IoObject, msg: u32, arg: *mut c_void) {
    let port = ROOT_PORT.load(Ordering::Relaxed);
    match msg {
        // SAFETY: `arg` is the notification id IOKit gave us.
        MSG_CAN_SLEEP => unsafe {
            IOAllowPowerChange(port, arg as isize);
        },
        MSG_WILL_SLEEP => {
            SLEEPING.store(true, Ordering::Relaxed);
            kick().notify_one();
            // Long enough for phones to hear it; IOKit waits up to 30 s.
            std::thread::sleep(Duration::from_millis(1000));
            // SAFETY: as above.
            unsafe { IOAllowPowerChange(port, arg as isize) };
        }
        MSG_WILL_POWER_ON | MSG_HAS_POWERED_ON => {
            SLEEPING.store(false, Ordering::Relaxed);
            kick().notify_one();
        }
        _ => {}
    }
}

fn power_thread() {
    let _ = std::thread::Builder::new().name("mira-power-events".into()).spawn(|| {
        let mut port: PortRef = std::ptr::null_mut();
        let mut notifier: IoObject = 0;
        // SAFETY: out-pointers to locals; the callback is a static fn.
        let root = unsafe { IORegisterForSystemPower(std::ptr::null_mut(), &mut port, on_power, &mut notifier) };
        if root == 0 || port.is_null() {
            return;
        }
        ROOT_PORT.store(root, Ordering::Relaxed);
        // SAFETY: the port's run-loop source, added to this thread's loop,
        // which then runs for the life of the daemon.
        unsafe {
            CFRunLoopAddSource(CFRunLoopGetCurrent(), IONotificationPortGetRunLoopSource(port), kCFRunLoopDefaultMode);
            CFRunLoopRun();
        }
    });
}

pub fn watch(idle_secs: watch::Receiver<u32>) -> watch::Receiver<Signals> {
    let (tx, rx) = watch::channel(Signals::default());
    power_thread();
    tokio::spawn(async move {
        while !tx.is_closed() {
            let secs = *idle_secs.borrow();
            let s = tokio::task::spawn_blocking(move || Signals {
                locked: locked(),
                display_off: displays_off(),
                sleeping: SLEEPING.load(Ordering::Relaxed),
                idle: secs > 0 && idle_seconds() >= secs as f64,
            })
            .await
            .unwrap_or_default();
            tx.send_if_modified(|v| std::mem::replace(v, s) != s);
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                _ = kick().notified() => {}
            }
        }
    });
    rx
}
