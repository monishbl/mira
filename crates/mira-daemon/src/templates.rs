//! Starter home screens: Streaming, Coding, Music, Gaming. Applying one
//! replaces the tiles of the home screen (page `home`, else the first one)
//! of a device form's layout. The whole layout is saved first
//! (`layout-backup-<form>.json` next to the config), so it can be undone,
//! even after a restart; undoing swaps the backup back in and keeps what it
//! replaced, so undo can be undone too.
//!
//! The phone lists them from the `templates` feed (Settings → Home screen)
//! and applies one with a feed tap `apply:<id>@<form>` / `undo@<form>`; the
//! admin panel uses `/api/templates`.

use crate::catalog::Item;
use crate::config::{Config, LayoutCfg, PageCfg, TileCfg};
use crate::hub::Hub;
use anyhow::{Context, Result, anyhow, bail};
use mira_proto::{Feed, FeedItem};
use std::path::PathBuf;
use std::sync::Arc;

pub struct Template {
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    /// Catalog ids (first one this PC offers wins) at x, y, w, h on an 8×4
    /// grid. Other grid sizes place them in order where they fit.
    tiles: &'static [(&'static [&'static str], u8, u8, u8, u8)],
}

pub const TEMPLATES: &[Template] = &[
    Template {
        id: "streaming",
        name: "Streaming",
        about: "Mixer, go live / record, scenes or chat",
        tiles: &[
            (&["mixer"], 0, 0, 4, 4),
            (&["obs:stream", "discord:mute"], 4, 0, 1, 1),
            (&["obs:record", "discord:deafen"], 5, 0, 1, 1),
            (&["obs:pause", "screenshot"], 6, 0, 1, 1),
            (&["obs:virtualcam", "play_pause"], 7, 0, 1, 1),
            (&["feed:obs:scenes:4x3", "feed:twitch:chat:4x4", "notifications"], 4, 1, 4, 3),
        ],
    },
    Template {
        id: "coding",
        name: "Coding",
        about: "Smart Stack, AI sessions, PRs & checks, CPU",
        tiles: &[
            (&["smart_stack"], 0, 0, 4, 4),
            (&["feed:github:4x4", "ai_usage", "notifications"], 4, 0, 4, 2),
            (&["cpu"], 4, 2, 2, 2),
            (&["microphone"], 6, 2, 1, 2),
            (&["speaker"], 7, 2, 1, 2),
        ],
    },
    Template {
        id: "music",
        name: "Music",
        about: "Now playing, lyrics, up next, controls",
        tiles: &[
            (&["now_playing"], 0, 0, 4, 4),
            (&["music_lyrics", "music_viz"], 4, 0, 4, 2),
            (&["feed:queue:4x4", "music_upnext", "music_vinyl"], 4, 2, 2, 2),
            (&["controls"], 6, 2, 2, 2),
        ],
    },
    Template {
        id: "gaming",
        name: "Gaming",
        about: "Temperatures, GPU, fans, batteries, Discord",
        tiles: &[
            (&["temps"], 0, 0, 4, 2),
            (&["peripherals"], 0, 2, 4, 2),
            (&["gpu", "cpu"], 4, 0, 2, 2),
            (&["fans", "cpu_temp"], 6, 0, 2, 2),
            (&["discord:mute"], 4, 2, 1, 1),
            (&["discord:deafen"], 5, 2, 1, 1),
            (&["screenshot"], 4, 3, 1, 1),
            (&["play_pause"], 5, 3, 1, 1),
            (&["microphone"], 6, 2, 1, 2),
            (&["speaker"], 7, 2, 1, 2),
        ],
    },
];

fn backup_path(hub: &Hub, form: &str) -> PathBuf {
    hub.config_path.with_file_name(format!("layout-backup-{form}.json"))
}

/// Where a form's edits go (as for layout edits): phones and tablets get
/// their own layout; others share the one they fall back to.
fn layout_key(cfg: &Config, form: &str) -> String {
    if crate::config::FORMS.contains(&form) { form.to_string() } else { cfg.layout_for(form).0.to_string() }
}

/// The home screen's tiles for `t` on `layout`, from what `catalog` offers.
pub fn build(t: &Template, layout: &LayoutCfg, catalog: &[Item]) -> Vec<TileCfg> {
    let home = layout.pages.iter().position(|p| p.id == "home").unwrap_or(0);
    let taken: std::collections::HashSet<&str> = layout
        .pages
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != home)
        .flat_map(|(_, p)| p.tiles.iter().map(|t| t.id.as_str()))
        .collect();
    let exact = layout.cols == 8 && layout.rows == 4;
    let mut page = PageCfg { id: String::new(), name: String::new(), apps: vec![], tiles: vec![], parent: None };
    for (n, (ids, x, y, w, h)) in t.tiles.iter().enumerate() {
        let Some(item) = ids.iter().find_map(|id| catalog.iter().find(|i| i.id == *id)) else { continue };
        let (w, h) = ((*w).min(layout.cols), (*h).min(layout.rows));
        let spot = if exact { Some((*x, *y)) } else { layout.free_spot(&page, w, h) };
        let Some((x, y)) = spot else { continue };
        let mut id = format!("{}-{n}", t.id);
        while taken.contains(id.as_str()) {
            id.push('x');
        }
        page.tiles.push(TileCfg { id, x, y, w, h, ..item.tile.clone() });
    }
    page.tiles
}

/// Applies template `id` to `form`'s home screen, keeping a backup.
pub fn apply(hub: &Hub, id: &str, form: &str) -> Result<()> {
    let t = TEMPLATES.iter().find(|t| t.id == id).ok_or_else(|| anyhow!("no template `{id}`"))?;
    let catalog = crate::catalog::all(hub);
    let mut cfg = (**hub.config.borrow()).clone();
    let key = layout_key(&cfg, form);
    let before = cfg.layouts[cfg.layout_for(form).0].clone();
    let mut layout = before.clone();
    let tiles = build(t, &layout, &catalog);
    if tiles.is_empty() {
        bail!("nothing from “{}” fits this layout", t.name);
    }
    let home = layout.pages.iter().position(|p| p.id == "home").unwrap_or(0);
    let page = layout.pages.get_mut(home).ok_or_else(|| anyhow!("the layout has no screens"))?;
    page.tiles = tiles;
    std::fs::write(backup_path(hub, &key), serde_json::to_vec_pretty(&before)?).context("saving the layout backup")?;
    cfg.layouts.insert(key, layout);
    hub.replace_config(cfg)?;
    refresh_feed(hub);
    Ok(())
}

/// Puts the layout from before the last template back (and keeps the
/// current one as the backup).
pub fn undo(hub: &Hub, form: &str) -> Result<()> {
    let mut cfg = (**hub.config.borrow()).clone();
    let key = layout_key(&cfg, form);
    let path = backup_path(hub, &key);
    let text = std::fs::read(&path).map_err(|_| anyhow!("no template to undo"))?;
    let back: LayoutCfg = serde_json::from_slice(&text).context("the layout backup is damaged")?;
    back.validate().map_err(|e| anyhow!("the layout backup is invalid: {e}"))?;
    let now = cfg.layouts[cfg.layout_for(form).0].clone();
    cfg.layouts.insert(key, back);
    hub.replace_config(cfg)?;
    std::fs::write(&path, serde_json::to_vec_pretty(&now)?)?;
    refresh_feed(hub);
    Ok(())
}

pub fn has_backup(hub: &Hub, form: &str) -> bool {
    let key = layout_key(&hub.config.borrow(), form);
    backup_path(hub, &key).exists()
}

/// The `templates` feed: one item per template (tap `apply:<id>`; the
/// phone adds `@<form>`), then undo when a backup exists.
fn refresh_feed(hub: &Hub) {
    let mut items: Vec<FeedItem> = TEMPLATES
        .iter()
        .map(|t| FeedItem { title: t.name.into(), sub: t.about.into(), tap: Some(format!("apply:{}", t.id)), ..Default::default() })
        .collect();
    if crate::config::FORMS.iter().any(|f| has_backup(hub, f)) {
        items.push(FeedItem {
            title: "Undo last template".into(),
            sub: "Bring back the home screen from before".into(),
            tap: Some("undo".into()),
            accent: "orange".into(),
            ..Default::default()
        });
    }
    hub.set_feed("templates", Feed { title: "Templates".into(), status: String::new(), items });
}

pub fn spawn(hub: Arc<Hub>) {
    refresh_feed(&hub);
    let h = hub.clone();
    hub.on_feed_tap(
        "templates",
        Arc::new(move |tap| {
            let h = h.clone();
            Box::pin(async move {
                let (what, form) = tap.split_once('@').unwrap_or((tap.as_str(), "phone"));
                match what.strip_prefix("apply:") {
                    Some(id) => apply(&h, id, form)?,
                    None if what == "undo" => undo(&h, form)?,
                    None => bail!("unknown template action"),
                }
                h.toast(if what == "undo" { "Home screen restored" } else { "Template applied · undo in Settings" });
                Ok(())
            })
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_template_fills_an_8x4_home_without_overlaps() {
        let catalog = crate::catalog::items();
        let cfg = Config::starter();
        let layout = &cfg.layouts["phone"];
        for t in TEMPLATES {
            let tiles = build(t, layout, &catalog);
            assert!(tiles.len() >= 3, "{} has {} tiles", t.id, tiles.len());
            let mut l = layout.clone();
            let home = l.pages.iter().position(|p| p.id == "home").unwrap_or(0);
            l.pages[home].tiles = tiles;
            l.validate().unwrap_or_else(|e| panic!("{}: {e}", t.id));
        }
    }

    #[test]
    fn other_grids_place_what_fits() {
        let catalog = crate::catalog::items();
        let mut cfg = Config::starter();
        let l = cfg.layouts.get_mut("phone").unwrap();
        l.cols = 5;
        l.rows = 3;
        for p in &mut l.pages {
            p.tiles.retain(|t| t.x + t.w <= 5 && t.y + t.h <= 3);
        }
        for t in TEMPLATES {
            let mut l2 = l.clone();
            let home = l2.pages.iter().position(|p| p.id == "home").unwrap_or(0);
            l2.pages[home].tiles = build(t, l, &catalog);
            assert!(!l2.pages[home].tiles.is_empty(), "{}", t.id);
            l2.validate().unwrap_or_else(|e| panic!("{}: {e}", t.id));
        }
    }
}
