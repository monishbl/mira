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
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tracing::{info, warn};

/// Wakes the samplers that sleep while nobody watches (the stats thread,
/// audio levels), so they need no polling of the watcher counts.
#[derive(Default)]
pub struct WatchWake {
    /// Bumped on every wake; the stats thread checks its counts under it,
    /// so a wake between that check and its wait can't be missed.
    turn: std::sync::Mutex<u64>,
    cv: std::sync::Condvar,
    /// The async side (levels).
    pub notify: tokio::sync::Notify,
}

impl WatchWake {
    pub fn wake(&self) {
        *self.turn.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.cv.notify_all();
        self.notify.notify_waiters();
    }
}

pub type FeedTapFn = Arc<dyn Fn(String) -> BoxFuture<'static, anyhow::Result<()>> + Send + Sync>;

pub struct Hub {
    pub config: watch::Sender<Arc<Config>>,
    pub config_path: PathBuf,
    /// Held across a config read-modify-write ([`Hub::update_config`]) so
    /// two writers can't each save their own stale copy.
    pub config_lock: std::sync::Mutex<()>,
    pub audio: Option<Audio>,
    pub media: Option<Media>,
    pub stats: watch::Receiver<SysStats>,
    /// Temperatures, fans, GPU, battery (sampled with the stats).
    pub sensors: watch::Receiver<mira_proto::Sensors>,
    /// Every GPU and battery / UPS (sampled with the sensors), and lite
    /// mode (see crate::perf).
    pub hardware: watch::Sender<mira_proto::Hardware>,
    /// UPSes UPower knows (USB ones aren't in sysfs), merged into
    /// `hardware` (see crate::hardware::spawn).
    pub ups: watch::Sender<Vec<mira_proto::PowerSource>>,
    /// What this PC is: CPU model, cores, threads, memory (bytes).
    pub machine: watch::Sender<(String, usize, usize, u64)>,
    /// Phones showing stats right now; the sampler idles at 0.
    /// Covers fetched from the internet, newest last (see [`Hub::art`]).
    covers: std::sync::Mutex<std::collections::VecDeque<(String, Arc<tokio::sync::OnceCell<Vec<u8>>>)>>,
    pub stats_watchers: Arc<std::sync::atomic::AtomicUsize>,
    /// The admin panel looked at stats (unix secs): sample until a bit after.
    pub stats_admin: Arc<std::sync::atomic::AtomicU64>,
    /// Rung when a phone or the panel starts watching stats or levels.
    pub watch_wake: Arc<WatchWake>,
    /// Internal on/off for toggles without a `bind`. Bumped on change.
    pub toggles: watch::Sender<HashMap<String, bool>>,
    /// When each bound mute toggle was pressed: a long hold flips it back on
    /// release (tap = toggle, hold = push to talk / push to mute).
    held: std::sync::Mutex<HashMap<String, std::time::Instant>>,
    /// Ordered queue to the input thread (owns the virtual devices).
    input: std::sync::mpsc::Sender<InputJob>,
    pub http: crate::net::Net,
    /// Device-link URLs reachable over the network (empty without --lan).
    pub lan_urls: Vec<String>,
    /// The app focused on the PC (for screens that follow it).
    pub focus: watch::Receiver<Option<mira_proto::FocusInfo>>,
    plugins: std::sync::RwLock<Arc<crate::plugins::PluginHost>>,
    /// Latest plugin widget cards; survives plugin reloads.
    /// Add-ons whose widgets are looked at again at once (one was tapped).
    plugin_nudged: (std::sync::Mutex<std::collections::HashSet<String>>, tokio::sync::Notify),
    pub plugin_cards: watch::Sender<HashMap<(String, String), crate::plugins::Card>>,
    /// Short messages for every phone (plugin results, errors).
    pub toasts: tokio::sync::broadcast::Sender<String>,
    pub security: Arc<crate::security::Security>,
    /// Values pushed by incoming webhooks (`POST /hooks/<name>`), bound by
    /// tiles as `hook:<name>`.
    pub hooks: watch::Sender<HashMap<String, TileState>>,
    pub weather: watch::Sender<Option<mira_proto::WeatherInfo>>,
    pub forecast: watch::Sender<Option<mira_proto::Forecast>>,
    /// Shuffle / repeat / liked of the player.
    pub extras: watch::Sender<crate::extras::Extras>,
    /// Re-read [`Hub::extras`] now (after a command).
    pub extras_refresh: tokio::sync::Notify,
    pub lyrics: watch::Sender<Option<crate::extras::Lyrics>>,
    /// Audio level bands (~30/s) while [`Hub::levels_watchers`] > 0.
    pub levels: tokio::sync::broadcast::Sender<Vec<u8>>,
    pub levels_watchers: Arc<std::sync::atomic::AtomicUsize>,
    /// Phones showing Claude usage limits (fetched only while > 0), and a
    /// nudge for when the first one appears.
    pub quota_watchers: Arc<std::sync::atomic::AtomicUsize>,
    pub quota_wake: Arc<tokio::sync::Notify>,
    /// List feeds (calendar, GitHub, queue, streams…) by id.
    pub feeds: watch::Sender<std::collections::BTreeMap<String, mira_proto::Feed>>,
    /// Feed tap handlers by feed id prefix ("queue", "twitch"…).
    pub feed_taps: std::sync::Mutex<Vec<(String, FeedTapFn)>>,
    pub spotify: crate::feeds::music::Spotify,
    /// Music services for Settings (kept fresh by feeds::services).
    pub music_services: watch::Sender<Vec<mira_proto::MusicService>>,
    pub mqtt: crate::feeds::mqtt::Mqtt,
    /// The last removed tile (layout key, page id, tile), for undo.
    last_removed: std::sync::Mutex<Option<(String, String, crate::config::TileCfg)>>,
    /// Edit-mode history per layout key.
    history: std::sync::Mutex<HashMap<String, EditHistory>>,
    /// Recent PC notifications (newest last) and a live feed.
    pub notifications: std::sync::Mutex<std::collections::VecDeque<mira_proto::PcNotification>>,
    pub notify_tx: tokio::sync::broadcast::Sender<mira_proto::PcNotification>,
    /// What phones can do with them.
    pub notifs: crate::notifs::Notifs,
    /// Speech to text for phones.
    pub speech: Arc<crate::speech::Speech>,
    pub ai: Arc<crate::ai::Ai>,
    /// AI agents waiting for the user's answer.
    pub asks: Arc<crate::asks::Asks>,
    /// Phones giving AI sessions work.
    pub steer: crate::steer::Steer,
    pub obs: Arc<crate::integrations::Obs>,
    pub discord: Arc<crate::discord::Discord>,
    /// The Zoom / Teams / Meet call that's on, if any.
    pub meeting: watch::Sender<crate::meetings::MeetingState>,
    pub ha: Arc<crate::ha::HomeAssistant>,
    pub radio: Arc<crate::radio::Radio>,
    /// Soundboard, emergency mute, ducking, sleep timer.
    pub sound: Arc<crate::sound::Sound>,
    /// Things rules and sessions react to.
    pub events: tokio::sync::broadcast::Sender<HubEvent>,
    /// A newer release, if the update manifest has one.
    pub update: watch::Sender<Option<crate::update::Manifest>>,
    /// The phone app update on offer (downloaded and checked).
    pub apk: watch::Sender<Option<Arc<crate::update::Apk>>>,
    /// The PC's do-not-disturb, kept fresh (None: no way to toggle it here).
    pub dnd: watch::Sender<Option<bool>>,
    /// Is anyone at the PC (for phones that sleep with it; see presence.rs).
    pub presence: watch::Sender<mira_proto::PcPresence>,
    /// Desktop widgets' state (power/focus profiles, brightness, keep awake).
    pub desktop: Arc<crate::desktop::Desktop>,
    /// Files and texts to and from phones.
    pub files: Arc<crate::files::Files>,
    /// Phone notifications, clipboard and trust for the desktop (`/v1`).
    pub continuity: Arc<crate::continuity::Continuity>,
}

#[derive(Debug, Clone)]
pub enum HubEvent {
    PhoneConnected(String),
    PhoneDisconnected(String),
    Hook(String),
    /// An MQTT message (topic, payload).
    Mqtt(String, String),
    /// Switch every phone to this screen (id or name).
    ShowPage(String),
}

impl Hub {
    pub async fn start(config_path: PathBuf, lan_urls: Vec<String>) -> anyhow::Result<Arc<Self>> {
        // Building the HTTP client loads the TLS library and the system's CA
        // certificates (~8 ms): alongside the rest of the start, not before it.
        let http = tokio::task::spawn_blocking(|| {
            crate::net::Net::new(reqwest::Client::builder().timeout(Duration::from_secs(5)))
        });
        let cfg = Config::load_or_init(&config_path)
            .with_context(|| format!("loading {}", config_path.display()))?;
        info!(path = %config_path.display(), "config loaded");
        let security = Arc::new(crate::security::Security::load(
            config_path.parent().unwrap_or(std::path::Path::new(".")),
        )?);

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
        let (sensors_tx, sensors_rx) = watch::channel(mira_proto::Sensors::default());
        let hardware_tx = watch::Sender::new(mira_proto::Hardware { lite: crate::perf::lite(), ..Default::default() });
        let machine_tx = watch::Sender::new((String::new(), 0usize, 0usize, 0u64));
        let ups_tx: watch::Sender<Vec<mira_proto::PowerSource>> = watch::Sender::new(Vec::new());
        let (hw, mach, ups) = (hardware_tx.clone(), machine_tx.clone(), ups_tx.clone());
        let stats_watchers: Arc<std::sync::atomic::AtomicUsize> = Arc::default();
        let stats_admin: Arc<std::sync::atomic::AtomicU64> = Arc::default();
        let watch_wake: Arc<WatchWake> = Arc::default();
        let (w, a, wake) = (stats_watchers.clone(), stats_admin.clone(), watch_wake.clone());
        // Its own thread, not the blocking pool: it lives as long as the
        // daemon and sleeps on a condvar while nobody watches, so an idle
        // daemon has no once-a-second wakeup here.
        let spawned = std::thread::Builder::new().name("mira-stats".into()).spawn(move || {
            let mut sampler = match mira_platform::stats::Sampler::new() {
                Ok(s) => s,
                Err(e) => {
                    warn!(%e, "system stats unavailable");
                    return;
                }
            };
            use std::sync::atomic::Ordering::Relaxed;
            let watched = || w.load(Relaxed) > 0 || a.load(Relaxed) + 10 > crate::unix_now();
            // One look at the sensors at start: what this PC can show. Here
            // rather than awaited in Hub::start: the hwmon scan takes ~90 ms,
            // and phones learn of changes through the watch anyway.
            sensors_tx.send_replace(sampler.sensors());
            mach.send_replace(sampler.machine());
            let publish_hw = |sampler: &mira_platform::stats::Sampler| {
                let mut new = sampler.hardware();
                new.lite = crate::perf::lite();
                crate::hardware::merge_ups(&mut new.power, &ups.borrow());
                hw.send_if_modified(|old| std::mem::replace(old, new.clone()) != new);
            };
            publish_hw(&sampler);
            let mut idle = true;
            let mut n = 0u32;
            while !stats_tx.is_closed() {
                if !watched() {
                    idle = true; // nobody's looking: don't sample
                    let turn = wake.turn.lock().unwrap_or_else(|e| e.into_inner());
                    if !watched() {
                        // The timeout only re-checks is_closed now and then.
                        let _ = wake.cv.wait_timeout(turn, Duration::from_secs(60));
                    }
                    continue;
                }
                if idle {
                    sampler.sample(); // CPU/network figures need a baseline
                    idle = false;
                }
                // Every second (lite mode: every 3).
                std::thread::sleep(crate::perf::stats_every());
                let _ = stats_tx.send(sampler.sample());
                // Sensors change slowly: every other second.
                n = n.wrapping_add(1);
                if n.is_multiple_of(2) {
                    let new = sampler.sensors();
                    sensors_tx.send_if_modified(|old| {
                        let changed = *old != new;
                        *old = new;
                        changed
                    });
                    publish_hw(&sampler);
                }
            }
        });
        if let Err(e) = spawned {
            warn!(%e, "system stats thread didn't start");
        }

        let plugin_cards = watch::Sender::new(HashMap::new());
        let secrets = config_path.with_file_name("secrets.json");
        let http = http.await.context("starting the HTTP client")??;
        let (plugin_hosts, plugin_settings) = (cfg.plugin_hosts.clone(), cfg.plugin_settings.clone());
        let config = watch::Sender::new(Arc::new(cfg));
        let files = crate::files::Files::new(
            config.subscribe(),
            security.clone(),
            config_path.with_file_name("outbox"),
        );
        let continuity = crate::continuity::Continuity::new(security.clone(), config.subscribe(), files.clone());
        {
            let c = continuity.clone();
            files.set_text_hook(move |key, text| c.clipboard_from_phone(key, text));
        }
        let hub = Arc::new(Self {
            config,
            config_path,
            config_lock: Default::default(),
            audio,
            media,
            stats: stats_rx,
            sensors: sensors_rx,
            hardware: hardware_tx,
            ups: ups_tx,
            machine: machine_tx,
            covers: Default::default(),
            stats_watchers,
            stats_admin,
            watch_wake,
            toggles: watch::Sender::new(HashMap::new()),
            held: std::sync::Mutex::new(HashMap::new()),
            input: spawn_input_thread(),
            http,
            lan_urls,
            focus: mira_platform::focus::watch(),
            plugins: std::sync::RwLock::new(Arc::new(crate::plugins::PluginHost::load(
                &crate::plugins::PluginHost::default_dir(),
                &plugin_hosts,
                &plugin_settings,
                plugin_cards.clone(),
            ))),
            plugin_cards,
            plugin_nudged: Default::default(),
            toasts: tokio::sync::broadcast::channel(16).0,
            security,
            hooks: watch::Sender::new(HashMap::new()),
            weather: watch::Sender::new(None),
            forecast: watch::Sender::new(None),
            extras: watch::Sender::new((None, None, None)),
            extras_refresh: tokio::sync::Notify::new(),
            lyrics: watch::Sender::new(None),
            levels: tokio::sync::broadcast::channel(8).0,
            levels_watchers: Arc::default(),
            quota_watchers: Arc::default(),
            quota_wake: Arc::default(),
            feeds: watch::Sender::new(Default::default()),
            feed_taps: Default::default(),
            spotify: crate::feeds::music::Spotify::new(),
            music_services: watch::Sender::new(Vec::new()),
            mqtt: Default::default(),
            last_removed: Default::default(),
            history: Default::default(),
            notifications: Default::default(),
            notify_tx: tokio::sync::broadcast::channel(32).0,
            notifs: Default::default(),
            speech: Arc::new(crate::speech::Speech::new(crate::speech::Speech::default_dir())),
            ai: Arc::new(crate::ai::Ai::new()),
            asks: Default::default(),
            steer: Default::default(),
            obs: Arc::new(crate::integrations::Obs::new()),
            discord: Arc::new(crate::discord::Discord::new(secrets)),
            meeting: watch::Sender::new(Default::default()),
            ha: Arc::new(crate::ha::HomeAssistant::default()),
            radio: Arc::new(crate::radio::Radio::new()),
            sound: Default::default(),
            events: tokio::sync::broadcast::channel(64).0,
            update: watch::Sender::new(None),
            dnd: crate::system::watch_dnd(),
            presence: watch::Sender::new(Default::default()),
            apk: watch::Sender::new(None),
            desktop: Arc::new(crate::desktop::Desktop::new()),
            files,
            continuity,
        });
        {
            let weak = Arc::downgrade(&hub);
            hub.files.set_saver(move |c| {
                let hub = weak.upgrade().ok_or_else(|| anyhow::anyhow!("stopping"))?;
                hub.update_config(|cfg| {
                    let changed = cfg.files != c;
                    cfg.files = c;
                    changed
                })
            });
        }
        Ok(hub)
    }

    /// Changes the current config in place: `f` sees the config as it is
    /// now (not a copy taken before some slow probe) and returns whether it
    /// changed anything; the result is validated, saved and broadcast.
    pub fn update_config(&self, f: impl FnOnce(&mut Config) -> bool) -> anyhow::Result<()> {
        update_config_in(&self.config_lock, &self.config, &self.config_path, f)
    }

    /// [`Self::update_config`] for a change that can be refused: on an
    /// error nothing is saved.
    pub fn try_update<T>(&self, f: impl FnOnce(&mut Config) -> anyhow::Result<T>) -> anyhow::Result<T> {
        let mut out = None;
        self.update_config(|cfg| {
            let r = f(cfg);
            let ok = r.is_ok();
            out = Some(r);
            ok
        })?;
        out.expect("update_config runs the change")
    }

    /// Replaces the whole config, but only if it still is the one the
    /// caller read (`rev`, see [`Config::revision`]): an old copy must not
    /// undo what was changed since. `Ok(false)` = it isn't.
    pub fn replace_config_if(&self, cfg: Config, rev: Option<&str>) -> anyhow::Result<bool> {
        let _g = self.config_lock.lock().unwrap_or_else(|e| e.into_inner());
        if rev.is_some_and(|r| r != self.config.borrow().revision()) {
            return Ok(false);
        }
        commit_config(&self.config, &self.config_path, cfg)?;
        Ok(true)
    }

    pub fn plugins(&self) -> Arc<crate::plugins::PluginHost> {
        self.plugins.read().unwrap().clone()
    }

    /// Re-scans the plugins folder (new or updated plugins).
    pub fn reload_plugins(&self) {
        let cfg = self.config.borrow().clone();
        let host = crate::plugins::PluginHost::load(&self.plugins().dir, &cfg.plugin_hosts, &cfg.plugin_settings, self.plugin_cards.clone());
        *self.plugins.write().unwrap() = Arc::new(host);
        self.config.send_modify(|_| {}); // nudge sessions to resend layout + catalog
    }

    /// The release manifest: Admin's, or the latest GitHub release.
    pub fn update_url(&self) -> String {
        self.config.borrow().update_url.clone().unwrap_or_else(|| crate::update::DEFAULT_URL.to_string())
    }

    /// Checks the update manifest. Returns an error message.
    pub async fn check_update(&self) -> Option<String> {
        let url = self.update_url();
        match crate::update::check(&self.http, &url).await {
            Ok(m) => {
                let newer = crate::update::newer(&m.version, crate::update::VERSION);
                if newer {
                    info!(version = %m.version, "update available");
                }
                self.update.send_replace(newer.then_some(m));
                None
            }
            Err(e) => Some(format!("{e:#}")),
        }
    }

    /// Publishes a feed (only if it changed).
    pub fn set_feed(&self, id: &str, feed: mira_proto::Feed) {
        self.feeds.send_if_modified(|m| {
            if m.get(id) == Some(&feed) {
                return false;
            }
            m.insert(id.to_string(), feed);
            true
        });
    }

    pub fn on_feed_tap(&self, prefix: &str, f: FeedTapFn) {
        self.feed_taps.lock().unwrap().push((prefix.to_string(), f));
    }

    /// Runs a tapped feed item: `open:<url>` opens it on the PC; anything
    /// else goes to the handler registered for that feed.
    pub async fn feed_tap(self: &Arc<Self>, feed: &str, tap: &str) {
        if let Some(url) = tap.strip_prefix("open:") {
            // Only links this feed shows (a phone can't open any page).
            let shown = self.feeds.borrow().get(feed).is_some_and(|f| f.items.iter().any(|i| i.tap.as_deref() == Some(tap)));
            if !shown {
                warn!(feed, "open: a link the feed doesn't show; refused");
                return;
            }
            if (url.starts_with("https://") || url.starts_with("http://"))
                && let Err(e) = mira_platform::launch::launch(url, &[])
            {
                warn!(%e, "open failed");
            }
            return;
        }
        let handler = self
            .feed_taps
            .lock()
            .unwrap()
            .iter()
            .find(|(p, _)| feed.starts_with(p.as_str()))
            .map(|(_, f)| f.clone());
        if let Some(f) = handler
            && let Err(e) = f(tap.to_string()).await
        {
            self.toast(crate::net::explain(&e));
        }
    }

    pub fn toast(&self, text: impl Into<String>) {
        let _ = self.toasts.send(text.into());
    }

    /// Keeps plugin widgets that are placed on a screen up to date.
    pub fn spawn_plugin_refresh(self: &Arc<Self>) {
        // A row of a list widget runs an action of its own plugin.
        let taps = Arc::downgrade(self);
        self.on_feed_tap(
            "plugin:",
            Arc::new(move |tap: String| {
                let hub = taps.upgrade();
                Box::pin(async move {
                    let (Some(hub), Some((plugin, rest))) = (hub, tap.split_once('/')) else { return Ok(()) };
                    // Only what a list shows (a phone can't make one up).
                    let shown = hub.feeds.borrow().iter().any(|(id, f)| {
                        id.strip_prefix("plugin:").and_then(|i| i.split_once('/')).is_some_and(|(p, _)| p == plugin)
                            && f.items.iter().any(|i| i.tap.as_deref() == Some(&tap))
                    });
                    let Some((action, args)) = rest.split_once('/').filter(|_| shown) else { return Ok(()) };
                    let args = serde_json::from_str(args).unwrap_or_default();
                    hub.run(Action::Plugin { plugin: plugin.into(), action: action.into(), args }).await
                })
            }),
        );
        let hub = self.clone();
        tokio::spawn(async move {
            let mut last: HashMap<(String, String), std::time::Instant> = HashMap::new();
            let mut cfg_rx = hub.config.subscribe();
            let mut busy = true;
            loop {
                if busy {
                    let _ = tokio::time::timeout(Duration::from_secs(1), hub.plugin_nudged.1.notified()).await;
                } else {
                    // No placed widget of a loaded plugin: nothing to tick
                    // for until the layout or the plugins change (a reload
                    // nudges the config). The timeout is a backstop.
                    let _ = tokio::time::timeout(Duration::from_secs(30), cfg_rx.changed()).await;
                }
                cfg_rx.borrow_and_update();
                let cfg = hub.config.borrow().clone();
                let host = hub.plugins();
                let nudged = std::mem::take(&mut *hub.plugin_nudged.0.lock().unwrap());
                let mut used: Vec<(String, String)> = Vec::new();
                cfg.tiles().for_each(|t| plugin_widgets(&t.kind, &mut used));
                used.sort();
                used.dedup();
                busy = used.iter().any(|k| host.get(&k.0).is_some());
                for key in used {
                    let Some(p) = host.get(&key.0) else { continue };
                    let Some(def) = p.manifest.widgets.iter().find(|w| w.id == key.1).cloned()
                    else {
                        continue;
                    };
                    let due = nudged.contains(&key.0) || last
                        .get(&key)
                        .is_none_or(|t| t.elapsed() >= Duration::from_secs(def.refresh_s.max(5)));
                    if !due {
                        continue;
                    }
                    last.insert(key.clone(), std::time::Instant::now());
                    let settings = p.settings(cfg.plugin_settings.get(&key.0));
                    let (cards, hub) = (hub.plugin_cards.clone(), hub.clone());
                    tokio::task::spawn_blocking(move || {
                        let card =
                            p.widget(&key.1, &settings)
                                .unwrap_or_else(|e| crate::plugins::Card {
                                    title: def.name.clone(),
                                    value: "—".into(),
                                    sub: format!("{e:#}").chars().take(80).collect(),
                                    items: vec![],
                                });
                        if def.kind == "list" {
                            hub.set_feed(&crate::plugins::feed_id(&key.0, &key.1), card.feed(&key.0, &def.name));
                            return;
                        }
                        cards.send_if_modified(|m| {
                            let changed = m.get(&key) != Some(&card);
                            m.insert(key, card);
                            changed
                        });
                    });
                }
            }
        });
    }

    pub fn audio_state(&self) -> AudioState {
        self.audio
            .as_ref()
            .map(|a| a.state().borrow().clone())
            .unwrap_or_default()
    }

    /// Validates, saves and broadcasts a new config.
    pub fn replace_config(&self, cfg: Config) -> anyhow::Result<()> {
        let _g = self.config_lock.lock().unwrap_or_else(|e| e.into_inner());
        commit_config(&self.config, &self.config_path, cfg)
    }

    /// Applies a checklist change and broadcasts it.
    pub fn apply_note(&self, op: mira_proto::NoteOp) -> anyhow::Result<()> {
        use mira_proto::NoteOp as N;
        self.try_update(|cfg| {
        let find = |cfg: &mut Config, id: &str| -> anyhow::Result<usize> {
            cfg.notes
                .iter()
                .position(|n| n.id == id)
                .ok_or_else(|| anyhow!("no checklist `{id}`"))
        };
        match op {
            N::Toggle { note, index } => {
                let i = find(cfg, &note)?;
                let it = cfg.notes[i]
                    .items
                    .get_mut(index as usize)
                    .ok_or_else(|| anyhow!("no item {index}"))?;
                it.done = !it.done;
            }
            N::Add { note, text } => {
                let i = find(cfg, &note)?;
                let text = text.trim().to_string();
                if !text.is_empty() {
                    cfg.notes[i]
                        .items
                        .push(mira_proto::NoteItem { text, done: false });
                }
            }
            N::Remove { note, index } => {
                let i = find(cfg, &note)?;
                if (index as usize) < cfg.notes[i].items.len() {
                    cfg.notes[i].items.remove(index as usize);
                }
            }
            N::ClearDone { note } => {
                let i = find(cfg, &note)?;
                cfg.notes[i].items.retain(|it| !it.done);
            }
        }
        Ok(())
        })
    }

    /// Replaces one control's settings (its place stays); undoable like the
    /// other layout edits.
    pub fn put_tile(&self, form: &str, tile: crate::config::TileCfg) -> anyhow::Result<()> {
        let (key, before) = self.try_update(|cfg| {
            let key = history_key(cfg, form);
            let at = cfg.layout_for(form).0.to_string();
            let before = cfg.layouts[&at].clone();
            let t = cfg
                .layouts
                .get_mut(&at)
                .into_iter()
                .flat_map(|l| l.pages.iter_mut())
                .flat_map(|p| p.tiles.iter_mut())
                .find(|t| t.id == tile.id)
                .ok_or_else(|| anyhow!("no tile `{}`", tile.id))?;
            let (x, y, w, h) = (t.x, t.y, t.w, t.h);
            *t = tile;
            (t.x, t.y, t.w, t.h) = (x, y, w, h);
            Ok((key, before))
        })?;
        self.history.lock().unwrap().entry(key).or_default().record(before, false);
        Ok(())
    }

    /// Applies a layout edit from a device and broadcasts the result.
    pub fn apply_edit(&self, form: &str, edit: mira_proto::LayoutEdit) -> anyhow::Result<()> {
        use mira_proto::LayoutEdit as E;
        // Edit history: every change can be undone until edit mode closes.
        if matches!(edit, E::BeginEdit) {
            let key = history_key(&self.config.borrow(), form);
            self.history.lock().unwrap().insert(key, Default::default());
            return Ok(());
        }
        let (key, now, join) = self.try_update(|cfg| {
        let key = history_key(cfg, form);
        let now = cfg.layouts[cfg.layout_for(form).0].clone();
        match edit {
            E::Undo | E::Redo => {
                let back = matches!(edit, E::Undo);
                let prev = self.history.lock().unwrap().entry(key.clone()).or_default().step(back, now)?;
                cfg.layouts.insert(key.clone(), prev);
                Ok((key, None, false))
            }
            edit => {
                let join = matches!(edit, E::Join { .. });
                // On a copy: a batch that fails part-way changes nothing.
                edit_layout(cfg, form, edit, &|| crate::catalog::all(self), &self.last_removed)?;
                Ok((key, Some(now), join))
            }
        }
        })?;
        // Only a change that happened is a step (a refused one isn't).
        if let Some(now) = now {
            self.history.lock().unwrap().entry(key).or_default().record(now, join);
        }
        Ok(())
    }

    // ---- tile events -----------------------------------------------------


    pub async fn press(self: &Arc<Self>, form: &str, tile_id: &str) {
        let cfg = self.config.borrow().clone();
        let Some(tile) = cfg.tile(form, tile_id) else {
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
            if is_mute_toggle(tile) {
                self.held.lock().unwrap().insert(tile.id.clone(), std::time::Instant::now());
            }
            tile.on_press.clone()
        };
        if let Some(a) = action {
            self.spawn_action(tile_id.to_string(), a);
        }
    }

    pub async fn release(self: &Arc<Self>, form: &str, tile_id: &str) {
        let cfg = self.config.borrow().clone();
        let Some(tile) = cfg.tile(form, tile_id) else { return };
        // A held mute toggle: it was flipped on press, flip it back now.
        if is_mute_toggle(tile) {
            let since = self.held.lock().unwrap().remove(&tile.id);
            if since.is_some_and(|t| t.elapsed() >= HOLD) {
                if let Some(a) = tile.on_press.clone() {
                    self.spawn_action(tile_id.to_string(), a);
                }
            }
            return;
        }
        if let Some(a) = tile.on_release.clone() {
            self.spawn_action(tile_id.to_string(), a);
        }
    }

    /// The phone holding this tile is gone (its link broke), so its finger
    /// can't lift any more: undo the hold now, however short it was. A push
    /// to talk must not leave the microphone open.
    pub async fn release_lost(self: &Arc<Self>, form: &str, tile_id: &str) {
        let cfg = self.config.borrow().clone();
        let Some(tile) = cfg.tile(form, tile_id) else { return };
        if !is_mute_toggle(tile) {
            return self.release(form, tile_id).await;
        }
        if self.held.lock().unwrap().remove(&tile.id).is_some()
            && let Some(a) = tile.on_press.clone()
        {
            self.spawn_action(tile_id.to_string(), a);
        }
    }

    pub async fn slider(self: &Arc<Self>, form: &str, tile_id: &str, value: f32) {
        let cfg = self.config.borrow().clone();
        let Some(bind) = cfg.tile(form, tile_id).and_then(|t| t.bind.clone()) else {
            return;
        };
        if let Some(target) = bind.strip_prefix("volume:") {
            self.log_err(tile_id, self.set_volume(target, value).await);
        } else if let Some(target) = bind.strip_prefix("brightness:") {
            crate::desktop::set_brightness(self, target, value);
        } else if let Some(id) = bind.strip_prefix("ha:") {
            self.ha.slide(self, id, value);
        } else if let Some(input) = bind.strip_prefix("obs:volume:") {
            self.obs.slide(self, input, value);
        }
    }

    // ---- modes -------------------------------------------------------------

    /// The mode that is on. (Kept with the toggles as `mode:<id>`, so its
    /// tiles update like theirs.)
    pub fn mode(&self) -> Option<String> {
        self.toggles.borrow().iter().find_map(|(k, on)| k.strip_prefix("mode:").filter(|_| *on).map(String::from))
    }

    /// Switches a mode. Whatever was on is switched off first.
    async fn switch_mode(self: &Arc<Self>, id: &str, op: &str) -> anyhow::Result<()> {
        let modes = self.config.borrow().modes.clone();
        let mode = modes.iter().find(|m| m.id == id).ok_or_else(|| anyhow!("that mode doesn't exist any more"))?;
        let was = self.mode();
        let on = match op {
            "on" => true,
            "off" => false,
            _ => was.as_deref() != Some(id),
        };
        if on == (was.as_deref() == Some(id)) {
            return Ok(());
        }
        // Lit right away; its steps may take a while.
        self.toggles.send_modify(|t| {
            t.retain(|k, _| !k.starts_with("mode:"));
            if on {
                t.insert(format!("mode:{id}"), true);
            }
        });
        let mut failed = None;
        let mut steps = Vec::new();
        if let Some(old) = was.as_deref().and_then(|w| modes.iter().find(|m| m.id == w)) {
            steps.extend(old.off.iter().cloned());
            crate::rules::happen(crate::rules::Happening::Mode { id: old.id.clone(), name: old.name.clone(), on: false });
        }
        if on {
            steps.extend(mode.on.iter().cloned());
            crate::rules::happen(crate::rules::Happening::Mode { id: mode.id.clone(), name: mode.name.clone(), on: true });
        }
        // One step that fails (an app that's closed) doesn't stop the rest.
        for a in steps {
            if let Err(e) = self.run(a).await {
                failed.get_or_insert(e);
            }
        }
        failed.map_or(Ok(()), Err)
    }

    fn spawn_action(self: &Arc<Self>, tile_id: String, action: Action) {
        let hub = self.clone();
        tokio::spawn(async move {
            let res = hub.run(action).await;
            // A button that did nothing must not feel like one that worked.
            if let Err(e) = &res
                && !e.is::<Told>()
            {
                hub.toast(crate::net::explain(e));
            }
            hub.log_err(&tile_id, res);
        });
    }

    fn log_err(&self, tile_id: &str, res: anyhow::Result<()>) {
        if let Err(e) = res {
            warn!(tile_id, "action failed: {}", crate::net::explain(&e));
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
                Action::ShowPage { page } => {
                    let _ = hub.events.send(HubEvent::ShowPage(page));
                }
                Action::Toast { text } => hub.toast(text),
                Action::Radio { station } => {
                    let st = match station.filter(|s| !s.trim().is_empty()) {
                        Some(n) => Some(
                            hub.config
                                .borrow()
                                .integrations
                                .radio
                                .iter()
                                .find(|s| s.name == n)
                                .cloned()
                                .ok_or_else(|| anyhow!("no station named {n}"))?,
                        ),
                        None => None,
                    };
                    hub.radio.toggle(&hub.http, st.as_ref())?;
                }
                Action::Obs { request, data } => {
                    hub.obs.request(&request, data).await?;
                }
                // These say on the phone why nothing happened (not set up,
                // no meeting found…): the tile alone can't show it.
                Action::Discord { cmd } => {
                    if let Err(e) = hub.discord_act(cmd).await {
                        return Err(told(&hub, e));
                    }
                }
                Action::Meeting { cmd, app } => {
                    if let Err(e) = crate::meetings::run(&hub, cmd, app.as_deref()).await {
                        return Err(told(&hub, e));
                    }
                }
                Action::Mqtt {
                    topic,
                    payload,
                    retain,
                } => hub.mqtt.publish(&topic, &payload, retain).await?,
                Action::Mode { mode, op } => hub.switch_mode(&mode, &op).await?,
                Action::HomeAssistant {
                    service,
                    entity,
                    data,
                } => {
                    let cfg = hub.config.borrow().integrations.home_assistant.clone();
                    let cfg = cfg.ok_or_else(|| anyhow!("Home Assistant isn't set up"))?;
                    hub.ha
                        .call(&hub.http, &cfg, &service, entity.as_deref(), &data)
                        .await?;
                }
                Action::Http {
                    method,
                    url,
                    headers,
                    body,
                } => {
                    if !(url.starts_with("http://") || url.starts_with("https://")) {
                        anyhow::bail!("only http(s) URLs");
                    }
                    let m = reqwest::Method::from_bytes(method.to_uppercase().as_bytes())?;
                    let mut req = hub.http.request(m, &url);
                    for (k, v) in &headers {
                        req = req.header(k, v);
                    }
                    if let Some(b) = body {
                        req = req.body(b);
                    }
                    let res = req.send().await?;
                    if !res.status().is_success() {
                        anyhow::bail!("{url} answered {}", res.status());
                    }
                }
                // Says on the phone why nothing happened (no window, a
                // missing tool…), like Discord and meetings.
                Action::Desktop { cmd } => {
                    if let Err(e) = crate::desktop::run(&hub, cmd).await {
                        return Err(told(&hub, e));
                    }
                }
                Action::Dev { target, op } => crate::dev::op(&hub, &target, &op, false).await?,
                Action::Plugin {
                    plugin,
                    action,
                    args,
                } => {
                    let p = hub
                        .plugins()
                        .get(&plugin)
                        .ok_or_else(|| anyhow!("plugin `{plugin}` isn't loaded"))?;
                    let settings = p.settings(hub.config.borrow().plugin_settings.get(&plugin));
                    let res =
                        tokio::task::spawn_blocking(move || p.action(&action, &args, &settings))
                            .await??;
                    // Its lists show the change now, and once more when a
                    // device had time to act on it.
                    let (h, id) = (hub.clone(), plugin.clone());
                    tokio::spawn(async move {
                        for wait in [0, 1500] {
                            tokio::time::sleep(Duration::from_millis(wait)).await;
                            h.plugin_nudged.0.lock().unwrap().insert(id.clone());
                            h.plugin_nudged.1.notify_one();
                        }
                    });
                    if !res.settings.is_empty()
                        && let Some(l) = hub.plugins().get(&plugin)
                    {
                        let new = crate::plugins::savable(&l.manifest, res.settings);
                        hub.update_config(|cfg| {
                            cfg.plugin_settings.entry(plugin.clone()).or_default().extend(new);
                            true
                        })?;
                    }
                    if let Some(m) = res.message {
                        hub.toast(m);
                    }
                    if let Some(url) = res.open {
                        // Plugins may only open web links, and not to this
                        // PC (the admin panel trusts the user's browser).
                        let host = url.split_once("://").map_or("", |(_, r)| r).to_ascii_lowercase();
                        let auth = host.split(['/', '?', '#', '\\']).next().unwrap_or("");
                        let host = auth.rsplit_once('@').map_or(auth, |(_, h)| h).to_string();
                        let to_pc = host.starts_with("localhost") || host.starts_with("127.") || host.starts_with("[::") || host.starts_with("0.") || host.split(':').next().is_some_and(|h| h.ends_with(".localhost") || h.starts_with("0x") || h.chars().all(|c| c.is_ascii_digit()));
                        if to_pc {
                            anyhow::bail!("plugin asked to open a page on this PC; refused");
                        }
                        if url.starts_with("https://") || url.starts_with("http://") {
                            open::that_detached(&url)?;
                        } else {
                            anyhow::bail!("plugin asked to open a non-web URL; refused");
                        }
                    }
                }
                // The phone says why a clip or the routing didn't work.
                Action::Sound { clip } => {
                    if let Err(e) = hub.sound.play(&hub, &clip, false).await {
                        return Err(told(&hub, e));
                    }
                }
                Action::SoundStop => hub.sound.stop_all(),
                Action::PanicMute => {
                    if let Err(e) = hub.sound.panic_toggle(&hub).await {
                        return Err(told(&hub, e));
                    }
                }
                Action::SleepTimer { minutes, suspend } => hub.sound.sleep_toggle(&hub, minutes, suspend),
                Action::RouteApp { app, output } => {
                    if let Err(e) = hub.sound.route_app(&app, &output).await {
                        return Err(told(&hub, e));
                    }
                }
                Action::AudioDevice { target } => match crate::audiodev::switch_to(&hub, &target).await {
                    Ok(s) if !s.unchanged => hub.toast(format!("Now on {}", s.label)),
                    Ok(_) => {}
                    Err(e) => {
                        return Err(told(&hub, e));
                    }
                },
            }
            Ok(())
        })
    }

    /// A Discord tile: RPC when connected, else Vesktop, else the user's
    /// keybinds. Push to talk prefers a real PTT key (keybind, Vesktop)
    /// over RPC's unmute-while-held.
    async fn discord_act(self: &Arc<Self>, act: crate::config::DiscordAct) -> anyhow::Result<()> {
        use crate::config::DiscordAct as D;
        let keys = self.config.borrow().integrations.discord.clone().unwrap_or_default().keys;
        let ptt = matches!(act, D::PttDown | D::PttUp);
        let key = match act {
            D::Mute => keys.mute,
            D::Deafen => keys.deafen,
            D::Leave => keys.leave,
            D::PttDown | D::PttUp => keys.ptt,
        };
        let key = key.trim().to_string();
        let rpc = self.discord.state.borrow().connected();
        if rpc && !(ptt && !key.is_empty()) && !(ptt && crate::discord::vesktop_present()) {
            return self.discord.rpc(act).await;
        }
        let r = if !(ptt && !key.is_empty()) && crate::discord::vesktop_present() {
            crate::discord::vesktop(act).await
        } else {
            // Discord's own shortcuts for mute and deafen when none are set.
            let key = match act {
                _ if !key.is_empty() => key,
                D::Mute => "ctrl+shift+m".to_string(),
                D::Deafen => "ctrl+shift+d".to_string(),
                D::Leave => anyhow::bail!(
                    "Leaving a call needs Discord connected (Admin → Integrations → Discord) or a leave keybind set there"
                ),
                D::PttDown | D::PttUp => anyhow::bail!(
                    "Push to talk needs its Discord keybind in Admin → Integrations → Discord (set the same one in Discord)"
                ),
            };
            let combo: Combo = key.parse().map_err(anyhow::Error::msg)?;
            match act {
                // Held for as long as the tile is.
                D::PttDown => self.with_input(move |i| combo.0.iter().try_for_each(|k| i.key(*k, true))).await,
                D::PttUp => self.with_input(move |i| combo.0.iter().rev().try_for_each(|k| i.key(*k, false))).await,
                _ => self.with_input(move |i| i.combo(&combo)).await,
            }
        };
        if r.is_ok() {
            // No live state without RPC: light the toggle as pressed.
            self.discord.state.send_modify(|s| s.guess(act));
        }
        r
    }

    pub async fn set_volume(&self, target: &str, v: f32) -> anyhow::Result<()> {
        let audio = self
            .audio
            .as_ref()
            .ok_or_else(|| anyhow!("audio unavailable"))?;
        let v = v.clamp(0.0, 1.0);
        // Silencing a device is worth a line in the log (who turned the
        // speakers to 0% is otherwise invisible: phones send dozens of
        // these per drag).
        if v <= 0.01 && (target.starts_with("out:") || target.starts_with("in:")) {
            info!(target, "volume set to {:.0}%", v * 100.0);
        }
        audio.set_volume(target, v).await?;
        Ok(())
    }

    /// Runs `f` on the input thread, in order with every other input event.
    async fn with_input<F>(&self, f: F) -> anyhow::Result<()>
    where
        F: FnOnce(&mut Input) -> mira_platform::Result<()> + Send + 'static,
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.input
            .send(Box::new(move |i| {
                let _ = tx.send(f(i));
            }))
            .map_err(|_| anyhow!("input thread stopped"))?;
        rx.await.map_err(|_| anyhow!("input unavailable"))??;
        Ok(())
    }

    /// Fire-and-forget pointer/keyboard event from touchpad mode.
    pub fn input_event(&self, msg: mira_proto::InputMsg) {
        use mira_platform::input::MouseButton;
        use mira_proto::InputMsg as M;
        let job: InputJob = Box::new(move |i| {
            let res = match msg {
                M::Move { dx, dy } => i.mouse_move(dx, dy),
                M::Button { button, down } => {
                    let b = match button {
                        1 => MouseButton::Right,
                        2 => MouseButton::Middle,
                        _ => MouseButton::Left,
                    };
                    i.mouse_button(b, down)
                }
                M::Scroll { dx, dy } => i.scroll(dx, dy),
                M::Key { key, down } => match mira_platform::keys::Key::from_name(&key) {
                    Some(k) => i.key(k, down),
                    None => Err(mira_platform::PlatformError::Other(format!(
                        "unknown key `{key}`"
                    ))),
                },
                M::Combo(c) => match c.parse::<Combo>() {
                    Ok(c) => i.combo(&c),
                    Err(e) => Err(mira_platform::PlatformError::Other(e)),
                },
                M::Text(t) => i.type_text(&t),
            };
            if let Err(e) = res {
                tracing::debug!(%e, "input event failed");
            }
        });
        let _ = self.input.send(job);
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
                (TileKind::Plugin { plugin, widget }, _) => self.plugins().card(plugin, widget),
                (_, Some(b)) if b.starts_with("hook:") => self.hooks.borrow().get(&b[5..]).cloned(),
                (_, Some(b)) if b.starts_with("obs:volume:") => {
                    self.obs.state.borrow().volumes.get(&b[11..]).map(|v| TileState::Value(*v))
                }
                (_, Some(b)) if b.starts_with("obs:") => self.obs.bound(&b[4..]).map(TileState::On),
                (_, Some(b)) if b.starts_with("discord:") => {
                    self.discord.state.borrow().bound(&b[8..]).map(TileState::On)
                }
                (TileKind::Toggle, Some("meeting")) => Some(TileState::On(self.meeting.borrow().app.is_some())),
                (_, Some("meeting")) => Some(self.meeting.borrow().card()),
                (_, Some(b)) if b.starts_with("sound:") => self.sound.bound(&b[6..]).map(TileState::On),
                (_, Some(b)) if b.starts_with("radio:") => Some(TileState::On(
                    self.radio.playing.borrow().as_deref() == Some(&b[6..]),
                )),
                (kind, Some(b)) if b.starts_with("mqtt:") => {
                    self.mqtt.value(&b[5..]).map(|p| match kind {
                        TileKind::Slider => TileState::Value(p.trim().parse().unwrap_or(0.0)),
                        TileKind::Toggle | TileKind::Button => {
                            TileState::On(crate::feeds::mqtt::truthy(&p).unwrap_or(false))
                        }
                        _ => TileState::Text(p),
                    })
                }
                (kind, Some(b)) if b.starts_with("ha:") => self.ha.entities.borrow().get(&b[3..]).map(|e| match kind {
                    TileKind::Slider => TileState::Value(e.level.unwrap_or(0.0)),
                    TileKind::Display => TileState::Text(e.text(&b[3..])),
                    _ => TileState::On(crate::ha::ha_on(&e.state)),
                }),
                (_, Some(b)) if b.starts_with("mode:") => Some(TileState::On(toggles.get(b).copied().unwrap_or(false))),
                (kind, Some(b)) if crate::desktop::Desktop::binds(b) => self.desktop.bound(kind, b),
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
        // App icons for the app dock (from the icon theme, never online).
        if let Some(app) = key.strip_prefix("icon:") {
            let app = app.to_string();
            return tokio::task::spawn_blocking(move || mira_platform::desktop::app_icon(&app)).await.ok().flatten();
        }
        if key.starts_with(crate::plugins::IMAGE) {
            return crate::plugins::image(&self.plugins(), key).await;
        }
        if let Some(b) = self.media.as_ref().and_then(|m| m.art(key)) {
            return Some(b);
        }
        if key.starts_with("https://") || key.starts_with("http://") {
            // Several phones (or a reconnect) want the same covers: one
            // fetch, shared while it runs too.
            let cell = {
                let mut cache = self.covers.lock().unwrap();
                match cache.iter().position(|(k, _)| k == key) {
                    Some(i) => cache[i].1.clone(),
                    None => {
                        if cache.len() >= 64 {
                            cache.pop_front();
                        }
                        let c = Arc::new(tokio::sync::OnceCell::new());
                        cache.push_back((key.to_string(), c.clone()));
                        c
                    }
                }
            };
            let got = cell.get_or_try_init(|| async { self.fetch_cover(key).await.ok_or(()) }).await.ok().cloned();
            // Not kept: failures (try again next time) and very large ones.
            if got.as_ref().is_none_or(|b| b.len() > 512 * 1024) {
                self.covers.lock().unwrap().retain(|(k, _)| k != key);
            }
            return got;
        }
        None
    }

    async fn fetch_cover(&self, url: &str) -> Option<Vec<u8>> {
        let resp = self
            .http
            .get(url)
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?;
        let bytes = resp.bytes().await.ok()?;
        (bytes.len() < 4 * 1024 * 1024).then(|| bytes.to_vec())
    }
}

/// The plugin widgets a tile shows (also inside a Smart Stack).
fn plugin_widgets(k: &TileKind, out: &mut Vec<(String, String)>) {
    match k {
        TileKind::Plugin { plugin, widget } => out.push((plugin.clone(), widget.clone())),
        TileKind::Feed { feed } => {
            if let Some((p, w)) = feed.strip_prefix("plugin:").and_then(|r| r.split_once('/')) {
                out.push((p.into(), w.into()));
            }
        }
        TileKind::Stack { items } => items.iter().for_each(|i| plugin_widgets(i, out)),
        _ => {}
    }
}

fn shows(k: &TileKind, id: &str) -> bool {
    match k {
        TileKind::Feed { feed } => feed == id,
        TileKind::Stack { items } => items.iter().any(|i| shows(i, id)),
        _ => false,
    }
}

/// Is the list `id` on any screen? (Those that cost something only run then.)
pub fn placed(cfg: &Config, id: &str) -> bool {
    cfg.tiles().any(|t| shows(&t.kind, id))
}

/// An action's error that the phones were already told about.
#[derive(Debug)]
struct Told(String);

impl std::fmt::Display for Told {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Told {}

fn told(hub: &Hub, e: anyhow::Error) -> anyhow::Error {
    if e.is::<Told>() {
        return e;
    }
    let text = crate::net::explain(&e);
    hub.toast(&text);
    Told(text).into()
}

type InputJob = Box<dyn FnOnce(&mut Input) + Send>;

/// One thread owns the virtual input device; jobs run strictly in order.
fn spawn_input_thread() -> std::sync::mpsc::Sender<InputJob> {
    let (tx, rx) = std::sync::mpsc::channel::<InputJob>();
    std::thread::Builder::new()
        .name("mira-input".into())
        .spawn(move || {
            let mut input: Option<Input> = None;
            for job in rx {
                if input.is_none() {
                    match Input::new() {
                        Ok(i) => input = Some(i),
                        Err(e) => {
                            warn!(%e, "input injection unavailable");
                            continue; // job dropped: its caller sees "input unavailable"
                        }
                    }
                }
                // A job that panics must not end all typing and buttons.
                let i = input.as_mut().unwrap();
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(i))).is_err() {
                    warn!("an input job failed badly; opening the input device again");
                    input = None;
                }
            }
        })
        .expect("spawn input thread");
    tx
}

/// One device's edit-mode history: layouts to go back / forward to.
#[derive(Default)]
struct EditHistory {
    undo: Vec<crate::config::LayoutCfg>,
    redo: Vec<crate::config::LayoutCfg>,
}

impl EditHistory {
    /// A change was made from [before]; a joined one is part of the step
    /// before it (no new step).
    fn record(&mut self, before: crate::config::LayoutCfg, join: bool) {
        if !join || self.undo.is_empty() {
            self.undo.push(before);
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
    }

    /// Undo ([back]) or redo from [now]: the layout to show instead.
    fn step(&mut self, back: bool, now: crate::config::LayoutCfg) -> anyhow::Result<crate::config::LayoutCfg> {
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let prev = from.pop().ok_or_else(|| anyhow!("nothing to {}", if back { "undo" } else { "redo" }))?;
        to.push(now);
        Ok(prev)
    }
}

/// Where a form's edits (and their history) go: phones and tablets get
/// their own layout the first time they change a shared one.
fn history_key(cfg: &Config, form: &str) -> String {
    if crate::config::FORMS.contains(&form) { form.to_string() } else { cfg.layout_for(form).0.to_string() }
}

/// Applies [edit] to [form]'s layout in [cfg], without history. A batch
/// stops at the first edit that fails (the caller drops the copy).
fn edit_layout(
    cfg: &mut Config,
    form: &str,
    edit: mira_proto::LayoutEdit,
    items: &dyn Fn() -> Vec<crate::catalog::Item>,
    last_removed: &std::sync::Mutex<Option<(String, String, crate::config::TileCfg)>>,
) -> anyhow::Result<()> {
    use mira_proto::LayoutEdit as E;
    let edit = match edit {
        E::Batch { edits } | E::Join { edits } => {
            for e in edits {
                edit_layout(cfg, form, e, items, last_removed)?;
            }
            return Ok(());
        }
        E::BeginEdit | E::Undo | E::Redo => anyhow::bail!("{edit:?} can't be part of a change"),
        e => e,
    };
    // Editing a fallback layout gives this form its own copy.
    let key = history_key(cfg, form);
    let mut layout = cfg.layouts[cfg.layout_for(form).0].clone();
    let page_mut = |l: &mut crate::config::LayoutCfg, id: &str| -> anyhow::Result<usize> {
        l.pages
            .iter()
            .position(|p| p.id == id)
            .ok_or_else(|| anyhow!("no page `{id}`"))
    };
    match edit {
        E::BeginEdit | E::Undo | E::Redo | E::Batch { .. } | E::Join { .. } => unreachable!(),
        E::Place { page, tiles } => {
            let i = page_mut(&mut layout, &page)?;
            for p in tiles {
                let t = layout.pages[i]
                    .tiles
                    .iter_mut()
                    .find(|t| t.id == p.tile)
                    .ok_or_else(|| anyhow!("no tile `{}` on that page", p.tile))?;
                (t.x, t.y, t.w, t.h) = (p.x, p.y, p.w, p.h);
            }
        }
        E::Add { page, catalog, at } => {
            let i = page_mut(&mut layout, &page)?;
            // Same list the gallery shows (incl. OBS, Home Assistant, feeds…).
            let item = items()
                .into_iter()
                .find(|c| c.id == catalog)
                .ok_or_else(|| anyhow!("unknown control `{catalog}`"))?;
            let (w, h) = (item.w.min(layout.cols), item.h.min(layout.rows));
            let (x, y) = match at {
                // Dropped on a spot (admin drag & drop): it has to fit there.
                Some((x, y)) => {
                    let p = &layout.pages[i];
                    let free = x + w <= layout.cols
                        && y + h <= layout.rows
                        && !p.tiles.iter().any(|o| {
                            o.x < x + w && x < o.x + o.w && o.y < y + h && y < o.y + o.h
                        });
                    if !free {
                        anyhow::bail!("no room for a {w}x{h} control there");
                    }
                    (x, y)
                }
                None => layout
                    .free_spot(&layout.pages[i], w, h)
                    .ok_or_else(|| anyhow!("no room for a {w}x{h} control on this screen"))?,
            };
            let mut tile = item.tile;
            tile.id = unique_id(&layout, &catalog);
            (tile.x, tile.y, tile.w, tile.h) = (x, y, w, h);
            layout.pages[i].tiles.push(tile);
        }
        E::AddAt { page, catalog, x, y, w, h } => {
            let i = page_mut(&mut layout, &page)?;
            let item = items()
                .into_iter()
                .find(|c| c.id == catalog)
                .ok_or_else(|| anyhow!("unknown control `{catalog}`"))?;
            let p = &layout.pages[i];
            let fits = w >= 1
                && h >= 1
                && x + w <= layout.cols
                && y + h <= layout.rows
                && !p.tiles.iter().any(|o| o.x < x + w && x < o.x + o.w && o.y < y + h && y < o.y + o.h);
            if !fits {
                anyhow::bail!("no room for a {w}x{h} widget there");
            }
            let mut tile = item.tile;
            tile.id = unique_id(&layout, &catalog);
            (tile.x, tile.y, tile.w, tile.h) = (x, y, w, h);
            layout.pages[i].tiles.push(tile);
        }
        E::Remove { tile } => {
            let mut removed = None;
            for p in &mut layout.pages {
                if let Some(i) = p.tiles.iter().position(|t| t.id == tile) {
                    removed = Some((p.id.clone(), p.tiles.remove(i)));
                }
            }
            let (page, t) = removed.ok_or_else(|| anyhow!("no tile `{tile}`"))?;
            *last_removed.lock().unwrap() = Some((key.clone(), page, t));
        }
        E::UndoRemove => {
            let (lkey, page, mut t) = last_removed
                .lock()
                .unwrap()
                .take()
                .ok_or_else(|| anyhow!("nothing to undo"))?;
            if lkey != key {
                anyhow::bail!("nothing to undo on this device");
            }
            let i = page_mut(&mut layout, &page)?;
            let p = &layout.pages[i];
            let free = !p.tiles.iter().any(|o| {
                o.x < t.x + t.w && t.x < o.x + o.w && o.y < t.y + t.h && t.y < o.y + o.h
            });
            if !free {
                (t.x, t.y) = layout
                    .free_spot(p, t.w, t.h)
                    .ok_or_else(|| anyhow!("no room to put it back"))?;
            }
            if layout
                .pages
                .iter()
                .any(|p| p.tiles.iter().any(|o| o.id == t.id))
            {
                t.id = unique_id(&layout, &t.id);
            }
            layout.pages[i].tiles.push(t);
        }
        E::MoveToPage { tile, page } => {
            let to = page_mut(&mut layout, &page)?;
            let from = layout
                .pages
                .iter()
                .position(|p| p.tiles.iter().any(|t| t.id == tile))
                .ok_or_else(|| anyhow!("no tile `{tile}`"))?;
            if from != to {
                let ti = layout.pages[from]
                    .tiles
                    .iter()
                    .position(|t| t.id == tile)
                    .unwrap();
                let mut t = layout.pages[from].tiles.remove(ti);
                let (x, y) =
                    layout
                        .free_spot(&layout.pages[to], t.w, t.h)
                        .ok_or_else(|| {
                            anyhow!(
                                "no room for a {}x{} control on “{}”",
                                t.w,
                                t.h,
                                layout.pages[to].name
                            )
                        })?;
                (t.x, t.y) = (x, y);
                layout.pages[to].tiles.push(t);
            }
        }
        E::SetLabel { tile, label } => {
            let t = layout
                .pages
                .iter_mut()
                .flat_map(|p| p.tiles.iter_mut())
                .find(|t| t.id == tile)
                .ok_or_else(|| anyhow!("no tile `{tile}`"))?;
            t.label = label.trim().chars().take(40).collect();
        }
        E::SetView { tile, view } => {
            let t = layout
                .pages
                .iter_mut()
                .flat_map(|p| p.tiles.iter_mut())
                .find(|t| t.id == tile)
                .ok_or_else(|| anyhow!("no tile `{tile}`"))?;
            const WEATHER: [&str; 5] = ["sky", "sun", "hourly", "week", "text"];
            const MUSIC: [&str; 4] = ["vinyl", "visualizer", "lyrics", "upnext"];
            let weather = matches!(t.kind, TileKind::Weather | TileKind::WeatherView { .. });
            let music = matches!(t.kind, TileKind::NowPlaying | TileKind::MusicView { .. });
            t.kind = match view.as_str() {
                "weather" if weather => TileKind::Weather,
                v if weather && WEATHER.contains(&v) => TileKind::WeatherView { view: v.into() },
                "player" if music => TileKind::NowPlaying,
                v if music && MUSIC.contains(&v) => TileKind::MusicView { view: v.into() },
                _ => anyhow::bail!("`{tile}` can't be shown as `{view}`"),
            };
        }
        E::AddPage { name } => {
            let id = unique_id(&layout, "page");
            layout.pages.push(crate::config::PageCfg {
                id,
                name,
                apps: vec![],
                tiles: vec![],
                parent: None,
            });
        }
        E::AddPageBelow { name, parent } => {
            let i = page_mut(&mut layout, &parent)?;
            // Sub-pages hang off a top-level screen.
            let parent = layout.pages[i].parent.clone().unwrap_or(parent);
            let id = unique_id(&layout, "page");
            // After the parent's last sub-page.
            let at = layout.pages.iter().rposition(|p| p.id == parent || p.parent.as_deref() == Some(parent.as_str())).map_or(layout.pages.len(), |k| k + 1);
            layout.pages.insert(at, crate::config::PageCfg { id, name, apps: vec![], tiles: vec![], parent: Some(parent) });
        }
        E::RemovePage { page } => {
            if layout.pages.len() <= 1 {
                anyhow::bail!("can't remove the last screen");
            }
            let i = page_mut(&mut layout, &page)?;
            let gone = layout.pages.remove(i);
            // Its sub-pages become screens of their own.
            for p in layout.pages.iter_mut().filter(|p| p.parent.as_deref() == Some(gone.id.as_str())) {
                p.parent = None;
            }
        }
        E::RenamePage { page, name } => {
            let i = page_mut(&mut layout, &page)?;
            layout.pages[i].name = name;
        }
        E::SetPageApps { page, apps } => {
            let i = page_mut(&mut layout, &page)?;
            layout.pages[i].apps = apps
                .into_iter()
                .map(|a| a.trim().to_lowercase())
                .filter(|a| !a.is_empty())
                .collect();
        }
        E::MovePage { page, index } => {
            let i = page_mut(&mut layout, &page)?;
            let p = layout.pages.remove(i);
            layout
                .pages
                .insert((index as usize).min(layout.pages.len()), p);
        }
    }
    cfg.layouts.insert(key, layout);
    Ok(())
}

/// `<prefix>-<n>` not used by any tile or page in the layout.
fn unique_id(layout: &crate::config::LayoutCfg, prefix: &str) -> String {
    let taken: std::collections::HashSet<&str> = layout
        .pages
        .iter()
        .flat_map(|p| std::iter::once(p.id.as_str()).chain(p.tiles.iter().map(|t| t.id.as_str())))
        .collect();
    (1..)
        .map(|n| format!("{prefix}-{n}"))
        .find(|id| !taken.contains(id.as_str()))
        .unwrap()
}

/// How long a press must last to count as a hold.
const HOLD: std::time::Duration = std::time::Duration::from_millis(350);

/// Broadcasts first, then saves: phones (on other workers) start sending
/// the change while the backup and the write happen here. The save still
/// completes before this returns, under the caller's config lock, so saves
/// stay in order. If it fails, the old config comes back, so memory, disk
/// and phones agree again, as when nothing was broadcast before the save.
fn commit_config(tx: &watch::Sender<Arc<Config>>, path: &std::path::Path, mut cfg: Config) -> anyhow::Result<()> {
    cfg.number_parts();
    cfg.validate().map_err(anyhow::Error::msg)?;
    let cfg = Arc::new(cfg);
    let old = tx.send_replace(cfg.clone());
    if let Err(e) = cfg.save(path) {
        tx.send_replace(old);
        return Err(e);
    }
    info!("config updated");
    Ok(())
}

/// [`Hub::update_config`], on its parts (so tests need no Hub).
pub(crate) fn update_config_in(
    lock: &std::sync::Mutex<()>,
    tx: &watch::Sender<Arc<Config>>,
    path: &std::path::Path,
    f: impl FnOnce(&mut Config) -> bool,
) -> anyhow::Result<()> {
    let _g = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = (**tx.borrow()).clone();
    if !f(&mut cfg) {
        return Ok(());
    }
    commit_config(tx, path, cfg)
}

/// A toggle bound to a mute (`mute:…`) whose press toggles it: tap toggles,
/// holding flips it only while held.
fn is_mute_toggle(t: &crate::config::TileCfg) -> bool {
    t.kind == TileKind::Toggle
        && t.bind.as_deref().is_some_and(|b| b.starts_with("mute:"))
        && matches!(&t.on_press, Some(Action::Mute { mute: None, .. }))
}

#[cfg(test)]
mod hold_tests {
    #[test]
    fn mute_toggles_hold_others_dont() {
        let c = crate::config::Config::starter();
        let mic = c.tile("phone", "home-mic").unwrap();
        assert!(super::is_mute_toggle(mic));
        let speaker = c.tile("phone", "home-speaker").unwrap();
        assert!(super::is_mute_toggle(speaker));
        let clock = c.tile("phone", "home-clock").unwrap();
        assert!(!super::is_mute_toggle(clock));
    }
}

#[cfg(test)]
mod edit_tests {
    use super::*;
    use mira_proto::LayoutEdit as E;

    fn apply(cfg: &mut Config, edit: E) -> anyhow::Result<()> {
        edit_layout(cfg, "phone", edit, &Vec::new, &Default::default())
    }

    fn pages(cfg: &Config) -> Vec<(String, Vec<String>)> {
        cfg.layouts[cfg.layout_for("phone").0].pages.iter().map(|p| (p.id.clone(), p.tiles.iter().map(|t| t.id.clone()).collect())).collect()
    }

    #[test]
    fn carrying_onto_a_new_screen_is_one_step() {
        let mut cfg = Config::starter();
        let start = cfg.layouts[cfg.layout_for("phone").0].clone();
        let first = start.pages[0].id.clone();
        let tile = start.pages[0].tiles[0].id.clone();
        let mut h = EditHistory::default();
        // Held at the edge: a new screen…
        let before = cfg.layouts[cfg.layout_for("phone").0].clone();
        apply(&mut cfg, E::AddPage { name: "Screen 9".into() }).unwrap();
        h.record(before, false);
        let new = pages(&cfg).last().unwrap().0.clone();
        // …and the widget let go there (moved, then placed where the finger was).
        let before = cfg.layouts["phone"].clone();
        let moved = E::Join { edits: vec![E::MoveToPage { tile: tile.clone(), page: new.clone() }] };
        apply(&mut cfg, moved).unwrap();
        h.record(before, true);
        assert!(pages(&cfg).iter().any(|(p, ts)| *p == new && ts.contains(&tile)));
        assert_eq!(h.undo.len(), 1, "one step");
        // One undo: back to before the screen was made.
        let back = h.step(true, cfg.layouts["phone"].clone()).unwrap();
        assert_eq!(back.pages.len(), start.pages.len());
        assert!(back.pages.iter().any(|p| p.id == first && p.tiles.iter().any(|t| t.id == tile)));
        assert!(h.step(true, back).is_err(), "nothing more to undo");
    }

    #[test]
    fn a_batch_is_all_or_nothing() {
        let mut cfg = Config::starter();
        let l = cfg.layouts[cfg.layout_for("phone").0].clone();
        let (a, b) = (l.pages[0].id.clone(), l.pages.get(1).map(|p| p.id.clone()));
        let tile = l.pages[0].tiles[0].id.clone();
        let mut copy = cfg.clone();
        let edits = vec![
            E::MoveToPage { tile: tile.clone(), page: b.clone().unwrap_or(a.clone()) },
            E::Place { page: "nowhere".into(), tiles: vec![] },
        ];
        assert!(apply(&mut copy, E::Batch { edits }).is_err());
        // The caller keeps its own copy: nothing moved.
        assert_eq!(pages(&cfg), pages(&Config::starter()));
        // Undo/redo can't hide inside a batch.
        assert!(apply(&mut cfg, E::Batch { edits: vec![E::Undo] }).is_err());
    }

    #[test]
    fn a_join_with_nothing_before_it_is_a_step() {
        let mut h = EditHistory::default();
        let l = Config::starter().layouts.values().next().unwrap().clone();
        h.record(l.clone(), true);
        assert_eq!(h.undo.len(), 1);
        h.redo.push(l.clone());
        h.record(l, true);
        assert_eq!(h.undo.len(), 1);
        assert!(h.redo.is_empty(), "a change clears redo");
    }
}

#[cfg(test)]
mod config_write_tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mira-cfg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// An update works on the config as it is when it's applied, so a
    /// change made while a Connect was probing survives it.
    #[test]
    fn update_keeps_a_concurrent_change() {
        let d = tmp("update");
        let path = d.join("config.json");
        let tx = watch::Sender::new(Arc::new(Config::starter()));
        let lock = std::sync::Mutex::new(());
        // (Connect starts probing here.) Meanwhile, the update URL is set.
        update_config_in(&lock, &tx, &path, |c| {
            c.update_url = Some("http://192.168.1.2/mira.json".into());
            true
        })
        .unwrap();
        // The probe ends; only the music settings change.
        update_config_in(&lock, &tx, &path, |c| {
            c.integrations.music.get_or_insert_default().cider = Some("tok".into());
            true
        })
        .unwrap();
        let saved = Config::load_or_init(&path).unwrap();
        assert!(saved.update_url.is_some() && tx.borrow().update_url.is_some(), "the change survived");
        assert_eq!(saved.integrations.music.unwrap().cider.as_deref(), Some("tok"));
        let _ = std::fs::remove_dir_all(d);
    }
}
