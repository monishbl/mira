//! On-disk configuration: pages, tiles and what each tile does.
//! Lives at ~/.config/mira/config.json (Windows: %APPDATA%\mira\config.json).

use mira_proto::{Layout, MediaCmd, Page, Tile, TileKind};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Config {
    #[serde(default = "default_cols")]
    pub cols: u8,
    #[serde(default = "default_rows")]
    pub rows: u8,
    pub pages: Vec<PageCfg>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PageCfg {
    pub id: String,
    pub name: String,
    pub tiles: Vec<TileCfg>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct TileCfg {
    pub id: String,
    pub x: u8,
    pub y: u8,
    #[serde(default = "one")]
    pub w: u8,
    #[serde(default = "one")]
    pub h: u8,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub icon: Option<String>,
    pub kind: TileKind,
    /// Live state source: `mute:<audio target>` (toggle lights up when
    /// muted) or `volume:<audio target>` (slider position + drag sets it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_press: Option<Action>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_release: Option<Action>,
    /// Toggles without `bind`: runs when switching off (`on_press` runs when switching on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off_press: Option<Action>,
}

/// Everything a tile can do. JSON: `{"type": "hotkey", "keys": "ctrl+shift+t"}`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    /// App path, `.desktop` file, file, folder or URL (`https://`, `spotify:`...).
    Launch {
        target: String,
        #[serde(default)]
        args: Vec<String>,
    },
    /// Key combo, e.g. `ctrl+shift+esc`.
    Hotkey {
        keys: String,
    },
    /// Types text.
    Type {
        text: String,
    },
    Delay {
        ms: u64,
    },
    /// Runs actions in order (macros, multi-actions).
    Multi {
        actions: Vec<Action>,
    },
    /// Set (`set`, 0..1) or nudge (`step`, e.g. -0.05) a volume.
    Volume {
        target: String,
        #[serde(default)]
        set: Option<f32>,
        #[serde(default)]
        step: Option<f32>,
    },
    /// `mute` omitted = toggle. Push-to-talk = on_press mute:false + on_release mute:true.
    Mute {
        target: String,
        #[serde(default)]
        mute: Option<bool>,
    },
    Media {
        cmd: MediaCmd,
    },
}

fn one() -> u8 {
    1
}
fn default_cols() -> u8 {
    5
}
fn default_rows() -> u8 {
    3
}

impl Config {
    pub fn path() -> PathBuf {
        directories::ProjectDirs::from("", "", "mira")
            .map(|d| d.config_dir().join("config.json"))
            .unwrap_or_else(|| PathBuf::from("mira-config.json"))
    }

    /// Loads the config, writing the starter config on first run.
    pub fn load_or_init(path: &Path) -> anyhow::Result<Self> {
        if path.exists() {
            let text = std::fs::read_to_string(path)?;
            let cfg: Config = serde_json::from_str(&text)?;
            cfg.validate().map_err(anyhow::Error::msg)?;
            return Ok(cfg);
        }
        let cfg = Self::starter();
        cfg.save(path)?;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(tmp, path)?; // atomic replace
        Ok(())
    }

    pub fn validate(&self) -> Result<(), String> {
        let mut ids = std::collections::HashSet::new();
        for p in &self.pages {
            for t in &p.tiles {
                if !ids.insert(&t.id) {
                    return Err(format!("duplicate tile id `{}`", t.id));
                }
                if t.w == 0 || t.h == 0 || t.x + t.w > self.cols || t.y + t.h > self.rows {
                    return Err(format!(
                        "tile `{}` is outside the {}x{} grid",
                        t.id, self.cols, self.rows
                    ));
                }
                for a in [&t.on_press, &t.on_release, &t.off_press]
                    .into_iter()
                    .flatten()
                {
                    validate_action(a).map_err(|e| format!("tile `{}`: {e}", t.id))?;
                }
            }
        }
        Ok(())
    }

    pub fn tile(&self, id: &str) -> Option<&TileCfg> {
        self.pages
            .iter()
            .flat_map(|p| &p.tiles)
            .find(|t| t.id == id)
    }

    pub fn tiles(&self) -> impl Iterator<Item = &TileCfg> {
        self.pages.iter().flat_map(|p| &p.tiles)
    }

    /// What the phone gets: layout only, no actions.
    pub fn layout(&self) -> Layout {
        Layout {
            cols: self.cols,
            rows: self.rows,
            pages: self
                .pages
                .iter()
                .map(|p| Page {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    tiles: p
                        .tiles
                        .iter()
                        .map(|t| Tile {
                            id: t.id.clone(),
                            x: t.x,
                            y: t.y,
                            w: t.w,
                            h: t.h,
                            label: t.label.clone(),
                            icon: t.icon.clone(),
                            kind: t.kind.clone(),
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    fn starter() -> Self {
        serde_json::from_str(include_str!("starter-config.json")).expect("starter config is valid")
    }
}

fn validate_action(a: &Action) -> Result<(), String> {
    match a {
        Action::Hotkey { keys } => keys.parse::<mira_platform::keys::Combo>().map(|_| ()),
        Action::Multi { actions } => actions.iter().try_for_each(validate_action),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_is_valid() {
        let c = Config::starter();
        c.validate().unwrap();
        assert!(!c.layout().pages.is_empty());
    }

    #[test]
    fn rejects_bad_hotkey_and_overlap_bounds() {
        let mut c = Config::starter();
        c.pages[0].tiles[0].on_press = Some(Action::Hotkey {
            keys: "ctrl+bogus".into(),
        });
        assert!(c.validate().is_err());
        let mut c = Config::starter();
        c.pages[0].tiles[0].x = 200;
        assert!(c.validate().is_err());
    }
}
