use crate::input::MouseButton;
use crate::keys::Key;
use crate::{PlatformError, Result};
use ::windows::Win32::UI::Input::KeyboardAndMouse::*;

pub struct Win32Input;

/// Keys that need KEYEVENTF_EXTENDEDKEY.
fn is_extended(vk: u16) -> bool {
    matches!(
        vk,
        0x21..=0x28 // PgUp PgDn End Home arrows
            | 0x2C | 0x2D | 0x2E // PrtSc Ins Del
            | 0x5B | 0x5C | 0x5D // Win keys, Apps
            | 0xA3 | 0xA5 // RCtrl RAlt
            | 0xAD..=0xB3 // volume + media
    )
}

fn send(inputs: &[INPUT]) -> Result<()> {
    let n = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if n as usize != inputs.len() {
        return Err(PlatformError::Other(
            "SendInput was blocked (the focused window may run as administrator)".into(),
        ));
    }
    Ok(())
}

fn kbd(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

impl Win32Input {
    pub fn key(&mut self, key: Key, down: bool) -> Result<()> {
        let vk = key.vk();
        let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
        let mut flags = KEYBD_EVENT_FLAGS(0);
        if !down {
            flags |= KEYEVENTF_KEYUP;
        }
        if is_extended(vk) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        send(&[kbd(vk, scan, flags)])
    }

    /// Unicode injection: independent of the keyboard layout.
    pub fn type_text(&mut self, text: &str) -> Result<()> {
        let mut inputs = Vec::new();
        for unit in text.encode_utf16() {
            inputs.push(kbd(0, unit, KEYEVENTF_UNICODE));
            inputs.push(kbd(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
        }
        for chunk in inputs.chunks(64) {
            send(chunk)?;
        }
        Ok(())
    }

    pub fn mouse_move(&mut self, dx: i32, dy: i32) -> Result<()> {
        send(&[mouse(dx, dy, 0, MOUSEEVENTF_MOVE)])
    }

    pub fn mouse_button(&mut self, button: MouseButton, down: bool) -> Result<()> {
        let flags = match (button, down) {
            (MouseButton::Left, true) => MOUSEEVENTF_LEFTDOWN,
            (MouseButton::Left, false) => MOUSEEVENTF_LEFTUP,
            (MouseButton::Right, true) => MOUSEEVENTF_RIGHTDOWN,
            (MouseButton::Right, false) => MOUSEEVENTF_RIGHTUP,
            (MouseButton::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
            (MouseButton::Middle, false) => MOUSEEVENTF_MIDDLEUP,
        };
        send(&[mouse(0, 0, 0, flags)])
    }

    pub fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        const WHEEL_DELTA: i32 = 120;
        let mut v = Vec::new();
        if dy != 0 {
            v.push(mouse(0, 0, dy * WHEEL_DELTA, MOUSEEVENTF_WHEEL));
        }
        if dx != 0 {
            v.push(mouse(0, 0, dx * WHEEL_DELTA, MOUSEEVENTF_HWHEEL));
        }
        if v.is_empty() { Ok(()) } else { send(&v) }
    }
}
