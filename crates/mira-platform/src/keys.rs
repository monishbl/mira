//! Key names, combos ("ctrl+shift+t") and the Linux evdev / Windows VK
//! mapping, all generated from one table.

use std::fmt;
use std::str::FromStr;

macro_rules! keys {
    ($( $variant:ident [$($name:literal),+] $evdev:ident $vk:literal; )*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Key { $($variant),* }

        impl Key {
            pub fn from_name(s: &str) -> Option<Key> {
                match s.to_ascii_lowercase().as_str() {
                    $( $($name)|+ => Some(Key::$variant), )*
                    _ => None,
                }
            }

            /// Canonical (first) name.
            pub fn name(self) -> &'static str {
                match self { $( Key::$variant => [$($name),+][0], )* }
            }

            #[cfg(target_os = "linux")]
            pub(crate) fn evdev(self) -> evdev::KeyCode {
                match self { $( Key::$variant => evdev::KeyCode::$evdev, )* }
            }

            #[cfg(windows)]
            pub(crate) fn vk(self) -> u16 {
                match self { $( Key::$variant => $vk, )* }
            }

            pub const ALL: &'static [Key] = &[$(Key::$variant),*];
        }
    };
}

keys! {
    Ctrl ["ctrl", "control", "lctrl"] KEY_LEFTCTRL 0xA2;
    Shift ["shift", "lshift"] KEY_LEFTSHIFT 0xA0;
    Alt ["alt", "lalt", "option"] KEY_LEFTALT 0xA4;
    Super ["super", "win", "meta", "cmd", "lsuper"] KEY_LEFTMETA 0x5B;
    RCtrl ["rctrl"] KEY_RIGHTCTRL 0xA3;
    RShift ["rshift"] KEY_RIGHTSHIFT 0xA1;
    RAlt ["ralt", "altgr"] KEY_RIGHTALT 0xA5;
    A ["a"] KEY_A 0x41; B ["b"] KEY_B 0x42; C ["c"] KEY_C 0x43; D ["d"] KEY_D 0x44;
    E ["e"] KEY_E 0x45; F ["f"] KEY_F 0x46; G ["g"] KEY_G 0x47; H ["h"] KEY_H 0x48;
    I ["i"] KEY_I 0x49; J ["j"] KEY_J 0x4A; K ["k"] KEY_K 0x4B; L ["l"] KEY_L 0x4C;
    M ["m"] KEY_M 0x4D; N ["n"] KEY_N 0x4E; O ["o"] KEY_O 0x4F; P ["p"] KEY_P 0x50;
    Q ["q"] KEY_Q 0x51; R ["r"] KEY_R 0x52; S ["s"] KEY_S 0x53; T ["t"] KEY_T 0x54;
    U ["u"] KEY_U 0x55; V ["v"] KEY_V 0x56; W ["w"] KEY_W 0x57; X ["x"] KEY_X 0x58;
    Y ["y"] KEY_Y 0x59; Z ["z"] KEY_Z 0x5A;
    N0 ["0"] KEY_0 0x30; N1 ["1"] KEY_1 0x31; N2 ["2"] KEY_2 0x32; N3 ["3"] KEY_3 0x33;
    N4 ["4"] KEY_4 0x34; N5 ["5"] KEY_5 0x35; N6 ["6"] KEY_6 0x36; N7 ["7"] KEY_7 0x37;
    N8 ["8"] KEY_8 0x38; N9 ["9"] KEY_9 0x39;
    F1 ["f1"] KEY_F1 0x70; F2 ["f2"] KEY_F2 0x71; F3 ["f3"] KEY_F3 0x72; F4 ["f4"] KEY_F4 0x73;
    F5 ["f5"] KEY_F5 0x74; F6 ["f6"] KEY_F6 0x75; F7 ["f7"] KEY_F7 0x76; F8 ["f8"] KEY_F8 0x77;
    F9 ["f9"] KEY_F9 0x78; F10 ["f10"] KEY_F10 0x79; F11 ["f11"] KEY_F11 0x7A; F12 ["f12"] KEY_F12 0x7B;
    F13 ["f13"] KEY_F13 0x7C; F14 ["f14"] KEY_F14 0x7D; F15 ["f15"] KEY_F15 0x7E; F16 ["f16"] KEY_F16 0x7F;
    F17 ["f17"] KEY_F17 0x80; F18 ["f18"] KEY_F18 0x81; F19 ["f19"] KEY_F19 0x82; F20 ["f20"] KEY_F20 0x83;
    F21 ["f21"] KEY_F21 0x84; F22 ["f22"] KEY_F22 0x85; F23 ["f23"] KEY_F23 0x86; F24 ["f24"] KEY_F24 0x87;
    Enter ["enter", "return"] KEY_ENTER 0x0D;
    Escape ["esc", "escape"] KEY_ESC 0x1B;
    Tab ["tab"] KEY_TAB 0x09;
    Space ["space"] KEY_SPACE 0x20;
    Backspace ["backspace"] KEY_BACKSPACE 0x08;
    Delete ["delete", "del"] KEY_DELETE 0x2E;
    Insert ["insert", "ins"] KEY_INSERT 0x2D;
    Home ["home"] KEY_HOME 0x24;
    End ["end"] KEY_END 0x23;
    PageUp ["pageup", "pgup"] KEY_PAGEUP 0x21;
    PageDown ["pagedown", "pgdn"] KEY_PAGEDOWN 0x22;
    Left ["left"] KEY_LEFT 0x25;
    Up ["up"] KEY_UP 0x26;
    Right ["right"] KEY_RIGHT 0x27;
    Down ["down"] KEY_DOWN 0x28;
    Minus ["minus", "-"] KEY_MINUS 0xBD;
    Equal ["equal", "="] KEY_EQUAL 0xBB;
    LeftBracket ["[", "lbracket"] KEY_LEFTBRACE 0xDB;
    RightBracket ["]", "rbracket"] KEY_RIGHTBRACE 0xDD;
    Backslash ["backslash", "\\"] KEY_BACKSLASH 0xDC;
    Semicolon ["semicolon", ";"] KEY_SEMICOLON 0xBA;
    Apostrophe ["apostrophe", "'"] KEY_APOSTROPHE 0xDE;
    Grave ["grave", "`"] KEY_GRAVE 0xC0;
    Comma ["comma", ","] KEY_COMMA 0xBC;
    Period ["period", "."] KEY_DOT 0xBE;
    Slash ["slash", "/"] KEY_SLASH 0xBF;
    CapsLock ["capslock"] KEY_CAPSLOCK 0x14;
    PrintScreen ["printscreen", "print", "prtsc"] KEY_SYSRQ 0x2C;
    ScrollLock ["scrolllock"] KEY_SCROLLLOCK 0x91;
    Pause ["pause"] KEY_PAUSE 0x13;
    Menu ["menu", "apps"] KEY_COMPOSE 0x5D;
    VolumeMute ["volumemute", "mute"] KEY_MUTE 0xAD;
    VolumeDown ["volumedown"] KEY_VOLUMEDOWN 0xAE;
    VolumeUp ["volumeup"] KEY_VOLUMEUP 0xAF;
    MediaNext ["medianext", "next"] KEY_NEXTSONG 0xB0;
    MediaPrev ["mediaprev", "prev"] KEY_PREVIOUSSONG 0xB1;
    MediaStop ["mediastop"] KEY_STOPCD 0xB2;
    MediaPlayPause ["mediaplaypause", "playpause"] KEY_PLAYPAUSE 0xB3;
}

impl Key {
    pub fn is_modifier(self) -> bool {
        matches!(
            self,
            Key::Ctrl | Key::Shift | Key::Alt | Key::Super | Key::RCtrl | Key::RShift | Key::RAlt
        )
    }

    /// US-layout key + shift for a character (Linux text typing).
    pub fn for_char(c: char) -> Option<(Key, bool)> {
        let lower = c.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || c.is_ascii_digit() {
            return Key::from_name(&lower.to_string()).map(|k| (k, c.is_ascii_uppercase()));
        }
        let (k, shift) = match c {
            ' ' => (Key::Space, false),
            '\n' => (Key::Enter, false),
            '\t' => (Key::Tab, false),
            '-' => (Key::Minus, false),
            '_' => (Key::Minus, true),
            '=' => (Key::Equal, false),
            '+' => (Key::Equal, true),
            '[' => (Key::LeftBracket, false),
            '{' => (Key::LeftBracket, true),
            ']' => (Key::RightBracket, false),
            '}' => (Key::RightBracket, true),
            '\\' => (Key::Backslash, false),
            '|' => (Key::Backslash, true),
            ';' => (Key::Semicolon, false),
            ':' => (Key::Semicolon, true),
            '\'' => (Key::Apostrophe, false),
            '"' => (Key::Apostrophe, true),
            '`' => (Key::Grave, false),
            '~' => (Key::Grave, true),
            ',' => (Key::Comma, false),
            '<' => (Key::Comma, true),
            '.' => (Key::Period, false),
            '>' => (Key::Period, true),
            '/' => (Key::Slash, false),
            '?' => (Key::Slash, true),
            '!' => (Key::N1, true),
            '@' => (Key::N2, true),
            '#' => (Key::N3, true),
            '$' => (Key::N4, true),
            '%' => (Key::N5, true),
            '^' => (Key::N6, true),
            '&' => (Key::N7, true),
            '*' => (Key::N8, true),
            '(' => (Key::N9, true),
            ')' => (Key::N0, true),
            _ => return None,
        };
        Some((k, shift))
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A key combination like `ctrl+shift+t`: modifiers held, last key tapped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Combo(pub Vec<Key>);

impl FromStr for Combo {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let keys = s
            .split('+')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|p| Key::from_name(p).ok_or_else(|| format!("unknown key `{p}`")))
            .collect::<Result<Vec<_>, _>>()?;
        // A literal "+" key: "ctrl++" -> [ctrl, equal+shift] isn't supported; use "equal".
        if keys.is_empty() {
            return Err("empty key combo".into());
        }
        Ok(Combo(keys))
    }
}

impl fmt::Display for Combo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<_> = self.0.iter().map(|k| k.name()).collect();
        f.write_str(&names.join("+"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_combos() {
        let c: Combo = "Ctrl+Shift+Esc".parse().unwrap();
        assert_eq!(c.0, vec![Key::Ctrl, Key::Shift, Key::Escape]);
        assert_eq!(c.to_string(), "ctrl+shift+esc");
        assert!("ctrl+nope".parse::<Combo>().is_err());
        assert!("".parse::<Combo>().is_err());
    }

    #[test]
    fn names_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for k in Key::ALL {
            assert_eq!(Key::from_name(k.name()), Some(*k), "{k:?}");
            assert!(seen.insert(k.name()));
        }
    }

    #[test]
    fn chars_map() {
        assert_eq!(Key::for_char('A'), Some((Key::A, true)));
        assert_eq!(Key::for_char('?'), Some((Key::Slash, true)));
        assert_eq!(Key::for_char('é'), None);
    }
}
