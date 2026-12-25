//! System tray icon (G6): status, open the admin panel, start at login, quit.
//! Linux: StatusNotifierItem over D-Bus (ksni), no GTK needed; shows up in
//! Waybar, Quickshell, KDE, GNOME (with the AppIndicator extension).
//! Windows: notification-area icon (tray-icon).
//! macOS: menu-bar icon (tray-icon); the main thread pumps AppKit events
//! for it while the daemon runs on another thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone)]
#[cfg_attr(not(any(target_os = "linux", windows, target_os = "macos")), allow(dead_code))]
pub struct TrayInfo {
    pub admin_url: String,
    /// Number of connected phones, kept fresh by the daemon.
    pub phones: Arc<AtomicUsize>,
    /// "Send a file to phone…".
    pub files: Arc<crate::files::Files>,
    /// "Find my phone".
    pub continuity: Arc<crate::continuity::Continuity>,
    /// The daemon's runtime (the Windows and macOS menus run on threads of their own).
    pub rt: tokio::runtime::Handle,
}

#[cfg_attr(not(any(target_os = "linux", windows, target_os = "macos")), allow(dead_code))]
impl TrayInfo {
    fn status_line(&self) -> String {
        match self.phones.load(Ordering::Relaxed) {
            0 => "No phone connected".into(),
            1 => "1 phone connected".into(),
            n => format!("{n} phones connected"),
        }
    }

    /// "Phone 64% ⚡", while a connected phone has told its battery.
    fn battery_line(&self) -> Option<String> {
        crate::battery::summary(&crate::battery::phones())
    }

    /// "Send a file to phone…": a file chooser, then off to the connected phone.
    fn send_files(&self) {
        self.rt.spawn(crate::files::send_from_tray(self.files.clone(), self.url("/files")));
    }

    /// "Find my phone": the connected phone rings, or stops if it is.
    fn ring(&self) {
        let c = self.continuity.clone();
        self.rt.spawn(async move {
            if let Err(e) = c.ring(None, !c.ringing()).await {
                mira_platform::notify::send("Mira", e).await;
            }
        });
    }

    /// Admin → Devices, where a waiting phone's code is typed.
    fn pair_url(&self) -> String {
        self.url("/devices")
    }

    /// A panel page, through /login (sets the panel's cookie).
    fn url(&self, to: &str) -> String {
        format!("{}/login?c={}&to={to}", self.admin_url.trim_end_matches('/'), crate::auth::login_code())
    }

    /// Tooltip: "Mira — 1 phone connected · Phone 64% ⚡".
    fn tooltip(&self) -> String {
        match self.battery_line() {
            Some(b) => format!("Mira — {} · {b}", self.status_line()),
            None => format!("Mira — {}", self.status_line()),
        }
    }
}

/// Mira's icon, 32×32 RGBA (made by scripts/make-icons.sh).
#[cfg_attr(not(any(target_os = "linux", windows, target_os = "macos")), allow(dead_code))]
fn icon_rgba() -> Vec<u8> {
    include_bytes!("tray-32.rgba").to_vec()
}

pub fn spawn(info: TrayInfo) {
    imp::spawn(info);
}

#[cfg(target_os = "macos")]
pub use imp::run_daemon_with_menu_bar;

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use ksni::menu::{CheckmarkItem, StandardItem};
    use ksni::{Icon, MenuItem, ToolTip, Tray, TrayMethods};
    use std::time::Duration;

    struct MiraTray(TrayInfo);

    impl Tray for MiraTray {
        fn id(&self) -> String {
            "mira".into()
        }
        fn title(&self) -> String {
            "Mira".into()
        }
        fn icon_pixmap(&self) -> Vec<Icon> {
            // SNI wants ARGB32, network byte order.
            let data = icon_rgba()
                .chunks(4)
                .flat_map(|p| [p[3], p[0], p[1], p[2]])
                .collect();
            vec![Icon {
                width: 32,
                height: 32,
                data,
            }]
        }
        fn tool_tip(&self) -> ToolTip {
            ToolTip {
                title: self.0.tooltip(),
                ..Default::default()
            }
        }
        fn activate(&mut self, _x: i32, _y: i32) {
            let _ = open::that_detached(self.0.url("/"));
        }
        fn menu(&self) -> Vec<MenuItem<Self>> {
            let mut status: Vec<MenuItem<Self>> = vec![
                StandardItem {
                    label: self.0.status_line(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            ];
            if let Some(b) = self.0.battery_line() {
                status.push(
                    StandardItem {
                        label: b,
                        enabled: false,
                        ..Default::default()
                    }
                    .into(),
                );
            }
            status.into_iter().chain(vec![
                MenuItem::Separator,
                StandardItem {
                    label: "Send a file to phone…".into(),
                    activate: Box::new(|t: &mut Self| t.0.send_files()),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: if self.0.continuity.ringing() { "Stop the phone ringing" } else { "Find my phone" }.into(),
                    activate: Box::new(|t: &mut Self| t.0.ring()),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Pair a phone…".into(),
                    activate: Box::new(|t: &mut Self| {
                        let _ = open::that_detached(t.0.pair_url());
                    }),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Open admin panel".into(),
                    activate: Box::new(|t: &mut Self| {
                        let _ = open::that_detached(t.0.url("/"));
                    }),
                    ..Default::default()
                }
                .into(),
                CheckmarkItem {
                    label: "Start at login".into(),
                    checked: crate::autostart::enabled(),
                    activate: Box::new(|_: &mut Self| {
                        let want = !crate::autostart::enabled();
                        if let Err(e) = crate::autostart::set(want) {
                            tracing::warn!("start at login: {e:#}");
                        }
                    }),
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                StandardItem {
                    label: "Quit Mira".into(),
                    activate: Box::new(|_: &mut Self| crate::update::quit(None)),
                    ..Default::default()
                }
                .into(),
            ])
            .collect()
        }
    }

    pub fn spawn(info: TrayInfo) {
        tokio::spawn(async move {
            let handle = match MiraTray(info.clone()).spawn().await {
                Ok(h) => h,
                Err(e) => {
                    tracing::info!("no system tray available ({e}); running without one");
                    return;
                }
            };
            // Refresh the status lines when the phone count or a phone's
            // battery changes.
            let mut last = (usize::MAX, None);
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                let now = (info.phones.load(Ordering::Relaxed), info.battery_line());
                if now != last {
                    last = now;
                    if handle.update(|_| {}).await.is_none() {
                        return;
                    }
                }
            }
        });
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, TrayIconBuilder};
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, MSG, SetTimer, TranslateMessage, WM_TIMER,
    };

    pub fn spawn(info: TrayInfo) {
        std::thread::Builder::new()
            .name("mira-tray".into())
            .spawn(move || {
                if let Err(e) = run(info) {
                    tracing::warn!("tray icon unavailable: {e}");
                }
            })
            .expect("spawn tray thread");
    }

    fn run(info: TrayInfo) -> Result<(), Box<dyn std::error::Error>> {
        let status = MenuItem::new(info.status_line(), false, None);
        // The phone's battery (blank until a phone tells it).
        let battery = MenuItem::new(info.battery_line().unwrap_or_else(|| "Phone battery: —".into()), false, None);
        let open = MenuItem::new("Open admin panel", true, None);
        let pair = MenuItem::new("Pair a phone…", true, None);
        let send = MenuItem::new("Send a file to phone…", true, None);
        let find = MenuItem::new("Find my phone (ring / stop)", true, None);
        let login = CheckMenuItem::new("Start at login", true, crate::autostart::enabled(), None);
        let quit = MenuItem::new("Quit Mira", true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &status,
            &battery,
            &PredefinedMenuItem::separator(),
            &send,
            &find,
            &pair,
            &open,
            &login,
            &PredefinedMenuItem::separator(),
            &quit,
        ])?;
        let tray = TrayIconBuilder::new()
            .with_icon(Icon::from_rgba(icon_rgba(), 32, 32)?)
            .with_tooltip(info.tooltip())
            .with_menu(Box::new(menu))
            .build()?;

        // Message loop; a 2 s timer refreshes the status lines.
        unsafe { SetTimer(None, 0, 2000, None) };
        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
            if msg.message == WM_TIMER {
                status.set_text(info.status_line());
                battery.set_text(info.battery_line().unwrap_or_else(|| "Phone battery: —".into()));
                let _ = tray.set_tooltip(Some(info.tooltip()));
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                if ev.id == *open.id() {
                    let _ = open::that_detached(info.url("/"));
                } else if ev.id == *send.id() {
                    info.send_files();
                } else if ev.id == *find.id() {
                    info.ring();
                } else if ev.id == *pair.id() {
                    let _ = open::that_detached(info.pair_url());
                } else if ev.id == *login.id() {
                    let want = !crate::autostart::enabled();
                    if let Err(e) = crate::autostart::set(want) {
                        tracing::warn!("start at login: {e:#}");
                    }
                    login.set_checked(crate::autostart::enabled());
                } else if ev.id == *quit.id() {
                    crate::update::quit(None);
                }
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSEventMask};
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode};
    use std::sync::mpsc;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, TrayIconBuilder};

    /// Where [`spawn`] hands the tray to the main thread.
    fn slot() -> &'static Mutex<Option<mpsc::Sender<TrayInfo>>> {
        static S: OnceLock<Mutex<Option<mpsc::Sender<TrayInfo>>>> = OnceLock::new();
        S.get_or_init(|| Mutex::new(None))
    }

    pub fn spawn(info: TrayInfo) {
        match slot().lock().unwrap().as_ref() {
            Some(tx) => {
                let _ = tx.send(info);
            }
            None => tracing::debug!("menu bar icon: the main thread isn't pumping AppKit events"),
        }
    }

    /// AppKit only runs on the main thread, so on macOS the daemon moves to
    /// a thread of its own and the main thread shows the menu-bar icon (once
    /// the daemon asks for it) and pumps its events. The process ends with
    /// the daemon.
    pub fn run_daemon_with_menu_bar(daemon: impl FnOnce() -> anyhow::Result<()> + Send + 'static) -> anyhow::Result<()> {
        let (tx, rx) = mpsc::channel();
        *slot().lock().unwrap() = Some(tx);
        let worker = std::thread::Builder::new().name("mira-daemon".into()).spawn(move || {
            let r = daemon();
            if let Err(e) = &r {
                eprintln!("Error: {e:?}");
            }
            std::process::exit(if r.is_ok() { 0 } else { 1 });
        })?;
        loop {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(info) => {
                    if let Err(e) = run(info) {
                        tracing::warn!("menu bar icon unavailable: {e}");
                    }
                    break;
                }
                Err(mpsc::RecvTimeoutError::Timeout) if !worker.is_finished() => {}
                Err(_) => break,
            }
        }
        // No icon after all: just wait for the daemon (it exits the process).
        let _ = worker.join();
        Ok(())
    }

    fn run(info: TrayInfo) -> Result<(), Box<dyn std::error::Error>> {
        let mtm = MainThreadMarker::new().ok_or("not on the main thread")?;
        let app = NSApplication::sharedApplication(mtm);
        // A menu-bar item only: no Dock icon, no app menu.
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();

        let status = MenuItem::new(info.status_line(), false, None);
        let battery = MenuItem::new(info.battery_line().unwrap_or_else(|| "Phone battery: —".into()), false, None);
        let open = MenuItem::new("Open admin panel", true, None);
        let pair = MenuItem::new("Pair a phone…", true, None);
        let send = MenuItem::new("Send a file to phone…", true, None);
        let find = MenuItem::new("Find my phone (ring / stop)", true, None);
        let login = CheckMenuItem::new("Start at login", true, crate::autostart::enabled(), None);
        let quit = MenuItem::new("Quit Mira", true, None);
        let menu = Menu::new();
        menu.append_items(&[&status, &battery, &PredefinedMenuItem::separator(), &send, &find, &pair, &open, &login, &PredefinedMenuItem::separator(), &quit])?;
        let tray = TrayIconBuilder::new()
            .with_icon(Icon::from_rgba(icon_rgba(), 32, 32)?)
            .with_tooltip(info.tooltip())
            .with_menu(Box::new(menu))
            .build()?;

        let mut refreshed = Instant::now();
        loop {
            // Wait up to half a second for an event (clicks on the icon,
            // its menu), then hand it to AppKit.
            let until = NSDate::dateWithTimeIntervalSinceNow(0.5);
            // SAFETY: the main thread's NSApplication, a valid date and mode.
            let ev = unsafe { app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&until), NSDefaultRunLoopMode, true) };
            if let Some(ev) = ev {
                app.sendEvent(&ev);
            }
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                if ev.id == *open.id() {
                    let _ = open::that_detached(info.url("/"));
                } else if ev.id == *send.id() {
                    info.send_files();
                } else if ev.id == *find.id() {
                    info.ring();
                } else if ev.id == *pair.id() {
                    let _ = open::that_detached(info.pair_url());
                } else if ev.id == *login.id() {
                    let want = !crate::autostart::enabled();
                    if let Err(e) = crate::autostart::set(want) {
                        tracing::warn!("start at login: {e:#}");
                    }
                    login.set_checked(crate::autostart::enabled());
                } else if ev.id == *quit.id() {
                    crate::update::quit(None);
                }
            }
            if refreshed.elapsed() >= Duration::from_secs(2) {
                refreshed = Instant::now();
                status.set_text(info.status_line());
                battery.set_text(info.battery_line().unwrap_or_else(|| "Phone battery: —".into()));
                let _ = tray.set_tooltip(Some(info.tooltip()));
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
mod imp {
    use super::*;
    pub fn spawn(_: TrayInfo) {}
}
