use crate::input::MouseButton;
use crate::keys::Key;
use crate::{PlatformError, Result};
use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, ScrollEventUnit,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::CGPoint;

pub struct CgInput {
    down: Option<MouseButton>,
    /// Modifiers held through [`CgInput::key`]. Set on every key event:
    /// apps read a shortcut's modifiers from the event's flags, which a
    /// posted modifier key-down alone doesn't reliably set.
    mods: CGEventFlags,
}

fn flag(k: Key) -> Option<CGEventFlags> {
    Some(match k {
        Key::Shift | Key::RShift => CGEventFlags::CGEventFlagShift,
        Key::Ctrl | Key::RCtrl => CGEventFlags::CGEventFlagControl,
        Key::Alt | Key::RAlt => CGEventFlags::CGEventFlagAlternate,
        Key::Super => CGEventFlags::CGEventFlagCommand,
        _ => return None,
    })
}

fn source() -> Result<CGEventSource> {
    CGEventSource::new(CGEventSourceStateID::HIDSystemState).map_err(|_| {
        PlatformError::Other("can't create input events (grant Accessibility to mirad)".into())
    })
}

/// macOS virtual key codes (Carbon kVK_*).
fn code(k: Key) -> u16 {
    use Key::*;
    match k {
        A => 0,
        S => 1,
        D => 2,
        F => 3,
        H => 4,
        G => 5,
        Z => 6,
        X => 7,
        C => 8,
        V => 9,
        B => 11,
        Q => 12,
        W => 13,
        E => 14,
        R => 15,
        Y => 16,
        T => 17,
        N1 => 18,
        N2 => 19,
        N3 => 20,
        N4 => 21,
        N6 => 22,
        N5 => 23,
        Equal => 24,
        N9 => 25,
        N7 => 26,
        Minus => 27,
        N8 => 28,
        N0 => 29,
        RightBracket => 30,
        O => 31,
        U => 32,
        LeftBracket => 33,
        I => 34,
        P => 35,
        Enter => 36,
        L => 37,
        J => 38,
        Apostrophe => 39,
        K => 40,
        Semicolon => 41,
        Backslash => 42,
        Comma => 43,
        Slash => 44,
        N => 45,
        M => 46,
        Period => 47,
        Tab => 48,
        Space => 49,
        Grave => 50,
        Backspace => 51,
        Escape => 53,
        Super => 55,
        Shift => 56,
        CapsLock => 57,
        Alt => 58,
        Ctrl => 59,
        RShift => 60,
        RAlt => 61,
        RCtrl => 62,
        F17 => 64,
        VolumeUp => 72,
        VolumeDown => 73,
        VolumeMute => 74,
        F18 => 79,
        F19 => 80,
        F20 => 90,
        F5 => 96,
        F6 => 97,
        F7 => 98,
        F3 => 99,
        F8 => 100,
        F9 => 101,
        F11 => 103,
        F13 => 105,
        F16 => 106,
        F14 => 107,
        F10 => 109,
        F12 => 111,
        F15 => 113,
        Insert => 114,
        Home => 115,
        PageUp => 116,
        Delete => 117,
        F4 => 118,
        End => 119,
        F2 => 120,
        PageDown => 121,
        F1 => 122,
        Left => 123,
        Right => 124,
        Down => 125,
        Up => 126,
        // No direct equivalents; nearest useful keys.
        PrintScreen => 105,
        ScrollLock => 107,
        Pause => 113,
        Menu => 110,
        F21 | F22 | F23 | F24 => 106,
        MediaNext | MediaPrev | MediaStop | MediaPlayPause => 0xFFFF,
    }
}

impl CgInput {
    pub fn new() -> Result<Self> {
        source()?;
        Ok(Self { down: None, mods: CGEventFlags::CGEventFlagNull })
    }

    pub fn key(&mut self, key: Key, down: bool) -> Result<()> {
        let c = code(key);
        if c == 0xFFFF {
            return Err(PlatformError::Unsupported("media keys on macOS"));
        }
        if let Some(f) = flag(key) {
            self.mods.set(f, down);
        }
        let e = CGEvent::new_keyboard_event(source()?, c, down)
            .map_err(|_| PlatformError::Other("key event".into()))?;
        e.set_flags(self.mods);
        e.post(CGEventTapLocation::HID);
        Ok(())
    }

    pub fn type_text(&mut self, text: &str) -> Result<()> {
        for ch in text.chars() {
            for down in [true, false] {
                let e = CGEvent::new_keyboard_event(source()?, 0, down)
                    .map_err(|_| PlatformError::Other("key event".into()))?;
                e.set_string(&ch.to_string());
                e.post(CGEventTapLocation::HID);
            }
        }
        Ok(())
    }

    fn pos() -> Result<CGPoint> {
        Ok(CGEvent::new(source()?)
            .map_err(|_| PlatformError::Other("event".into()))?
            .location())
    }

    pub fn mouse_move(&mut self, dx: i32, dy: i32) -> Result<()> {
        let p = Self::pos()?;
        let to = CGPoint::new(p.x + dx as f64, p.y + dy as f64);
        let (ty, btn) = match self.down {
            Some(MouseButton::Left) => (CGEventType::LeftMouseDragged, CGMouseButton::Left),
            Some(MouseButton::Right) => (CGEventType::RightMouseDragged, CGMouseButton::Right),
            _ => (CGEventType::MouseMoved, CGMouseButton::Left),
        };
        CGEvent::new_mouse_event(source()?, ty, to, btn)
            .map_err(|_| PlatformError::Other("mouse event".into()))?
            .post(CGEventTapLocation::HID);
        Ok(())
    }

    pub fn mouse_button(&mut self, button: MouseButton, down: bool) -> Result<()> {
        let (ty, btn) = match (button, down) {
            (MouseButton::Left, true) => (CGEventType::LeftMouseDown, CGMouseButton::Left),
            (MouseButton::Left, false) => (CGEventType::LeftMouseUp, CGMouseButton::Left),
            (MouseButton::Right, true) => (CGEventType::RightMouseDown, CGMouseButton::Right),
            (MouseButton::Right, false) => (CGEventType::RightMouseUp, CGMouseButton::Right),
            (MouseButton::Middle, true) => (CGEventType::OtherMouseDown, CGMouseButton::Center),
            (MouseButton::Middle, false) => (CGEventType::OtherMouseUp, CGMouseButton::Center),
        };
        self.down = down.then_some(button);
        CGEvent::new_mouse_event(source()?, ty, Self::pos()?, btn)
            .map_err(|_| PlatformError::Other("mouse event".into()))?
            .post(CGEventTapLocation::HID);
        Ok(())
    }

    pub fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        CGEvent::new_scroll_event(source()?, ScrollEventUnit::LINE, 2, dy, dx, 0)
            .map_err(|_| PlatformError::Other("scroll event".into()))?
            .post(CGEventTapLocation::HID);
        Ok(())
    }
}
