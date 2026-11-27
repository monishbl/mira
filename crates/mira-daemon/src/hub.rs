//! Shared daemon state: platform handles, config, toggle states, and the
//! action engine.

use crate::config::{Action, Config};
use anyhow::{Context, anyhow};
use futures::future::BoxFuture;
use mira_platform::audio::Audio;
use mira_platform::input::Input;
use mira_platform::keys::Combo;
use mira_platform::media::Media;
use mira_proto::{AudioState, SysStats, TileKind, TileState};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tracing::{info, warn};

pub struct Hub {
    pub config: watch::Sender<Arc<Config>>,
    pub config_path: PathBuf,
    pub audio: Option<Audio>,
    pub media: Option<Media>,
    pub stats: watch::Receiver<SysStats>,
    /// Internal on/off for toggles without a `bind`. Bumped on change.
    pub toggles: watch::Sender<HashMap<String, bool>>,
    input: Arc<Mutex<Option<Input>>>,
    pub http: reqwest::Client,
    /// Device-link URLs reachable over the network (empty without --lan).
    pub lan_urls: Vec<String>,
}

impl Hub {
    pub async fn start(config_path: PathBuf, lan_urls: Vec<String>) -> anyhow::Result<Arc<Self>> {
        let cfg = Config::load_or_init(&config_path)
            .with_context(|| format!("loading {}", config_path.display()))?;
        info!(path = %config_path.display(), "config loaded");

        let audio = match Audio::start().await {
            Ok(a) => Some(a),
            Err(e) => {
                warn!(%e, "audio control unavailable");
                None
            }
        };
        let media = match Media::start().await {
            Ok(m) => Some(m),
            Err(e) => {
                warn!(%e, "media control unavailable");
                None
            }
        };

        let (stats_tx, stats_rx) = watch::channel(SysStats::default());
        tokio::task::spawn_blocking(move || {
            let mut sampler = match mira_platform::stats::Sampler::new() {
                Ok(s) => s,
                Err(e) => {
                    warn!(%e, "system stats unavailable");
                    return;
                }
            };
            while !stats_tx.is_closed() {
                std::thread::sleep(Duration::from_secs(1));
                let _ = stats_tx.send(sampler.sample());
            }
        });

        Ok(Arc::new(Self {
            config: watch::Sender::new(Arc::new(cfg)),
            config_path,
            audio,
            media,
            stats: stats_rx,
            toggles: watch::Sender::new(HashMap::new()),
            input: Arc::new(Mutex::new(None)),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()?,
            lan_urls,
        }))
    }

    pub fn audio_state(&self) -> AudioState {
        self.audio
            .as_ref()
            .map(|a| a.state().borrow().clone())
            .unwrap_or_default()
    }

    /// Validates, saves and broadcasts a new config.
    pub fn replace_config(&self, cfg: Config) -> anyhow::Result<()> {
        cfg.validate().map_err(anyhow::Error::msg)?;
        cfg.save(&self.config_path)?;
        self.config.send_replace(Arc::new(cfg));
        info!("config updated");
        Ok(())
    }

    // ---- tile events -----------------------------------------------------

    pub async fn press(self: &Arc<Self>, tile_id: &str) {
        let cfg = self.config.borrow().clone();
        let Some(tile) = cfg.tile(tile_id) else {
            warn!(tile_id, "press on unknown tile");
            return;
        };
        let action = if tile.kind == TileKind::Toggle && tile.bind.is_none() {
            let mut now_on = false;
            self.toggles.send_modify(|t| {
                let e = t.entry(tile.id.clone()).or_default();
                *e = !*e;
                now_on = *e;
            });
            if now_on {
                tile.on_press.clone()
            } else {
                tile.off_press.clone().or(tile.on_press.clone())
            }
        } else {
            tile.on_press.clone()
        };
        if let Some(a) = action {
            self.spawn_action(tile_id.to_string(), a);
        }
    }

    pub async fn release(self: &Arc<Self>, tile_id: &str) {
        let cfg = self.config.borrow().clone();
        if let Some(a) = cfg.tile(tile_id).and_then(|t| t.on_release.clone()) {
            self.spawn_action(tile_id.to_string(), a);
        }
    }

    pub async fn slider(self: &Arc<Self>, tile_id: &str, value: f32) {
        let cfg = self.config.borrow().clone();
        let Some(bind) = cfg.tile(tile_id).and_then(|t| t.bind.clone()) else {
            return;
        };
        if let Some(target) = bind.strip_prefix("volume:") {
            self.log_err(tile_id, self.set_volume(target, value).await);
        }
    }

    fn spawn_action(self: &Arc<Self>, tile_id: String, action: Action) {
        let hub = self.clone();
        tokio::spawn(async move {
            let res = hub.run(action).await;
            hub.log_err(&tile_id, res);
        });
    }

    fn log_err(&self, tile_id: &str, res: anyhow::Result<()>) {
        if let Err(e) = res {
            warn!(tile_id, "action failed: {e:#}");
        }
    }

    // ---- actions ---------------------------------------------------------

    pub fn run(self: &Arc<Self>, action: Action) -> BoxFuture<'static, anyhow::Result<()>> {
        let hub = self.clone();
        Box::pin(async move {
            match action {
                Action::Launch { target, args } => mira_platform::launch::launch(&target, &args)?,
                Action::Hotkey { keys } => {
                    let combo: Combo = keys.parse().map_err(anyhow::Error::msg)?;
                    hub.with_input(move |i| i.combo(&combo)).await?;
                }
                Action::Type { text } => hub.with_input(move |i| i.type_text(&text)).await?,
                Action::Delay { ms } => {
                    tokio::time::sleep(Duration::from_millis(ms.min(60_000))).await
                }
                Action::Multi { actions } => {
                    for a in actions {
                        hub.run(a).await?;
                    }
                }
                Action::Volume { target, set, step } => {
                    let audio = hub
                        .audio
                        .as_ref()
                        .ok_or_else(|| anyhow!("audio unavailable"))?;
                    let v = match (set, step) {
                        (Some(v), _) => v,
                        (None, Some(s)) => audio.volume(&target).unwrap_or(0.5) + s,
                        (None, None) => return Err(anyhow!("volume action needs `set` or `step`")),
                    };
                    hub.set_volume(&target, v).await?;
                }
                Action::Mute { target, mute } => {
                    let audio = hub
                        .audio
                        .as_ref()
                        .ok_or_else(|| anyhow!("audio unavailable"))?;
                    audio.set_mute(&target, mute).await?;
                }
                Action::Media { cmd } => {
                    let media = hub
                        .media
                        .as_ref()
                        .ok_or_else(|| anyhow!("media control unavailable"))?;
                    media.control(cmd).await?;
                }
            }
            Ok(())
        })
    }

    pub async fn set_volume(&self, target: &str, v: f32) -> anyhow::Result<()> {
        let audio = self
            .audio
            .as_ref()
            .ok_or_else(|| anyhow!("audio unavailable"))?;
        audio.set_volume(target, v.clamp(0.0, 1.0)).await?;
        Ok(())
    }

    /// Input injection runs on a blocking thread; the virtual device is
    /// created on first use and kept.
    async fn with_input<F>(&self, f: F) -> anyhow::Result<()>
    where
        F: FnOnce(&mut Input) -> mira_platform::Result<()> + Send + 'static,
    {
        let input = self.input.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = input.lock().unwrap();
            if guard.is_none() {
                *guard = Some(Input::new()?);
            }
            f(guard.as_mut().unwrap())
        })
        .await??;
        Ok(())
    }

    // ---- derived state ---------------------------------------------------

    /// Current state of every stateful tile.
    pub fn tile_states(&self) -> Vec<(String, TileState)> {
        let cfg = self.config.borrow().clone();
        let audio = self.audio_state();
        let toggles = self.toggles.borrow().clone();
        let find = |target: &str| {
            let all = audio.outputs.iter().chain(&audio.inputs).chain(&audio.apps);
            match target {
                "out:default" => audio.outputs.iter().find(|s| s.is_default),
                "in:default" => audio.inputs.iter().find(|s| s.is_default),
                t => all.into_iter().find(|s| s.id == t),
            }
            .cloned()
        };
        let mut out = Vec::new();
        for t in cfg.tiles() {
            let state = match (&t.kind, t.bind.as_deref()) {
                (_, Some(b)) if b.starts_with("mute:") => {
                    find(&b[5..]).map(|s| TileState::On(s.mute))
                }
                (_, Some(b)) if b.starts_with("volume:") => {
                    find(&b[7..]).map(|s| TileState::Value(s.volume))
                }
                (TileKind::Toggle, None) => {
                    Some(TileState::On(toggles.get(&t.id).copied().unwrap_or(false)))
                }
                _ => None,
            };
            if let Some(s) = state {
                out.push((t.id.clone(), s));
            }
        }
        out
    }

    /// Cover art bytes for a key: local first, then HTTP(S).
    pub async fn art(&self, key: &str) -> Option<Vec<u8>> {
        if let Some(b) = self.media.as_ref().and_then(|m| m.art(key)) {
            return Some(b);
        }
        if key.starts_with("https://") || key.starts_with("http://") {
            let resp = self
                .http
                .get(key)
                .send()
                .await
                .ok()?
                .error_for_status()
                .ok()?;
            let bytes = resp.bytes().await.ok()?;
            return (bytes.len() < 4 * 1024 * 1024).then(|| bytes.to_vec());
        }
        None
    }
}
