//! Keyboard and mouse injection (A2 hotkeys/macros, A7 touchpad).
//!
//! Linux: a virtual uinput device, so it works on any compositor (Hyprland,
//! KDE, GNOME, X11) and in games. Text typing assumes a US layout for now.
//! Windows: `SendInput`; text is sent as Unicode, so any layout works.

use crate::Result;
use crate::keys::{Combo, Key};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

pub struct Input {
    #[cfg(target_os = "linux")]
    imp: crate::linux::input::Uinput,
    #[cfg(windows)]
    imp: crate::windows::input::Win32Input,
    #[cfg(target_os = "macos")]
    imp: crate::mac::input::CgInput,
}

impl Input {
    pub fn new() -> Result<Self> {
        #[cfg(target_os = "linux")]
        return Ok(Self {
            imp: crate::linux::input::Uinput::new()?,
        });
        #[cfg(windows)]
        return Ok(Self {
            imp: crate::windows::input::Win32Input,
        });
        #[cfg(target_os = "macos")]
        return Ok(Self {
            imp: crate::mac::input::CgInput::new()?,
        });
        #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
        Err(crate::PlatformError::Unsupported("input"))
    }

    pub fn key(&mut self, key: Key, down: bool) -> Result<()> {
        self.imp.key(key, down)
    }

    /// Press every key in order, release in reverse.
    pub fn combo(&mut self, combo: &Combo) -> Result<()> {
        for k in &combo.0 {
            self.key(*k, true)?;
        }
        std::thread::sleep(Duration::from_millis(8));
        for k in combo.0.iter().rev() {
            self.key(*k, false)?;
        }
        Ok(())
    }

    pub fn type_text(&mut self, text: &str) -> Result<()> {
        self.imp.type_text(text)
    }

    pub fn mouse_move(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.imp.mouse_move(dx, dy)
    }

    pub fn mouse_button(&mut self, button: MouseButton, down: bool) -> Result<()> {
        self.imp.mouse_button(button, down)
    }

    /// Positive `dy` scrolls up, positive `dx` scrolls right. Units are wheel notches.
    pub fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.imp.scroll(dx, dy)
    }
}
