//! Typing any Unicode text on Wayland, independent of the PC's keyboard
//! layout, through the compositor's virtual-keyboard protocol
//! (zwp_virtual_keyboard_v1: Hyprland, Sway and other wlroots compositors).
//!
//! Like `wtype`: we upload a small XKB keymap whose keys produce exactly the
//! characters we need, then press those keys. The keymap only applies to this
//! virtual keyboard, never to the real one.

use crate::{PlatformError, Result};
use std::collections::HashMap;
use std::io::Write;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};

#[derive(Default)]
struct Globals {
    seat: Option<wl_seat::WlSeat>,
    manager: Option<ZwpVirtualKeyboardManagerV1>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Globals {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_seat" if state.seat.is_none() => {
                    state.seat = Some(registry.bind(name, version.min(7), qh, ()));
                }
                "zwp_virtual_keyboard_manager_v1" => {
                    state.manager = Some(registry.bind(name, 1, qh, ()));
                }
                _ => {}
            }
        }
    }
}

macro_rules! ignore_events {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for Globals {
            fn event(_: &mut Self, _: &$t, _: <$t as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}
ignore_events!(
    wl_seat::WlSeat,
    ZwpVirtualKeyboardManagerV1,
    ZwpVirtualKeyboardV1
);

/// First key code we hand out (XKB codes start at 8; evdev = xkb - 8).
const FIRST: u32 = 9;
/// Keymap size limit before we start over.
const MAX_KEYS: usize = 240;

pub struct Vkbd {
    conn: Connection,
    queue: EventQueue<Globals>,
    state: Globals,
    kb: ZwpVirtualKeyboardV1,
    /// char → xkb keycode in the current keymap.
    keys: HashMap<char, u32>,
    order: Vec<char>,
    started: Instant,
}

pub(crate) fn socket() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    if let Some(name) = std::env::var_os("WAYLAND_DISPLAY") {
        let p = PathBuf::from(&name);
        return Some(if p.is_absolute() { p } else { dir.join(p) });
    }
    // Started outside the graphical session (e.g. a systemd unit): pick the
    // compositor's socket ourselves.
    let mut found: Vec<PathBuf> = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("wayland-") && !n.ends_with(".lock"))
        })
        .collect();
    found.sort();
    found.into_iter().next()
}

/// XKB keysym name for a character (`U0905` style works for every code point;
/// control characters get their own names).
fn keysym(c: char) -> Option<String> {
    Some(match c {
        '\n' | '\r' => "Return".into(),
        '\t' => "Tab".into(),
        '\u{8}' => "BackSpace".into(),
        c if (c as u32) < 0x20 || (0x7f..0xa0).contains(&(c as u32)) => return None,
        c => format!("U{:04X}", c as u32),
    })
}

pub fn keymap(chars: &[char]) -> String {
    let mut codes = String::new();
    let mut syms = String::new();
    for (i, c) in chars.iter().enumerate() {
        let code = FIRST + i as u32;
        codes.push_str(&format!("  <K{code}> = {code};\n"));
        if let Some(s) = keysym(*c) {
            syms.push_str(&format!("  key <K{code}> {{ [ {s} ] }};\n"));
        }
    }
    format!(
        "xkb_keymap {{\nxkb_keycodes \"mira\" {{\n  minimum = 8;\n  maximum = {max};\n{codes}}};\n\
         xkb_types \"mira\" {{ include \"complete\" }};\n\
         xkb_compatibility \"mira\" {{ include \"complete\" }};\n\
         xkb_symbols \"mira\" {{\n{syms}}};\n}};\n",
        max = (FIRST + chars.len() as u32).max(255),
    )
}

impl Vkbd {
    /// Connects to the compositor. Fails when there's no Wayland session or
    /// the compositor doesn't offer virtual keyboards (e.g. GNOME).
    pub fn new() -> Result<Self> {
        let path = socket().ok_or_else(|| PlatformError::Other("no Wayland session".into()))?;
        let stream = UnixStream::connect(&path)
            .map_err(|e| PlatformError::Other(format!("{}: {e}", path.display())))?;
        let conn = Connection::from_socket(stream)
            .map_err(|e| PlatformError::Other(format!("wayland: {e}")))?;
        let mut queue = conn.new_event_queue();
        let qh = queue.handle();
        conn.display().get_registry(&qh, ());
        let mut state = Globals::default();
        queue
            .roundtrip(&mut state)
            .map_err(|e| PlatformError::Other(format!("wayland: {e}")))?;
        let (Some(seat), Some(manager)) = (state.seat.as_ref(), state.manager.as_ref()) else {
            return Err(PlatformError::Unsupported(
                "virtual keyboards on this compositor",
            ));
        };
        let kb = manager.create_virtual_keyboard(seat, &qh, ());
        let mut me = Self {
            conn,
            queue,
            state,
            kb,
            keys: HashMap::new(),
            order: Vec::new(),
            started: Instant::now(),
        };
        me.upload()?;
        Ok(me)
    }

    fn upload(&mut self) -> Result<()> {
        let mut text = keymap(&self.order).into_bytes();
        text.push(0);
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let path = dir.join(format!("mira-keymap-{}", std::process::id()));
        let mut f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)?;
        let _ = std::fs::remove_file(&path); // only the fd is needed
        f.write_all(&text)?;
        f.flush()?;
        self.kb.keymap(1 /* XKB_V1 */, f.as_fd(), text.len() as u32);
        self.flush()
    }

    fn flush(&mut self) -> Result<()> {
        self.conn
            .flush()
            .map_err(|e| PlatformError::Other(format!("wayland: {e}")))?;
        let _ = self.queue.dispatch_pending(&mut self.state);
        Ok(())
    }

    fn now(&self) -> u32 {
        self.started.elapsed().as_millis() as u32
    }

    /// Types `text` exactly as given.
    pub fn type_text(&mut self, text: &str) -> Result<()> {
        let wanted: Vec<char> = text.chars().filter(|c| keysym(*c).is_some()).collect();
        let new: Vec<char> = {
            let mut n = Vec::new();
            for c in &wanted {
                if !self.keys.contains_key(c) && !n.contains(c) {
                    n.push(*c);
                }
            }
            n
        };
        if !new.is_empty() {
            if self.order.len() + new.len() > MAX_KEYS {
                self.order.clear();
                self.keys.clear();
                for c in &wanted {
                    if !self.order.contains(c) {
                        self.order.push(*c);
                    }
                }
            } else {
                self.order.extend(new);
            }
            self.keys = self
                .order
                .iter()
                .enumerate()
                .map(|(i, c)| (*c, FIRST + i as u32))
                .collect();
            self.upload()?;
            // Give clients a moment to compile the new keymap.
            std::thread::sleep(Duration::from_millis(12));
        }
        for c in wanted {
            let code = self.keys[&c] - 8;
            let t = self.now();
            self.kb.key(t, code, 1);
            self.kb.key(t + 1, code, 0);
            self.flush()?;
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keymap_names_every_char() {
        let k = keymap(&['a', 'é', 'अ', 'Ж', '😀', '\n']);
        assert!(k.contains("<K9> = 9;"));
        assert!(k.contains("key <K9> { [ U0061 ] };"));
        assert!(k.contains("key <K10> { [ U00E9 ] };"));
        assert!(k.contains("key <K11> { [ U0905 ] };"));
        assert!(k.contains("key <K13> { [ U1F600 ] };"));
        assert!(k.contains("key <K14> { [ Return ] };"));
        assert!(k.contains("maximum = 255;"));
    }
}
