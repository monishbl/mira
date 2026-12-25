//! See `crate::presence`. Only reads: nothing here locks, blanks the
//! displays or suspends.
//!
//! - logind (system bus): the session's `LockedHint` (GNOME, KDE and
//!   lockers that call `SetLockedHint`), and `PrepareForSleep`, with a
//!   short "delay" inhibitor so phones hear "sleeping" before the network
//!   goes down.
//! - The session's ScreenSaver `ActiveChanged` (KDE, GNOME).
//! - A screen locker process (hyprlock, swaylock…): ext-session-lock has
//!   no way for another client to ask whether the session is locked.
//! - Hyprland does say (`j/locked`), and then only its answer counts: a
//!   desktop shell's own lock screen sets none of the above, and a
//!   `LockedHint` can stay on long after the unlock.
//! - Displays: Hyprland's `dpmsStatus`, else the DRM connectors' `dpms`.
//! - Input idle: the compositor's `ext-idle-notify-v1` (v2's input-only
//!   notification where offered, so a video's idle inhibitor doesn't count
//!   as someone at the PC); else logind's `IdleHint`.
//!
//! Lockers and displays are polled (every 5 s) only while there's a reason
//! to: 30 s without input, or already locked / off, or no idle events.

use crate::presence::Signals;
use futures::StreamExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{Notify, watch};
use tracing::{debug, info};
use zbus::zvariant::{OwnedFd, OwnedObjectPath, OwnedValue};
use zbus::{Connection, MatchRule, MessageStream};

/// Without input this long, displays and lockers are worth polling.
const SHORT_IDLE_MS: u32 = 30_000;
/// How often they're polled then.
const POLL: Duration = Duration::from_secs(5);
/// …and while someone is back at the keyboard but a locker or dark
/// displays are still there (they go in a moment).
const POLL_BACK: Duration = Duration::from_secs(1);
/// How long a suspend waits for phones to hear about it.
const SLEEP_GRACE: Duration = Duration::from_millis(1000);

/// Everything the watchers report, before it's boiled down to [Signals].
#[derive(Default, Clone, Copy, Debug, PartialEq)]
struct Raw {
    /// logind's LockedHint.
    lock_hint: bool,
    /// The session's ScreenSaver is active (KDE, GNOME: their lock).
    saver: bool,
    /// A screen locker process runs.
    locker: bool,
    /// The compositor's own answer, where it has one: it beats the rest.
    compositor: Option<bool>,
    display_off: bool,
    sleeping: bool,
    /// The compositor says no input for the asked-for time.
    idle: bool,
    /// No idle events from the compositor: logind's IdleHint, held long enough.
    idle_hint: bool,
    /// No input for [SHORT_IDLE_MS].
    short_idle: bool,
}

impl Raw {
    fn locked(&self) -> bool {
        self.compositor.unwrap_or(self.lock_hint || self.saver || self.locker)
    }

    fn signals(&self) -> Signals {
        Signals {
            locked: self.locked(),
            display_off: self.display_off,
            sleeping: self.sleeping,
            idle: self.idle || self.idle_hint,
        }
    }

    /// Displays and lockers can change without an event: poll them.
    fn worth_polling(&self) -> bool {
        self.short_idle || self.display_off || self.locked()
    }
}

struct Shared {
    raw: Mutex<Raw>,
    tx: watch::Sender<Signals>,
    /// Poll now (idle started, the config changed, Mira locked the PC…).
    kick: Notify,
    /// The compositor sends idle events (else logind's IdleHint is used).
    idle_events: AtomicBool,
    idle_secs: AtomicU32,
}

impl Shared {
    fn update(&self, f: impl FnOnce(&mut Raw)) {
        let s = {
            let mut r = self.raw.lock().unwrap();
            f(&mut r);
            r.signals()
        };
        self.tx.send_if_modified(|v| std::mem::replace(v, s) != s);
    }

    fn raw(&self) -> Raw {
        *self.raw.lock().unwrap()
    }
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

pub fn recheck() {
    if let Some(sh) = SHARED.get() {
        sh.kick.notify_one();
    }
}

pub fn watch(mut idle_secs: watch::Receiver<u32>) -> watch::Receiver<Signals> {
    let (tx, rx) = watch::channel(Signals::default());
    let sh = Arc::new(Shared {
        raw: Mutex::new(Raw::default()),
        tx,
        kick: Notify::new(),
        idle_events: AtomicBool::new(false),
        idle_secs: AtomicU32::new(*idle_secs.borrow_and_update()),
    });
    let _ = SHARED.set(sh.clone());
    {
        let sh = sh.clone();
        tokio::spawn(async move {
            while idle_secs.changed().await.is_ok() {
                sh.idle_secs.store(*idle_secs.borrow_and_update(), Ordering::Relaxed);
                sh.kick.notify_one();
            }
        });
    }
    tokio::spawn(logind(sh.clone()));
    tokio::spawn(screensaver(sh.clone()));
    tokio::spawn(poll(sh.clone()));
    idle::spawn(sh);
    rx
}

// ---- logind ---------------------------------------------------------------------

const LOGIND: &str = "org.freedesktop.login1";

/// A logind property (read fresh, never cached).
async fn prop<T: TryFrom<OwnedValue>>(c: &Connection, path: &str, iface: &str, name: &str) -> Option<T> {
    let reply = c
        .call_method(Some(LOGIND), path, Some("org.freedesktop.DBus.Properties"), "Get", &(iface, name))
        .await
        .ok()?;
    let v: OwnedValue = reply.body().deserialize().ok()?;
    T::try_from(v).ok()
}

/// The user's graphical session. mirad usually runs as a user service,
/// outside any session, where "session/auto" may not resolve: the user's
/// `Display` session is the one on screen.
async fn session_path(c: &Connection) -> String {
    let display: Option<(String, OwnedObjectPath)> =
        prop(c, "/org/freedesktop/login1/user/self", "org.freedesktop.login1.User", "Display").await;
    match display {
        Some((_, p)) if p.as_str() != "/" => p.to_string(),
        _ => "/org/freedesktop/login1/session/auto".into(),
    }
}

async fn locked_hint(c: &Connection, session: &str) -> bool {
    prop(c, session, "org.freedesktop.login1.Session", "LockedHint").await.unwrap_or(false)
}

/// Holds suspend back (up to logind's InhibitDelayMaxSec) while it lives.
async fn delay_sleep(c: &Connection) -> Option<OwnedFd> {
    let reply = c
        .call_method(
            Some(LOGIND),
            "/org/freedesktop/login1",
            Some("org.freedesktop.login1.Manager"),
            "Inhibit",
            &("sleep", "Mira", "Telling phones the PC is going to sleep", "delay"),
        )
        .await
        .map_err(|e| debug!(%e, "presence: sleep delay"))
        .ok()?;
    reply.body().deserialize().ok()
}

async fn logind(sh: Arc<Shared>) {
    let Ok(c) = Connection::system().await else {
        debug!("presence: no system bus");
        return;
    };
    let session = session_path(&c).await;
    debug!(session, "presence: logind session");
    let rules = (|| {
        let props = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.DBus.Properties")?
            .member("PropertiesChanged")?
            .path(session.clone())?
            .build();
        let sleep = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(LOGIND)?
            .interface("org.freedesktop.login1.Manager")?
            .member("PrepareForSleep")?
            .build();
        zbus::Result::Ok((props, sleep))
    })();
    let Ok((props_rule, sleep_rule)) = rules else { return };
    let (Ok(mut props), Ok(mut sleeps)) = (
        MessageStream::for_match_rule(props_rule, &c, Some(16)).await,
        MessageStream::for_match_rule(sleep_rule, &c, Some(4)).await,
    ) else {
        debug!("presence: logind signals unavailable");
        return;
    };
    let l = locked_hint(&c, &session).await;
    // Asked first, so a stale hint never shows as a lock at startup.
    let compositor = tokio::task::spawn_blocking(compositor_locked).await.unwrap_or_default();
    sh.update(|r| {
        r.lock_hint = l;
        r.compositor = compositor;
    });
    let mut delay = delay_sleep(&c).await;
    loop {
        tokio::select! {
            m = props.next() => {
                if m.is_none() { break }
                let l = locked_hint(&c, &session).await;
                sh.update(|r| r.lock_hint = l);
                sh.kick.notify_one();
            }
            m = sleeps.next() => {
                let Some(Ok(m)) = m else { break };
                let going: bool = m.body().deserialize().unwrap_or(false);
                if going {
                    info!("PC is going to sleep");
                    sh.update(|r| r.sleeping = true);
                    // Phones hear it, then the suspend goes on.
                    tokio::time::sleep(SLEEP_GRACE).await;
                    delay = None;
                } else {
                    info!("PC woke up");
                    sh.update(|r| r.sleeping = false);
                    delay = delay_sleep(&c).await;
                    sh.kick.notify_one();
                }
            }
        }
    }
    drop(delay);
    debug!("presence: logind stream ended");
}

/// logind's IdleHint, for compositors without idle events: idle once the
/// hint has been on for `secs`.
async fn idle_hint(c: &Connection, session: &str, secs: u32) -> bool {
    if secs == 0 {
        return false;
    }
    let iface = "org.freedesktop.login1.Session";
    if prop::<bool>(c, session, iface, "IdleHint").await != Some(true) {
        return false;
    }
    let Some(since) = prop::<u64>(c, session, iface, "IdleSinceHintMonotonic").await else { return false };
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a plain clock read into a local.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    let now = ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1000;
    now.saturating_sub(since) >= secs as u64 * 1_000_000
}

// ---- ScreenSaver ---------------------------------------------------------------

/// Screensaver D-Bus APIs (bus name = interface) and their paths; each
/// sends `ActiveChanged(bool)` when the lock comes and goes.
const SAVERS: &[(&str, &str)] = &[
    ("org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver"),
    ("org.gnome.ScreenSaver", "/org/gnome/ScreenSaver"),
    ("org.cinnamon.ScreenSaver", "/org/cinnamon/ScreenSaver"),
    ("org.mate.ScreenSaver", "/org/mate/ScreenSaver"),
    ("org.xfce.ScreenSaver", "/org/xfce/ScreenSaver"),
];

async fn screensaver(sh: Arc<Shared>) {
    let Ok(c) = Connection::session().await else { return };
    let rule = MatchRule::builder().msg_type(zbus::message::Type::Signal).member("ActiveChanged").map(|b| b.build());
    let Ok(rule) = rule else { return };
    let Ok(mut s) = MessageStream::for_match_rule(rule, &c, Some(8)).await else { return };
    // Whichever the desktop runs: the freedesktop one (KDE, XFCE…) or its
    // own (GNOME, Cinnamon, MATE).
    let mut now = false;
    for (name, path) in SAVERS {
        let active = c.call_method(Some(*name), *path, Some(*name), "GetActive", &()).await.ok().and_then(|r| r.body().deserialize::<bool>().ok());
        if let Some(a) = active {
            now = a;
            break;
        }
    }
    sh.update(|r| r.saver = now);
    while let Some(Ok(m)) = s.next().await {
        let h = m.header();
        let ours = h.interface().is_some_and(|i| SAVERS.iter().any(|(n, _)| *n == i.as_str()));
        if !ours {
            continue;
        }
        if let Ok(on) = m.body().deserialize::<bool>() {
            debug!(on, "presence: screensaver");
            sh.update(|r| r.saver = on);
            sh.kick.notify_one();
        }
    }
}

// ---- polled: displays, lockers ---------------------------------------------------

/// Screen lockers that run as their own process (`/proc/*/comm`).
const LOCKERS: &[&str] = &["hyprlock", "swaylock", "gtklock", "waylock", "i3lock", "slock", "xsecurelock", "kscreenlocker_g"];

fn locker_running() -> bool {
    let Ok(rd) = std::fs::read_dir("/proc") else { return false };
    rd.flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())))
        .any(|e| std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| LOCKERS.contains(&c.trim())))
}

/// Whether the session is locked, from Hyprland's `j/locked`. None where
/// it doesn't say (another desktop, an older Hyprland).
pub(crate) fn hypr_locked(json: &str) -> Option<bool> {
    serde_json::from_str::<serde_json::Value>(json).ok()?["locked"].as_bool()
}

fn compositor_locked() -> Option<bool> {
    crate::linux::focus::hypr_dir()?;
    hypr_locked(&crate::linux::focus::hypr_request("j/locked")?)
}

/// All displays off, from Hyprland (`j/monitors`, enabled ones only).
pub(crate) fn hypr_all_off(json: &str) -> Option<bool> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let mons: Vec<_> = v.as_array()?.iter().filter(|m| m["disabled"].as_bool() != Some(true)).collect();
    if mons.is_empty() {
        return None;
    }
    Some(mons.iter().all(|m| m["dpmsStatus"].as_bool() == Some(false)))
}

/// All displays off, from the DRM connectors that are plugged in and on
/// (`/sys/class/drm/card*-*/{status,enabled,dpms}`).
pub(crate) fn sysfs_all_off(root: &Path) -> Option<bool> {
    let read = |p: &Path, f: &str| std::fs::read_to_string(p.join(f)).map(|s| s.trim().to_string()).unwrap_or_default();
    let mut any = false;
    for e in std::fs::read_dir(root).ok()?.flatten() {
        let name = e.file_name();
        let Some(n) = name.to_str() else { continue };
        if !n.starts_with("card") || !n.contains('-') {
            continue;
        }
        let p = e.path();
        if read(&p, "status") != "connected" || read(&p, "enabled") != "enabled" {
            continue;
        }
        any = true;
        if read(&p, "dpms") != "Off" {
            return Some(false);
        }
    }
    any.then_some(true)
}

/// Displays off, from the desktop when it says (Hyprland, Sway, X11's
/// DPMS), else from the DRM connectors. GNOME's comes from Mutter (async,
/// in [poll]).
fn displays_off() -> bool {
    use crate::desktop::Compositor;
    let c = super::session::compositor();
    if crate::linux::focus::hypr_dir().is_some()
        && let Some(off) = crate::linux::focus::hypr_request("j/monitors").and_then(|j| hypr_all_off(&j))
    {
        return off;
    }
    let from_desktop = match c {
        Compositor::Sway => super::sway::displays_off(),
        Compositor::I3 | Compositor::X11 if crate::desktop::which("xset") => super::x11::displays_off(),
        _ => None,
    };
    from_desktop.or_else(|| sysfs_all_off(Path::new("/sys/class/drm"))).unwrap_or(false)
}

/// Input idle without the compositor's idle events: milliseconds since
/// the last input from Mutter (GNOME) or the XScreenSaver extension
/// (`xprintidle`, X11). None where neither answers.
async fn idle_ms(session: &mut Option<Connection>) -> Option<u64> {
    use crate::desktop::Compositor;
    match super::session::compositor() {
        Compositor::Gnome => {
            if session.is_none() {
                *session = Connection::session().await.ok();
            }
            super::gnome::idle_ms(session.as_ref()?).await
        }
        Compositor::X11 | Compositor::I3 if crate::desktop::which("xprintidle") => tokio::task::spawn_blocking(super::x11::idle_ms).await.ok().flatten(),
        _ => None,
    }
}

/// (idle, short idle) from an idle time and the asked-for seconds.
pub(crate) fn idle_from_ms(ms: u64, secs: u32) -> (bool, bool) {
    (secs > 0 && ms >= secs as u64 * 1000, ms >= SHORT_IDLE_MS as u64)
}

async fn poll(sh: Arc<Shared>) {
    let mut sys: Option<(Connection, String)> = None;
    let mut session: Option<Connection> = None;
    let gnome = super::session::compositor() == crate::desktop::Compositor::Gnome;
    loop {
        let (mut off, compositor, locker) = tokio::task::spawn_blocking(|| {
            let c = compositor_locked();
            // Looking through /proc is only for where the compositor can't say.
            (displays_off(), c, c.is_none() && locker_running())
        })
        .await
        .unwrap_or_default();
        if gnome {
            if session.is_none() {
                session = Connection::session().await.ok();
            }
            if let Some(c) = &session
                && let Some(o) = super::gnome::power_save_mode(c).await.and_then(super::gnome::displays_off_from)
            {
                off = o;
            }
        }
        let secs = sh.idle_secs.load(Ordering::Relaxed);
        let mut short = None;
        let hint = if sh.idle_events.load(Ordering::Relaxed) {
            false
        } else if let Some(ms) = idle_ms(&mut session).await {
            let (idle, s) = idle_from_ms(ms, secs);
            short = Some(s);
            idle
        } else {
            if sys.is_none()
                && let Ok(c) = Connection::system().await
            {
                let s = session_path(&c).await;
                sys = Some((c, s));
            }
            match &sys {
                Some((c, s)) => idle_hint(c, s, secs).await,
                None => false,
            }
        };
        sh.update(|r| {
            r.display_off = off;
            r.locker = locker;
            r.compositor = compositor;
            r.idle_hint = hint;
            if let Some(s) = short {
                r.short_idle = s;
            }
        });
        let raw = sh.raw();
        let busy = raw.worth_polling() || !sh.idle_events.load(Ordering::Relaxed);
        // Input again while a locker or dark displays remain: the user is
        // back, and they're about to go; look again soon.
        let every = if !raw.short_idle && (raw.locker || raw.compositor == Some(true) || raw.display_off) { POLL_BACK } else { POLL };
        tokio::select! {
            _ = tokio::time::sleep(every), if busy => {}
            _ = sh.kick.notified() => {}
        }
    }
}

// ---- input idle (Wayland) --------------------------------------------------------

mod idle {
    use super::{SHORT_IDLE_MS, Shared};
    use std::os::fd::AsRawFd;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::time::Duration;
    use tracing::{debug, info};
    use wayland_client::protocol::{wl_registry, wl_seat};
    use wayland_client::{Connection, Dispatch, QueueHandle};
    use wayland_protocols::ext::idle_notify::v1::client::{
        ext_idle_notification_v1::{self, ExtIdleNotificationV1},
        ext_idle_notifier_v1::ExtIdleNotifierV1,
    };

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Which {
        /// The configured idle time.
        Long,
        /// [SHORT_IDLE_MS]: start polling displays and lockers.
        Short,
    }

    #[derive(Default)]
    struct St {
        seat: Option<wl_seat::WlSeat>,
        notifier: Option<(ExtIdleNotifierV1, u32)>,
        events: Vec<(Which, bool)>,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for St {
        fn event(
            st: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global { name, interface, version } = event {
                match interface.as_str() {
                    "wl_seat" if st.seat.is_none() => st.seat = Some(registry.bind(name, version.min(7), qh, ())),
                    "ext_idle_notifier_v1" => {
                        let v = version.min(2);
                        st.notifier = Some((registry.bind(name, v, qh, ()), v));
                    }
                    _ => {}
                }
            }
        }
    }

    impl Dispatch<ExtIdleNotificationV1, Which> for St {
        fn event(
            st: &mut Self,
            _: &ExtIdleNotificationV1,
            event: ext_idle_notification_v1::Event,
            which: &Which,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                ext_idle_notification_v1::Event::Idled => st.events.push((*which, true)),
                ext_idle_notification_v1::Event::Resumed => st.events.push((*which, false)),
                _ => {}
            }
        }
    }

    impl Dispatch<wl_seat::WlSeat, ()> for St {
        fn event(_: &mut Self, _: &wl_seat::WlSeat, _: wl_seat::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
    }

    impl Dispatch<ExtIdleNotifierV1, ()> for St {
        fn event(
            _: &mut Self,
            _: &ExtIdleNotifierV1,
            _: <ExtIdleNotifierV1 as wayland_client::Proxy>::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    pub(super) fn spawn(sh: Arc<Shared>) {
        let _ = std::thread::Builder::new().name("mira-idle".into()).spawn(move || {
            loop {
                let ok = run(&sh);
                sh.idle_events.store(false, Ordering::Relaxed);
                sh.update(|r| {
                    r.idle = false;
                    r.short_idle = false;
                });
                sh.kick.notify_one();
                // No compositor yet (started before it), it went away, or it
                // has no idle events: look again in a while.
                std::thread::sleep(Duration::from_secs(if ok { 5 } else { 60 }));
            }
        });
    }

    /// Follows idle until the connection ends; false if it never started.
    fn run(sh: &Shared) -> bool {
        let Some(sock) = crate::linux::vkbd::socket() else { return false };
        let Ok(stream) = std::os::unix::net::UnixStream::connect(&sock) else { return false };
        let Ok(conn) = Connection::from_socket(stream) else { return false };
        let mut q = conn.new_event_queue();
        let qh = q.handle();
        conn.display().get_registry(&qh, ());
        let mut st = St::default();
        if q.roundtrip(&mut st).is_err() {
            return false;
        }
        let (Some(seat), Some((notifier, version))) = (st.seat.clone(), st.notifier.clone()) else {
            debug!("presence: the compositor has no ext-idle-notify");
            return false;
        };
        // v2: input only (a playing video's idle inhibitor doesn't count).
        let make = |ms: u32, which: Which| {
            if version >= 2 {
                notifier.get_input_idle_notification(ms, &seat, &qh, which)
            } else {
                notifier.get_idle_notification(ms, &seat, &qh, which)
            }
        };
        let _short = make(SHORT_IDLE_MS, Which::Short);
        let mut long: Option<(u32, ExtIdleNotificationV1)> = None;
        sh.idle_events.store(true, Ordering::Relaxed);
        info!(version, "presence: following input idle");
        loop {
            let want = sh.idle_secs.load(Ordering::Relaxed);
            if long.as_ref().map(|l| l.0) != Some(want) {
                if let Some((_, n)) = long.take() {
                    n.destroy();
                }
                sh.update(|r| r.idle = false);
                if want > 0 {
                    long = Some((want, make(want.saturating_mul(1000), Which::Long)));
                }
            }
            if q.flush().is_err() {
                return true;
            }
            if let Some(guard) = q.prepare_read() {
                let mut pfd = libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
                // SAFETY: one pollfd on the stack, for the connection's fd.
                // Wakes every 5 s to pick up a changed idle time.
                let n = unsafe { libc::poll(&mut pfd, 1, 5000) };
                if n > 0 {
                    if let Err(e) = guard.read()
                        && !matches!(&e, wayland_client::backend::WaylandError::Io(io) if io.kind() == std::io::ErrorKind::WouldBlock)
                    {
                        debug!(%e, "presence: wayland connection");
                        return true;
                    }
                } else {
                    drop(guard);
                }
            }
            if q.dispatch_pending(&mut st).is_err() {
                return true;
            }
            for (which, idle) in st.events.drain(..) {
                debug!(?which, idle, "presence: input idle");
                match which {
                    Which::Long => sh.update(|r| r.idle = idle),
                    Which::Short => sh.update(|r| r.short_idle = idle),
                }
                sh.kick.notify_one();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a real desktop (read-only): what the watchers see.
    /// `cargo test -p mira-platform live_presence -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn live_presence() {
        let (_tx, rx) = watch::channel(600u32);
        let s = super::watch(rx);
        tokio::time::sleep(Duration::from_secs(3)).await;
        let sh = SHARED.get().unwrap();
        println!("signals {:?}", *s.borrow());
        println!("raw {:?}", sh.raw());
        println!("idle events from the compositor: {}", sh.idle_events.load(Ordering::Relaxed));
        println!("displays off now: {}, locker: {}", displays_off(), locker_running());
    }

    #[test]
    fn locked_from_any_source() {
        let mut r = Raw::default();
        assert_eq!(r.signals(), Signals::default());
        r.locker = true;
        assert!(r.signals().locked);
        r = Raw { saver: true, ..Default::default() };
        assert!(r.signals().locked);
        r = Raw { idle_hint: true, ..Default::default() };
        assert!(r.signals().idle && !r.signals().locked);
    }

    #[test]
    fn the_compositors_answer_beats_the_rest() {
        // Seen on a real PC: LockedHint stuck on after a suspend, unlocked.
        let stale = Raw { lock_hint: true, compositor: Some(false), ..Default::default() };
        assert!(!stale.signals().locked);
        assert!(!stale.worth_polling());
        // A desktop shell's own lock screen: nothing else notices it.
        let shell = Raw { compositor: Some(true), ..Default::default() };
        assert!(shell.signals().locked && shell.worth_polling());
        // No answer: the others count.
        assert!(Raw { lock_hint: true, ..Default::default() }.signals().locked);
        assert_eq!(hypr_locked("{\n    \"locked\": false\n}\n"), Some(false));
        assert_eq!(hypr_locked(r#"{"locked": true}"#), Some(true));
        assert_eq!(hypr_locked("unknown request"), None);
        assert_eq!(hypr_locked("[]"), None);
    }

    #[test]
    fn idle_from_an_idle_time() {
        // GNOME / X11 without idle events: Mutter's or xprintidle's milliseconds.
        assert_eq!(idle_from_ms(5_000, 600), (false, false));
        assert_eq!(idle_from_ms(31_000, 600), (false, true));
        assert_eq!(idle_from_ms(600_000, 600), (true, true));
        assert_eq!(idle_from_ms(10_000_000, 0), (false, true)); // 0 = never idle
    }

    #[test]
    fn every_screensaver_api_is_known() {
        assert!(SAVERS.iter().any(|(n, _)| *n == "org.gnome.ScreenSaver"));
        assert!(SAVERS.iter().all(|(n, p)| p.trim_start_matches('/').replace('/', ".") == *n));
    }

    #[test]
    fn polls_only_with_a_reason() {
        assert!(!Raw::default().worth_polling());
        assert!(Raw { short_idle: true, ..Default::default() }.worth_polling());
        assert!(Raw { display_off: true, ..Default::default() }.worth_polling());
        // Idle (the long one) implies short idle; on its own it's no reason.
        assert!(!Raw { idle: true, ..Default::default() }.worth_polling());
    }

    #[test]
    fn hyprland_monitors() {
        let on = r#"[{"name":"eDP-1","dpmsStatus":true,"disabled":false},{"name":"DP-1","dpmsStatus":false,"disabled":false}]"#;
        assert_eq!(hypr_all_off(on), Some(false));
        let off = r#"[{"name":"eDP-1","dpmsStatus":false,"disabled":false},{"name":"DP-1","dpmsStatus":false}]"#;
        assert_eq!(hypr_all_off(off), Some(true));
        // A disabled monitor doesn't count.
        let one = r#"[{"name":"eDP-1","dpmsStatus":false},{"name":"HDMI-A-1","dpmsStatus":true,"disabled":true}]"#;
        assert_eq!(hypr_all_off(one), Some(true));
        assert_eq!(hypr_all_off("[]"), None);
        assert_eq!(hypr_all_off("nope"), None);
    }

    #[test]
    fn drm_connectors() {
        let root = std::env::temp_dir().join(format!("mira-drm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let conn = |name: &str, status: &str, enabled: &str, dpms: &str| {
            let d = root.join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("status"), format!("{status}\n")).unwrap();
            std::fs::write(d.join("enabled"), format!("{enabled}\n")).unwrap();
            std::fs::write(d.join("dpms"), format!("{dpms}\n")).unwrap();
        };
        assert_eq!(sysfs_all_off(&root), None); // no such dir yet
        conn("card1-HDMI-A-1", "disconnected", "disabled", "Off");
        assert_eq!(sysfs_all_off(&root), None); // nothing plugged in
        conn("card1-eDP-1", "connected", "enabled", "On");
        assert_eq!(sysfs_all_off(&root), Some(false));
        conn("card1-eDP-1", "connected", "enabled", "Off");
        assert_eq!(sysfs_all_off(&root), Some(true));
        let _ = std::fs::remove_dir_all(&root);
    }
}
