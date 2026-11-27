use crate::input::MouseButton;
use crate::keys::Key;
use crate::{PlatformError, Result};
use evdev::uinput::VirtualDevice;
use evdev::{AttributeSet, EventType, InputEvent, KeyCode, RelativeAxisCode};
use std::time::Duration;

pub struct Uinput {
    dev: VirtualDevice,
    /// Wayland virtual keyboard for text (any language, any PC layout);
    /// None = not available, fall back to US-layout key presses.
    vkbd: Option<super::vkbd::Vkbd>,
    vkbd_tried: bool,
}

impl Uinput {
    pub fn new() -> Result<Self> {
        let mut keys = AttributeSet::<KeyCode>::new();
        for k in Key::ALL {
            keys.insert(k.evdev());
        }
        for b in [KeyCode::BTN_LEFT, KeyCode::BTN_RIGHT, KeyCode::BTN_MIDDLE] {
            keys.insert(b);
        }
        let mut rel = AttributeSet::<RelativeAxisCode>::new();
        for a in [
            RelativeAxisCode::REL_X,
            RelativeAxisCode::REL_Y,
            RelativeAxisCode::REL_WHEEL,
            RelativeAxisCode::REL_HWHEEL,
        ] {
            rel.insert(a);
        }
        let dev = VirtualDevice::builder()
            .map_err(uinput_err)?
            .name("Mira virtual input")
            .with_keys(&keys)
            .map_err(uinput_err)?
            .with_relative_axes(&rel)
            .map_err(uinput_err)?
            .build()
            .map_err(uinput_err)?;
        // The compositor needs a moment to pick up a new input device.
        std::thread::sleep(Duration::from_millis(250));
        Ok(Self {
            dev,
            vkbd: None,
            vkbd_tried: false,
        })
    }

    fn emit(&mut self, events: &[InputEvent]) -> Result<()> {
        Ok(self.dev.emit(events)?)
    }

    pub fn key(&mut self, key: Key, down: bool) -> Result<()> {
        self.emit(&[InputEvent::new(
            EventType::KEY.0,
            key.evdev().0,
            down as i32,
        )])
    }

    pub fn type_text(&mut self, text: &str) -> Result<()> {
        if !self.vkbd_tried {
            self.vkbd_tried = true;
            match super::vkbd::Vkbd::new() {
                Ok(v) => {
                    tracing::info!("typing through the Wayland virtual keyboard (any language)");
                    self.vkbd = Some(v);
                }
                Err(e) => {
                    tracing::info!(%e, "no Wayland virtual keyboard; typing with US key presses")
                }
            }
        }
        if let Some(v) = self.vkbd.as_mut() {
            match v.type_text(text) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    // Compositor restarted etc.: reconnect next time.
                    tracing::warn!(%e, "virtual keyboard failed; falling back");
                    self.vkbd = None;
                    self.vkbd_tried = false;
                }
            }
        }
        for c in text.chars() {
            let Some((key, shift)) = Key::for_char(c) else {
                tracing::warn!(?c, "can't type character with a US layout; skipped");
                continue;
            };
            if shift {
                self.key(Key::Shift, true)?;
            }
            self.key(key, true)?;
            self.key(key, false)?;
            if shift {
                self.key(Key::Shift, false)?;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }

    pub fn mouse_move(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.emit(&[
            InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_X.0, dx),
            InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_Y.0, dy),
        ])
    }

    pub fn mouse_button(&mut self, button: MouseButton, down: bool) -> Result<()> {
        let code = match button {
            MouseButton::Left => KeyCode::BTN_LEFT,
            MouseButton::Right => KeyCode::BTN_RIGHT,
            MouseButton::Middle => KeyCode::BTN_MIDDLE,
        };
        self.emit(&[InputEvent::new(EventType::KEY.0, code.0, down as i32)])
    }

    pub fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.emit(&[
            InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_HWHEEL.0, dx),
            InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_WHEEL.0, dy),
        ])
    }
}

fn uinput_err(e: std::io::Error) -> PlatformError {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        PlatformError::Other(
            "no permission for /dev/uinput. Add a udev rule: \
             KERNEL==\"uinput\", TAG+=\"uaccess\" (see docs)"
                .into(),
        )
    } else {
        e.into()
    }
}
