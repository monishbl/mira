//! PC hotkeys for the soundboard, one API on every OS. Hyprland's binds
//! the daemon adds itself; everywhere else this module binds them:
//!
//! - **Sway**: runtime `bindsym` over IPC (gone after a config reload,
//!   then added again; the user's config file is never edited). Combos the
//!   config already binds are skipped.
//! - **KDE Plasma**: global shortcuts registered with `kglobalaccel` under
//!   a "Mira" component (they show in System Settings → Shortcuts while
//!   registered); a press runs the command. Combos another shortcut owns
//!   are refused by kglobalaccel and reported.
//! - **GNOME**: custom keyboard shortcuts in GNOME Settings (`gsettings`),
//!   only when the user switched that on in the admin panel: it changes
//!   the user's settings and stays after Mira exits.
//! - **Windows**: `RegisterHotKey` on a thread of Mira's own. Presses
//!   don't run the bind's command: they come back as the bind's id from
//!   [presses] and the daemon plays the clip itself.
//! - i3, other X11 and Wayland desktops, macOS: none (bind `mirad sound
//!   <clip>` in the desktop's own shortcut settings).

use std::collections::HashMap;
use tokio::sync::broadcast;

/// Modifiers and a key. `key` is as the daemon's combo reader writes it:
/// a lowercase letter or digit, `F1`…`F24`, `Return`, `space`, `Tab`,
/// `Escape`, `Home`, `End`, `Insert`, `Delete`, `Pause`, `kp_*`, `xf86*`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct Combo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub logo: bool,
    pub key: String,
}

/// XF86 keysyms by their lowercase names (GTK wants the exact case), with
/// the Qt key code KDE uses.
const XF86: &[(&str, i32)] = &[
    ("XF86AudioPlay", 0x0100_0080),
    ("XF86AudioStop", 0x0100_0081),
    ("XF86AudioPrev", 0x0100_0082),
    ("XF86AudioNext", 0x0100_0083),
    ("XF86AudioPause", 0x0100_0085),
    ("XF86AudioLowerVolume", 0x0100_0070),
    ("XF86AudioMute", 0x0100_0071),
    ("XF86AudioRaiseVolume", 0x0100_0072),
    ("XF86AudioMicMute", 0x0100_0113),
    ("XF86AudioRecord", 0x0100_0084),
    ("XF86Tools", 0),
    ("XF86Calculator", 0x0100_00cb),
    ("XF86Mail", 0x0100_00a0),
    ("XF86HomePage", 0x0100_0090),
    ("XF86Search", 0x0100_0092),
    ("XF86Favorites", 0x0100_0091),
    ("XF86Launch0", 0x0100_00a2),
    ("XF86Launch1", 0x0100_00a3),
    ("XF86Launch2", 0x0100_00a4),
    ("XF86Launch3", 0x0100_00a5),
    ("XF86Launch4", 0x0100_00a6),
    ("XF86Launch5", 0x0100_00a7),
    ("XF86Launch6", 0x0100_00a8),
    ("XF86Launch7", 0x0100_00a9),
    ("XF86Launch8", 0x0100_00aa),
    ("XF86Launch9", 0x0100_00ab),
];

impl Combo {
    /// From a modifier mask (shift 1, ctrl 4, alt 8, super 64: Hyprland's
    /// bits) and a key.
    pub fn from_mask(mask: u32, key: &str) -> Combo {
        Combo { shift: mask & 1 != 0, ctrl: mask & 4 != 0, alt: mask & 8 != 0, logo: mask & 64 != 0, key: key.to_string() }
    }

    /// The keysym name with its proper case ("KP_Add", "XF86AudioPlay").
    pub fn keysym(&self) -> Option<String> {
        let k = self.key.as_str();
        if k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        let low = k.to_lowercase();
        if let Some(rest) = low.strip_prefix("kp_") {
            let mut c = rest.chars();
            let first = c.next()?;
            return Some(format!("KP_{}{}", first.to_ascii_uppercase(), c.as_str()));
        }
        if low.starts_with("xf86") {
            return XF86.iter().find(|(n, _)| n.to_lowercase() == low).map(|(n, _)| n.to_string());
        }
        Some(k.to_string())
    }

    /// Lowercase, modifiers sorted ("alt+ctrl+1"), for comparing combos
    /// written in different syntaxes.
    pub fn norm(&self) -> String {
        let mut v: Vec<&str> = Vec::new();
        if self.alt {
            v.push("alt");
        }
        if self.ctrl {
            v.push("ctrl");
        }
        if self.shift {
            v.push("shift");
        }
        if self.logo {
            v.push("super");
        }
        let k = self.key.to_lowercase();
        v.push(&k);
        v.join("+")
    }

    /// Sway's `bindsym` form: `Ctrl+Mod1+Shift+Mod4+1`.
    pub fn sway(&self) -> Option<String> {
        let mut v: Vec<String> = Vec::new();
        for (on, m) in [(self.ctrl, "Ctrl"), (self.alt, "Mod1"), (self.shift, "Shift"), (self.logo, "Mod4")] {
            if on {
                v.push(m.into());
            }
        }
        v.push(self.keysym()?);
        Some(v.join("+"))
    }

    /// Plain text ("ctrl+alt+shift+super+f5"), as `crate::keys::Combo`
    /// parses it (Windows hotkeys).
    pub fn text(&self) -> String {
        let mut v: Vec<String> = Vec::new();
        for (on, m) in [(self.ctrl, "ctrl"), (self.alt, "alt"), (self.shift, "shift"), (self.logo, "super")] {
            if on {
                v.push(m.into());
            }
        }
        v.push(self.key.to_lowercase());
        v.join("+")
    }

    /// GTK accelerator: `<Control><Alt>1`.
    pub fn gtk(&self) -> Option<String> {
        let mut s = String::new();
        for (on, m) in [(self.ctrl, "<Control>"), (self.alt, "<Alt>"), (self.shift, "<Shift>"), (self.logo, "<Super>")] {
            if on {
                s.push_str(m);
            }
        }
        s.push_str(&self.keysym()?);
        Some(s)
    }

    /// Qt key code with modifiers (what kglobalaccel stores).
    pub fn qt(&self) -> Option<i32> {
        const KEYPAD: i32 = 0x2000_0000;
        let k = self.key.as_str();
        let low = k.to_lowercase();
        let key = if k.len() == 1 && k.chars().all(|c| c.is_ascii_alphanumeric()) {
            k.to_ascii_uppercase().chars().next()? as i32
        } else if let Some(n) = k.strip_prefix('F').and_then(|n| n.parse::<i32>().ok()).filter(|n| (1..=35).contains(n)) {
            0x0100_0030 + n - 1
        } else if let Some(rest) = low.strip_prefix("kp_") {
            KEYPAD
                | match rest {
                    "add" => '+' as i32,
                    "subtract" => '-' as i32,
                    "multiply" => '*' as i32,
                    "divide" => '/' as i32,
                    "decimal" => '.' as i32,
                    "enter" => 0x0100_0005,
                    d if d.len() == 1 && d.chars().all(|c| c.is_ascii_digit()) => d.chars().next()? as i32,
                    _ => return None,
                }
        } else if low.starts_with("xf86") {
            XF86.iter().find(|(n, _)| n.to_lowercase() == low).map(|x| x.1).filter(|c| *c != 0)?
        } else {
            match low.as_str() {
                "return" => 0x0100_0004,
                "space" => 0x20,
                "tab" => 0x0100_0001,
                "escape" => 0x0100_0000,
                "home" => 0x0100_0010,
                "end" => 0x0100_0011,
                "insert" => 0x0100_0006,
                "delete" => 0x0100_0007,
                "pause" => 0x0100_0008,
                _ => return None,
            }
        };
        let mut m = 0;
        for (on, bit) in [(self.shift, 0x0200_0000), (self.ctrl, 0x0400_0000), (self.alt, 0x0800_0000), (self.logo, 0x1000_0000)] {
            if on {
                m |= bit;
            }
        }
        Some(key | m)
    }
}

/// A hotkey Mira owns.
#[derive(Clone, Debug, PartialEq)]
pub struct Bind {
    /// Short id: lowercase letters, digits, `-` and `_` (e.g. "sound-horn").
    pub id: String,
    /// What people see in the desktop's shortcut settings.
    pub name: String,
    pub combo: Combo,
    /// The command a press runs.
    pub argv: Vec<String>,
}

/// Who binds hotkeys here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    /// The daemon's own Hyprland binds.
    Hyprland,
    Sway,
    Kde,
    /// Only when the user allows it (see [set]).
    Gnome,
    /// `RegisterHotKey`; presses come back through [presses].
    Windows,
    None,
}

impl Host {
    pub fn id(self) -> Option<&'static str> {
        Some(match self {
            Host::Hyprland => "hyprland",
            Host::Sway => "sway",
            Host::Kde => "kde",
            Host::Gnome => "gnome",
            Host::Windows => "windows",
            Host::None => return None,
        })
    }
}

pub fn host() -> Host {
    #[cfg(target_os = "linux")]
    {
        use crate::desktop::Compositor;
        match crate::desktop::compositor() {
            Compositor::Hyprland => Host::Hyprland,
            Compositor::Sway => Host::Sway,
            Compositor::Kde => Host::Kde,
            Compositor::Gnome => Host::Gnome,
            _ => Host::None,
        }
    }
    #[cfg(windows)]
    return Host::Windows;
    #[cfg(not(any(target_os = "linux", windows)))]
    Host::None
}

/// Does Mira register hotkeys itself and get their presses (see
/// [presses]), with no desktop involved? Windows.
pub fn supported() -> bool {
    host() == Host::Windows
}

/// Makes Mira's hotkeys exactly `binds` (Sway, KDE, Windows; GNOME only
/// with `allow_gnome`, else Mira's GNOME shortcuts are removed).
/// `reloaded`: the desktop dropped them (Sway reloaded its config).
/// Returns why a bind didn't take, by bind id.
pub async fn set(binds: Vec<Bind>, allow_gnome: bool, reloaded: bool) -> HashMap<String, String> {
    #[cfg(target_os = "linux")]
    return crate::linux::hotkeys::set(binds, allow_gnome, reloaded).await;
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (binds, allow_gnome, reloaded);
        HashMap::new()
    }
    #[cfg(windows)]
    {
        let _ = (allow_gnome, reloaded);
        win_set(binds).await
    }
}

/// Windows: registers each combo once (a second bind with the same combo
/// is refused), on the hotkey thread.
#[cfg(windows)]
async fn win_set(binds: Vec<Bind>) -> HashMap<String, String> {
    let mut errors = HashMap::new();
    let mut want: Vec<(String, String)> = Vec::new();
    for b in binds {
        let text = b.combo.text();
        if want.iter().any(|(_, t)| *t == text) {
            errors.insert(b.id, "another clip has the same hotkey".to_string());
        } else {
            want.push((b.id, text));
        }
    }
    let res = tokio::task::spawn_blocking(move || crate::windows::hotkeys::set(want)).await.unwrap_or_default();
    for (id, r) in res {
        if let Err(e) = r {
            errors.insert(id, e);
        }
    }
    errors
}

/// Removes the runtime hotkeys (daemon exit). GNOME's shortcuts stay:
/// they're settings the user chose to add.
pub async fn clear() {
    #[cfg(target_os = "linux")]
    crate::linux::hotkeys::clear().await;
    #[cfg(windows)]
    let _ = tokio::task::spawn_blocking(|| crate::windows::hotkeys::set(Vec::new())).await;
}

/// The ids of Mira's binds as they're pressed, where Mira gets the
/// presses itself instead of the desktop running the command (Windows).
/// None elsewhere.
pub fn presses() -> Option<broadcast::Receiver<String>> {
    #[cfg(windows)]
    return crate::windows::hotkeys::presses();
    #[cfg(not(windows))]
    None
}

/// Bumped when the desktop dropped the hotkeys (Sway config reloads).
pub fn reloads() -> Option<tokio::sync::watch::Receiver<u64>> {
    #[cfg(target_os = "linux")]
    return crate::linux::focus::sway_reloads();
    #[cfg(not(target_os = "linux"))]
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos_per_desktop() {
        let c = Combo::from_mask(4 | 8, "1");
        assert_eq!(c.sway().unwrap(), "Ctrl+Mod1+1");
        assert_eq!(c.gtk().unwrap(), "<Control><Alt>1");
        assert_eq!(c.qt().unwrap(), 0x0400_0000 | 0x0800_0000 | 0x31);
        assert_eq!(c.norm(), "alt+ctrl+1");
        assert_eq!(c.text(), "ctrl+alt+1");
        assert_eq!(Combo::from_mask(64 | 1, "Return").text(), "shift+super+return");
        let f = Combo::from_mask(64 | 1, "F5");
        assert_eq!(f.sway().unwrap(), "Shift+Mod4+F5");
        assert_eq!(f.qt().unwrap(), 0x1000_0000 | 0x0200_0000 | 0x0100_0034);
        let kp = Combo::from_mask(4, "kp_add");
        assert_eq!(kp.gtk().unwrap(), "<Control>KP_Add");
        assert_eq!(kp.qt().unwrap(), 0x0400_0000 | 0x2000_0000 | '+' as i32);
        let media = Combo::from_mask(0, "xf86audioplay");
        assert_eq!(media.gtk().unwrap(), "XF86AudioPlay");
        assert_eq!(media.qt().unwrap(), 0x0100_0080);
        assert_eq!(Combo::from_mask(4, "x").qt().unwrap(), 0x0400_0000 | 'X' as i32);
        assert_eq!(Combo::from_mask(0, "Return").qt().unwrap(), 0x0100_0004);
        // Unknown XF86 keys can't be named for GTK / Qt.
        assert_eq!(Combo::from_mask(0, "xf86nothing").gtk(), None);
        assert_eq!(Combo::from_mask(0, "a,b").sway(), None);
    }
}
