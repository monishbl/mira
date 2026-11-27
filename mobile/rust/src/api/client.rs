//! Phone-side link client, exposed to Dart through flutter_rust_bridge.
//!
//! One background task owns the session: it dials USB (adb reverse →
//! 127.0.0.1) and every known Wi-Fi URL, keeps both paths attached, and
//! starts a fresh session if the old one expires. Dart only sees a stream
//! of [`LinkEvent`]s and a few input functions.

use crate::frb_generated::StreamSink;
use mira_link::{Event, LinkConfig, PathKind, SessionHandle, connect, keep_path, ws_client};
use mira_proto::{ClientMsg, InputMsg, MediaCmd, ServerMsg, decode, encode};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;

pub enum LinkEvent {
    /// Connection state. `active` is "usb", "lan", "remote" or None (offline).
    Status {
        active: Option<String>,
        usb: bool,
        lan: bool,
        host: Option<String>,
    },
    /// A daemon message (`ServerMsg`) as JSON. Art comes separately.
    Message { json: String },
    /// Cover art for a `NowPlaying.art_key`.
    Art { key: String, bytes: Vec<u8> },
    /// The old session expired and a new one started: drop cached state.
    Reset,
    /// A media datagram from the PC (e.g. PC audio on stream 3).
    Media { stream: u8, bytes: Vec<u8> },
}

pub struct ClientConfig {
    /// Usually `ws://127.0.0.1:7701/link` (works through `adb reverse`).
    pub usb_url: String,
    /// Wi-Fi URLs learned from a previous Welcome, or typed in settings.
    pub lan_urls: Vec<String>,
    pub device_name: String,
    pub platform: String,
    pub app_version: String,
    pub screen_w: u32,
    pub screen_h: u32,
    /// "phone" or "tablet".
    pub form: String,
}

struct Running {
    tx: mpsc::UnboundedSender<ClientMsg>,
    /// Current session, for datagrams (they skip the ordered queue).
    session: Option<SessionHandle>,
    lan: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}

fn rt() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("mira-link")
            .build()
            .expect("tokio runtime")
    })
}

fn running() -> &'static Mutex<Option<Running>> {
    static R: OnceLock<Mutex<Option<Running>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(None))
}

#[flutter_rust_bridge::frb(init)]
pub fn init_app() {
    flutter_rust_bridge::setup_default_user_utils();
}

/// Starts (or restarts) the link. Events arrive on the returned stream.
pub fn start(cfg: ClientConfig, sink: StreamSink<LinkEvent>) {
    stop();
    let (tx, rx) = mpsc::unbounded_channel();
    let lan = Arc::new(Mutex::new(cfg.lan_urls.clone()));
    let task = rt().spawn(run(cfg, sink, rx, lan.clone()));
    *running().lock().unwrap() = Some(Running {
        tx,
        session: None,
        lan,
        task,
    });
}

pub fn stop() {
    if let Some(r) = running().lock().unwrap().take() {
        r.task.abort();
    }
}

fn send(msg: ClientMsg) {
    if let Some(r) = running().lock().unwrap().as_ref() {
        let _ = r.tx.send(msg);
    }
}

/// Adds a Wi-Fi URL (or bare IP) to try, e.g. from settings.
#[flutter_rust_bridge::frb(sync)]
pub fn add_lan_url(url: String) {
    let url = if url.contains("://") {
        url
    } else {
        format!("ws://{url}:7701/link")
    };
    if let Some(r) = running().lock().unwrap().as_ref() {
        let mut l = r.lan.lock().unwrap();
        if !l.contains(&url) {
            l.insert(0, url);
        }
    }
}

#[flutter_rust_bridge::frb(sync)]
pub fn press(tile: String) {
    send(ClientMsg::Press { tile });
}
#[flutter_rust_bridge::frb(sync)]
pub fn release(tile: String) {
    send(ClientMsg::Release { tile });
}
#[flutter_rust_bridge::frb(sync)]
pub fn slider(tile: String, value: f32) {
    send(ClientMsg::Slider { tile, value });
}
#[flutter_rust_bridge::frb(sync)]
pub fn set_volume(target: String, volume: f32) {
    send(ClientMsg::SetVolume { target, volume });
}
#[flutter_rust_bridge::frb(sync)]
pub fn set_mute(target: String, mute: bool) {
    send(ClientMsg::SetMute { target, mute });
}
/// `PlayPause`, `Play`, `Pause`, `Next`, `Previous` or `Seek:MILLIS`.
#[flutter_rust_bridge::frb(sync)]
pub fn media(cmd: String) {
    let cmd = match cmd.as_str() {
        "PlayPause" => MediaCmd::PlayPause,
        "Play" => MediaCmd::Play,
        "Pause" => MediaCmd::Pause,
        "Next" => MediaCmd::Next,
        "Previous" => MediaCmd::Previous,
        s => match s.strip_prefix("Seek:").and_then(|v| v.parse().ok()) {
            Some(ms) => MediaCmd::Seek(ms),
            None => return,
        },
    };
    send(ClientMsg::Media(cmd));
}

/// A layout edit as JSON (`mira_proto::LayoutEdit`), e.g.
/// `{"Remove":{"tile":"mic"}}`. Returns false if it doesn't parse.
#[flutter_rust_bridge::frb(sync)]
pub fn edit(json: String) -> bool {
    match serde_json::from_str::<mira_proto::LayoutEdit>(&json) {
        Ok(e) => {
            send(ClientMsg::Edit(e));
            true
        }
        Err(_) => false,
    }
}

/// Any `ClientMsg` as JSON (media control etc.). False if it doesn't parse.
#[flutter_rust_bridge::frb(sync)]
pub fn send_message(json: String) -> bool {
    match serde_json::from_str::<ClientMsg>(&json) {
        Ok(m) => {
            send(m);
            true
        }
        Err(_) => false,
    }
}

/// Media datagram to the PC (mic PCM, camera H.264). Best effort.
#[flutter_rust_bridge::frb(sync)]
pub fn send_media(stream: u8, data: Vec<u8>) {
    if let Some(s) = running()
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|r| r.session.clone())
    {
        s.send_datagram(stream, data);
    }
}

// ---- touchpad & keyboard ----------------------------------------------------

#[flutter_rust_bridge::frb(sync)]
pub fn pointer_move(dx: i32, dy: i32) {
    send(ClientMsg::Input(InputMsg::Move { dx, dy }));
}
/// 0 = left, 1 = right, 2 = middle.
#[flutter_rust_bridge::frb(sync)]
pub fn pointer_button(button: u8, down: bool) {
    send(ClientMsg::Input(InputMsg::Button { button, down }));
}
#[flutter_rust_bridge::frb(sync)]
pub fn pointer_scroll(dx: i32, dy: i32) {
    send(ClientMsg::Input(InputMsg::Scroll { dx, dy }));
}
#[flutter_rust_bridge::frb(sync)]
pub fn key(key: String, down: bool) {
    send(ClientMsg::Input(InputMsg::Key { key, down }));
}
#[flutter_rust_bridge::frb(sync)]
pub fn key_combo(combo: String) {
    send(ClientMsg::Input(InputMsg::Combo(combo)));
}
#[flutter_rust_bridge::frb(sync)]
pub fn type_text(text: String) {
    send(ClientMsg::Input(InputMsg::Text(text)));
}

// ---- background task -------------------------------------------------------

const DIAL_TIMEOUT: Duration = Duration::from_millis(1500);

async fn dial(url: &str) -> Result<mira_link::PathHandle, String> {
    match tokio::time::timeout(DIAL_TIMEOUT, ws_client::dial(url, 8192)).await {
        Ok(Ok(p)) => Ok(p),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("timeout".into()),
    }
}

async fn dial_lan(lan: Arc<Mutex<Vec<String>>>) -> Result<mira_link::PathHandle, String> {
    let urls = lan.lock().unwrap().clone();
    for u in urls {
        if let Ok(p) = dial(&u).await {
            return Ok(p);
        }
    }
    Err("no Wi-Fi address reachable".into())
}

async fn run(
    cfg: ClientConfig,
    sink: StreamSink<LinkEvent>,
    mut rx: mpsc::UnboundedReceiver<ClientMsg>,
    lan: Arc<Mutex<Vec<String>>>,
) {
    let offline = || LinkEvent::Status {
        active: None,
        usb: false,
        lan: false,
        host: None,
    };
    let mut first = true;
    loop {
        let _ = sink.add(offline());

        // 1. Get a session over whatever works: USB first, then Wi-Fi.
        let (session, mut events, kind, watch) = loop {
            while rx.try_recv().is_ok() {} // don't replay taps made while offline
            let attempt = match dial(&cfg.usb_url).await {
                Ok(p) => Some((p, PathKind::Usb)),
                Err(_) => dial_lan(lan.clone()).await.ok().map(|p| (p, PathKind::Lan)),
            };
            if let Some((path, kind)) = attempt
                && let Ok((s, ev, w)) = connect(path, kind, LinkConfig::default()).await
            {
                break (s, ev, kind, w);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        };

        // 2. Keep both paths attached for the life of the session.
        let mut initial = Some(watch);
        let usb_url = cfg.usb_url.clone();
        let usb_keeper = keep_path(
            session.clone(),
            PathKind::Usb,
            Duration::from_millis(700),
            if kind == PathKind::Usb {
                initial.take()
            } else {
                None
            },
            move || {
                let u = usb_url.clone();
                async move { dial(&u).await }
            },
        );
        let lan2 = lan.clone();
        let lan_keeper = keep_path(
            session.clone(),
            PathKind::Lan,
            Duration::from_secs(2),
            initial.take(),
            move || dial_lan(lan2.clone()),
        );

        if let Some(r) = running().lock().unwrap().as_mut() {
            r.session = Some(session.clone());
        }
        // Closes the session and stops the keepers however this scope ends:
        // session expiry, or `stop()` aborting the whole task.
        let _guard = SessionGuard {
            session: session.clone(),
            keepers: vec![usb_keeper, lan_keeper],
        };

        let _ = session
            .send(encode(&ClientMsg::Hello {
                device_name: cfg.device_name.clone(),
                platform: cfg.platform.clone(),
                app_version: cfg.app_version.clone(),
                screen: (cfg.screen_w, cfg.screen_h),
                form: cfg.form.clone(),
            }))
            .await;

        // A replacement session: tell the app now (not while offline), so
        // what it re-sends (e.g. reopening media streams) isn't discarded.
        if !first {
            let _ = sink.add(LinkEvent::Reset);
        }
        first = false;

        // 3. Pump events both ways until the session ends.
        let mut host: Option<String> = None;
        let (mut usb_up, mut lan_up) = (false, false);
        let mut active: Option<PathKind> = None;
        let status =
            |active: Option<PathKind>, usb, lan, host: &Option<String>| LinkEvent::Status {
                active: active.map(|k| k.to_string()),
                usb,
                lan,
                host: host.clone(),
            };
        loop {
            tokio::select! {
                ev = events.recv() => {
                    let Some(ev) = ev else { break };
                    match ev {
                        Event::Message(b) => match decode::<ServerMsg>(&b) {
                            Ok(ServerMsg::Art { key, bytes }) => {
                                let _ = sink.add(LinkEvent::Art { key, bytes });
                            }
                            Ok(msg) => {
                                if let ServerMsg::Welcome { host: h, lan_urls, .. } = &msg {
                                    host = Some(h.clone());
                                    let mut l = lan.lock().unwrap();
                                    for u in lan_urls {
                                        if !l.contains(u) {
                                            l.insert(0, u.clone());
                                        }
                                    }
                                    drop(l);
                                    let _ = sink.add(status(active, usb_up, lan_up, &host));
                                }
                                if let Ok(json) = serde_json::to_string(&msg) {
                                    let _ = sink.add(LinkEvent::Message { json });
                                }
                            }
                            Err(_) => {}
                        },
                        Event::PathUp(k) | Event::PathDown(k) => {
                            let up = matches!(ev, Event::PathUp(_));
                            match k {
                                PathKind::Usb => usb_up = up,
                                _ => lan_up = up,
                            }
                            let _ = sink.add(status(active, usb_up, lan_up, &host));
                        }
                        Event::ActivePath(k) => {
                            active = k;
                            let _ = sink.add(status(active, usb_up, lan_up, &host));
                        }
                        Event::Closed(_) => break,
                        Event::Datagram { stream, payload } => {
                            let _ = sink.add(LinkEvent::Media { stream, bytes: payload.to_vec() });
                        }
                    }
                }
                Some(msg) = rx.recv() => {
                    if active.is_some() {
                        let _ = session.send(encode(&msg)).await;
                    }
                }
            }
        }
    }
}

struct SessionGuard {
    session: SessionHandle,
    keepers: Vec<tokio::task::JoinHandle<()>>,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        for k in &self.keepers {
            k.abort();
        }
        let s = self.session.clone();
        rt().spawn(async move { s.close().await });
    }
}
