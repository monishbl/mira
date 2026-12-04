//! `RegisterHotKey` on one thread with a message loop. Hotkeys belong to
//! the thread that registered them, so every change is posted to it.

use crate::keys::{Combo, Key};
use ::windows::Win32::Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, LPARAM, WPARAM};
use ::windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
};
use ::windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, mpsc};
use tokio::sync::broadcast;

type Reply = Vec<(String, Result<(), String>)>;

struct Req {
    binds: Vec<(String, String)>,
    reply: mpsc::Sender<Reply>,
}

struct Svc {
    thread: u32,
    req: Mutex<mpsc::Sender<Req>>,
    events: broadcast::Sender<String>,
}

const WAKE: u32 = WM_APP + 7;

/// "ctrl+alt+1" → (modifiers, virtual key).
pub(crate) fn parse(combo: &str) -> Result<(HOT_KEY_MODIFIERS, u32), String> {
    let Combo(keys) = combo.parse()?;
    let (key, mods) = keys.split_last().ok_or("empty key combo")?;
    let mut m = MOD_NOREPEAT;
    for k in mods {
        m |= match k {
            Key::Ctrl | Key::RCtrl => MOD_CONTROL,
            Key::Shift | Key::RShift => MOD_SHIFT,
            Key::Alt | Key::RAlt => MOD_ALT,
            Key::Super => MOD_WIN,
            other => return Err(format!("`{other}` isn't a modifier")),
        };
    }
    if matches!(key, Key::Ctrl | Key::RCtrl | Key::Shift | Key::RShift | Key::Alt | Key::RAlt | Key::Super) {
        return Err("a hotkey needs a key after the modifiers".into());
    }
    Ok((m, key.vk() as u32))
}

fn svc() -> Option<&'static Svc> {
    static SVC: OnceLock<Option<Svc>> = OnceLock::new();
    SVC.get_or_init(|| {
        let (req_tx, req_rx) = mpsc::channel::<Req>();
        let (id_tx, id_rx) = mpsc::channel::<u32>();
        let (events, _) = broadcast::channel(16);
        let ev = events.clone();
        std::thread::Builder::new()
            .name("mira-hotkeys".into())
            .spawn(move || run(req_rx, id_tx, ev))
            .ok()?;
        let thread = id_rx.recv().ok()?;
        Some(Svc { thread, req: Mutex::new(req_tx), events })
    })
    .as_ref()
}

fn run(reqs: mpsc::Receiver<Req>, id: mpsc::Sender<u32>, events: broadcast::Sender<String>) {
    let mut msg = MSG::default();
    // SAFETY: plain Win32 calls on this thread with a stack MSG. The peek
    // creates the thread's message queue before anyone posts to it.
    unsafe {
        let _ = PeekMessageW(&mut msg, None, WM_APP, WM_APP, PM_NOREMOVE);
        let _ = id.send(::windows::Win32::System::Threading::GetCurrentThreadId());
        let mut tags: HashMap<i32, String> = HashMap::new();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            match msg.message {
                WM_HOTKEY => {
                    if let Some(t) = tags.get(&(msg.wParam.0 as i32)) {
                        let _ = events.send(t.clone());
                    }
                }
                WAKE => {
                    while let Ok(r) = reqs.try_recv() {
                        for id in tags.keys() {
                            let _ = UnregisterHotKey(None, *id);
                        }
                        tags.clear();
                        let mut out = Vec::new();
                        for (n, (tag, combo)) in r.binds.into_iter().enumerate() {
                            let id = n as i32 + 1;
                            let res = parse(&combo).and_then(|(m, vk)| {
                                RegisterHotKey(None, id, m, vk).map_err(|e| {
                                    if e.code() == ERROR_HOTKEY_ALREADY_REGISTERED.to_hresult() {
                                        "already used by Windows or another app".to_string()
                                    } else {
                                        format!("Windows refused it ({e})")
                                    }
                                })
                            });
                            if res.is_ok() {
                                tags.insert(id, tag.clone());
                            }
                            out.push((tag, res));
                        }
                        let _ = r.reply.send(out);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Replaces every registered hotkey with `binds` (tag, combo). Blocking.
pub fn set(binds: Vec<(String, String)>) -> Reply {
    let Some(s) = svc() else {
        return binds.into_iter().map(|(t, _)| (t, Err("no hotkey thread".into()))).collect();
    };
    let (tx, rx) = mpsc::channel();
    let tags: Vec<String> = binds.iter().map(|(t, _)| t.clone()).collect();
    let sent = s.req.lock().unwrap_or_else(|e| e.into_inner()).send(Req { binds, reply: tx }).is_ok();
    // SAFETY: posting a private message to our own thread.
    let posted = sent && unsafe { PostThreadMessageW(s.thread, WAKE, WPARAM(0), LPARAM(0)) }.is_ok();
    match posted.then(|| rx.recv_timeout(std::time::Duration::from_secs(3)).ok()).flatten() {
        Some(r) => r,
        None => tags.into_iter().map(|t| (t, Err("the hotkey thread didn't answer".into()))).collect(),
    }
}

pub fn presses() -> Option<broadcast::Receiver<String>> {
    svc().map(|s| s.events.subscribe())
}
