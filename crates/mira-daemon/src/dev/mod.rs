//! Dev tools on the phone: project tasks (start/stop, state, logs),
//! Docker/Podman containers and systemd services.
//!
//! Phones see them as list feeds (`dev:tasks`, `dev:docker`,
//! `dev:services`) and one feed per chosen task (`task:<id>`); taps come
//! back as `<op>:<target>` (e.g. `toggle:task:mira/pnpm:dev`). Logs go to
//! the phone that asks (`ClientMsg::Logs`). Targets:
//!
//! * `task:<id>`: a task found in a project folder
//! * `docker:<name>`: a container
//! * `server:<pid>.<start>`: a dev server somebody started (see servers.rs)
//! * `service:user:<unit>` / `service:system:<unit>`: a systemd unit

pub mod admin;
pub mod docker;
pub mod open;
pub mod servers;
pub mod systemd;
pub mod tasks;

use crate::config::{Config, TileCfg};
use crate::hub::Hub;
use anyhow::{Result, anyhow, bail};
use mira_proto::{Feed, FeedItem, ServerMsg, TileKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tracing::warn;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct DevCfg {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<tasks::Project>,
    /// Present = show containers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docker: Option<docker::DockerCfg>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<systemd::ServiceRef>,
    /// Show the dev servers that run, whoever started them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub servers: bool,
    /// Open a project from the phone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<open::OpenCfg>,
}

impl DevCfg {
    pub fn is_empty(&self) -> bool {
        self.projects.is_empty() && self.docker.is_none() && self.services.is_empty() && !self.servers && self.open.is_none()
    }
}

const OPS: &[&str] = &["start", "stop", "restart", "toggle"];

// ---- shared state ----------------------------------------------------------------

static RUNNER: LazyLock<tasks::Runner> = LazyLock::new(Default::default);

pub fn runner() -> &'static tasks::Runner {
    &RUNNER
}

/// Daemon exit: stops every running task's process group (TERM, then
/// KILL). Part of mirad's own shutdown, so nothing else is cut short.
pub async fn shutdown() {
    let _ = tokio::task::spawn_blocking(|| runner().kill_all()).await;
}

static PHONES: LazyLock<watch::Sender<usize>> = LazyLock::new(|| watch::Sender::new(0));

/// How many phones are connected (pollers like GitHub only run then).
pub fn phones() -> watch::Receiver<usize> {
    PHONES.subscribe()
}

/// Counts one connected phone while alive.
pub struct PhoneGuard(());

impl PhoneGuard {
    pub fn new() -> Self {
        PHONES.send_modify(|n| *n += 1);
        Self(())
    }
}

impl Drop for PhoneGuard {
    fn drop(&mut self) {
        PHONES.send_modify(|n| *n = n.saturating_sub(1));
    }
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct DockerState {
    pub on: bool,
    pub socket: String,
    pub error: String,
    pub containers: Vec<docker::Container>,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct ServicesState {
    pub error: String,
    pub units: Vec<systemd::UnitStatus>,
}

static DOCKER: LazyLock<watch::Sender<DockerState>> = LazyLock::new(Default::default);
static ENGINE: Mutex<Option<Arc<docker::Engine>>> = Mutex::new(None);
static SERVICES: LazyLock<watch::Sender<ServicesState>> = LazyLock::new(Default::default);

pub fn docker_state() -> DockerState {
    DOCKER.borrow().clone()
}

pub fn services_state() -> ServicesState {
    SERVICES.borrow().clone()
}

fn engine() -> Result<Arc<docker::Engine>> {
    ENGINE.lock().unwrap().clone().ok_or_else(|| {
        anyhow!("Docker isn't available (turn it on under Dev, or no socket was found)")
    })
}

/// Detected tasks per project (path + name), refreshed on demand.
type Detected = HashMap<(String, String), Vec<tasks::TaskDef>>;
static DEFS: LazyLock<Mutex<Detected>> = LazyLock::new(Default::default);

pub fn project_tasks(p: &tasks::Project, fresh: bool) -> Vec<tasks::TaskDef> {
    let key = (p.path.clone(), p.name.clone());
    if !fresh && let Some(v) = DEFS.lock().unwrap().get(&key) {
        return v.clone();
    }
    let v = tasks::detect(p);
    DEFS.lock().unwrap().insert(key, v.clone());
    v
}

/// The tasks picked for the phones, in project order.
pub fn chosen(cfg: &DevCfg) -> Vec<tasks::TaskDef> {
    let mut out = Vec::new();
    for p in &cfg.projects {
        let all = project_tasks(p, false);
        for id in &p.tasks {
            if let Some(d) = all.iter().find(|d| &d.id == id) {
                out.push(d.clone());
            }
        }
    }
    out
}

fn find_task(cfg: &DevCfg, id: &str, chosen_only: bool) -> Option<tasks::TaskDef> {
    cfg.projects
        .iter()
        .filter(|p| !chosen_only || p.tasks.iter().any(|t| t == id))
        .flat_map(|p| project_tasks(p, false))
        .find(|d| d.id == id)
}

/// Whether a phone may touch this target (only what the admin panel put
/// on the phones; rules and buttons set up in the admin panel may do more).
fn phone_may(cfg: &DevCfg, target: &str) -> bool {
    if let Some(id) = target.strip_prefix("task:") {
        return find_task(cfg, id, true).is_some();
    }
    if let Some(name) = target.strip_prefix("docker:") {
        return cfg
            .docker
            .as_ref()
            .is_some_and(|d| d.only.is_empty() || d.only.iter().any(|o| o == name));
    }
    if target.starts_with("server:") {
        // (op and logs only know those in the list)
        return cfg.servers;
    }
    systemd::ServiceRef::parse(target).is_some_and(|s| cfg.services.contains(&s))
}

// ---- operations ----------------------------------------------------------------------

/// start / stop / restart / toggle a target.
pub async fn op(hub: &Hub, target: &str, op: &str, from_phone: bool) -> Result<()> {
    if !OPS.contains(&op) {
        bail!("unknown operation `{op}` (start, stop, restart, toggle)");
    }
    let cfg = hub.config.borrow().integrations.dev.clone();
    if from_phone && !phone_may(&cfg, target) {
        bail!("{target} isn't on the phones (pick it under Dev in the admin panel)");
    }
    if let Some(id) = target.strip_prefix("task:") {
        let def = find_task(&cfg, id, false).ok_or_else(|| anyhow!("no task `{id}`"))?;
        let r = runner();
        match op {
            "start" => r.start(&def)?,
            "stop" => r.stop(id)?,
            "toggle" if r.running(id) => r.stop(id)?,
            "toggle" => r.start(&def)?,
            _ => {
                r.stop(id)?;
                for _ in 0..70 {
                    if !r.running(id) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                r.start(&def)?;
            }
        }
        return Ok(());
    }
    if let Some(name) = target.strip_prefix("docker:") {
        let e = engine()?;
        let op = match op {
            "toggle" => {
                let running = DOCKER
                    .borrow()
                    .containers
                    .iter()
                    .any(|c| c.name == name && c.state == "running");
                if running { "stop" } else { "start" }
            }
            o => o,
        };
        return e.op(name, op).await;
    }
    if target.starts_with("server:") {
        let s = servers::find(target).ok_or_else(|| anyhow!("That server has stopped already"))?;
        if !matches!(op, "stop" | "toggle") {
            bail!("Mira didn't start {}, so it can only stop it", s.name);
        }
        return servers::stop(&s).await;
    }
    if let Some(s) = systemd::ServiceRef::parse(target) {
        let op = match op {
            "toggle" => {
                let active = systemd::status(&s).await?.active;
                if active == "active" || active == "activating" || active == "reloading" {
                    "stop"
                } else {
                    "start"
                }
            }
            o => o,
        };
        return systemd::op(&s, op).await;
    }
    bail!("unknown target `{target}`")
}

/// (title, last lines) for a target.
pub async fn logs(hub: &Hub, source: &str, from_phone: bool) -> Result<(String, Vec<String>)> {
    let cfg = hub.config.borrow().integrations.dev.clone();
    if from_phone && !phone_may(&cfg, source) {
        bail!("{source} isn't on the phones");
    }
    if let Some(id) = source.strip_prefix("task:") {
        let def = find_task(&cfg, id, false).ok_or_else(|| anyhow!("no task `{id}`"))?;
        return Ok((def.label, runner().log(id)));
    }
    if let Some(name) = source.strip_prefix("docker:") {
        return Ok((
            name.to_string(),
            engine()?.logs(name, tasks::LOG_LINES).await?,
        ));
    }
    if source.starts_with("server:") {
        let s = servers::find(source).ok_or_else(|| anyhow!("That server has stopped"))?;
        return Ok((s.name.clone(), s.about()));
    }
    if let Some(s) = systemd::ServiceRef::parse(source) {
        return Ok((s.unit.clone(), systemd::logs(&s, tasks::LOG_LINES).await?));
    }
    bail!("unknown log source `{source}`")
}

/// Stops sending logs when dropped.
pub struct Follow(tokio::task::AbortHandle);

impl Drop for Follow {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Sends `source`'s logs to one phone now and whenever they change
/// (tasks: on new output, at most twice a second; containers and
/// services: checked every 2 s) until dropped.
pub fn follow(hub: Arc<Hub>, session: mira_link::SessionHandle, source: String) -> Follow {
    let h = tokio::spawn(async move {
        let mut changed = runner().changed.subscribe();
        let mut last: Option<Vec<String>> = None;
        loop {
            let (title, lines) = match logs(&hub, &source, true).await {
                Ok(x) => x,
                Err(e) => (source.clone(), vec![format!("{e:#}")]),
            };
            if last.as_ref() != Some(&lines) {
                let msg = ServerMsg::Logs {
                    source: source.clone(),
                    title,
                    lines: lines.clone(),
                };
                if session.send(mira_proto::encode(&msg)).await.is_err() {
                    return;
                }
                last = Some(lines);
            }
            if source.starts_with("task:") {
                if changed.changed().await.is_err() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            } else {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    });
    Follow(h.abort_handle())
}

// ---- feeds ----------------------------------------------------------------------------

fn task_item(d: &tasks::TaskDef, st: &tasks::Status) -> FeedItem {
    use tasks::RunState as S;
    let (trailing, accent) = match st.state {
        S::Running => ("running".to_string(), "green"),
        S::Failed => (
            st.exit
                .map(|c| format!("exit {c}"))
                .unwrap_or_else(|| "failed".into()),
            "red",
        ),
        S::Done => ("done".into(), "blue"),
        S::Stopped => ("stopped".into(), ""),
        S::Idle => (String::new(), ""),
    };
    let live = matches!(st.state, S::Running | S::Failed) && !st.last_line.is_empty();
    FeedItem {
        title: d.label.clone(),
        sub: if live {
            st.last_line.clone()
        } else {
            d.cmd.clone()
        },
        trailing,
        accent: accent.into(),
        tap: Some(format!("toggle:task:{}", d.id)),
        image: None,
    }
}

/// Feeds for the tasks list and each chosen task.
pub fn task_feeds(cfg: &DevCfg) -> BTreeMap<String, Feed> {
    let mut out = BTreeMap::new();
    if cfg.projects.is_empty() {
        return out;
    }
    let defs = chosen(cfg);
    let mut items = Vec::new();
    let (mut running, mut failed) = (0, 0);
    for d in &defs {
        let st = runner().status(&d.id);
        match st.state {
            tasks::RunState::Running => running += 1,
            tasks::RunState::Failed => failed += 1,
            _ => {}
        }
        let item = task_item(d, &st);
        let status = match st.state {
            tasks::RunState::Idle => "not started".to_string(),
            _ => item.trailing.clone(),
        };
        out.insert(
            format!("task:{}", d.id),
            Feed {
                title: d.label.clone(),
                status,
                items: vec![item.clone()],
            },
        );
        items.push(item);
    }
    let status = match (running, failed) {
        (0, 0) if defs.is_empty() => "pick tasks in the admin panel".to_string(),
        (0, 0) => format!("{} tasks", defs.len()),
        (r, 0) => format!("{r} running"),
        (0, f) => format!("{f} failed"),
        (r, f) => format!("{r} running · {f} failed"),
    };
    out.insert(
        "dev:tasks".into(),
        Feed {
            title: "Tasks".into(),
            status,
            items,
        },
    );
    out
}

/// Replaces every feed whose id starts with one of `prefixes` by `want`.
fn sync_feeds(hub: &Hub, prefixes: &[&str], want: BTreeMap<String, Feed>) {
    hub.feeds.send_if_modified(|m| {
        let before = m.len();
        m.retain(|k, _| !prefixes.iter().any(|p| k.starts_with(p)) || want.contains_key(k));
        let mut changed = m.len() != before;
        for (k, f) in want {
            if m.get(&k) != Some(&f) {
                m.insert(k, f);
                changed = true;
            }
        }
        changed
    });
}

fn docker_feed(st: &DockerState, cfg: &docker::DockerCfg) -> Feed {
    let shown: Vec<_> = st
        .containers
        .iter()
        .filter(|c| cfg.only.is_empty() || cfg.only.contains(&c.name))
        .collect();
    let running = shown.iter().filter(|c| c.state == "running").count();
    Feed {
        title: "Containers".into(),
        status: if st.error.is_empty() {
            format!("{running}/{} running", shown.len())
        } else {
            st.error.clone()
        },
        items: shown
            .iter()
            .map(|c| FeedItem {
                title: c.name.clone(),
                sub: format!("{} · {}", c.image, c.status),
                trailing: c.state.clone(),
                accent: match c.state.as_str() {
                    "running" => "green",
                    "restarting" | "paused" => "orange",
                    "exited" if !c.status.contains("(0)") => "red",
                    _ => "",
                }
                .into(),
                tap: Some(format!("toggle:docker:{}", c.name)),
                image: None,
            })
            .collect(),
    }
}

fn services_feed(st: &ServicesState) -> Feed {
    let active = st.units.iter().filter(|u| u.active == "active").count();
    Feed {
        title: "Services".into(),
        status: if st.error.is_empty() {
            format!("{active}/{} active", st.units.len())
        } else {
            st.error.clone()
        },
        items: st
            .units
            .iter()
            .map(|u| {
                let r = systemd::ServiceRef {
                    unit: u.unit.clone(),
                    system: u.system,
                };
                FeedItem {
                    title: if u.description.is_empty() {
                        u.unit.clone()
                    } else {
                        u.description.clone()
                    },
                    sub: format!("{}{}", u.unit, if u.system { " · system" } else { "" }),
                    trailing: if u.sub.is_empty() {
                        u.active.clone()
                    } else {
                        u.sub.clone()
                    },
                    accent: match u.active.as_str() {
                        "active" => "green",
                        "failed" | "not-found" => "red",
                        "activating" | "deactivating" | "reloading" => "blue",
                        _ => "",
                    }
                    .into(),
                    tap: Some(format!("toggle:{}", r.source())),
                    image: None,
                }
            })
            .collect(),
    }
}

// ---- catalog --------------------------------------------------------------------------

/// Gallery entries for what's set up under Dev (and GitHub CI).
pub fn catalog(hub: &Hub) -> Vec<crate::catalog::Item> {
    let cfg = hub.config.borrow().clone();
    let dev = &cfg.integrations.dev;
    let feed = |feed: String, name: String, label: String, w: u8, h: u8| crate::catalog::Item {
        id: format!("feed:{feed}:{w}x{h}"),
        name,
        category: "Dev".into(),
        w,
        h,
        tile: TileCfg {
            id: String::new(),
            x: 0,
            y: 0,
            w: 1,
            h: 1,
            label,
            icon: None,
            kind: TileKind::Feed { feed },
            bind: None,
            on_press: None,
            on_release: None,
            off_press: None,
        parts: vec![],
        },
    };
    let mut v = Vec::new();
    if !dev.projects.is_empty() {
        v.push(feed(
            "dev:tasks".into(),
            "Dev tasks".into(),
            "Tasks".into(),
            4,
            4,
        ));
        for d in chosen(dev) {
            v.push(feed(
                format!("task:{}", d.id),
                format!("Task: {}", d.label),
                d.label.clone(),
                2,
                1,
            ));
            v.push(feed(
                format!("task:{}", d.id),
                format!("Task: {} (large)", d.label),
                d.label,
                2,
                2,
            ));
        }
    }
    if dev.docker.is_some() {
        v.push(feed(
            "dev:docker".into(),
            "Containers".into(),
            "Containers".into(),
            4,
            4,
        ));
    }
    if dev.servers {
        v.push(feed(servers::FEED.into(), "Running dev servers".into(), "Dev servers".into(), 4, 3));
    }
    if dev.open.is_some() {
        v.push(feed(open::FEED.into(), "Open a project".into(), "Projects".into(), 4, 4));
    }
    if !dev.services.is_empty() {
        v.push(feed(
            "dev:services".into(),
            "Services".into(),
            "Services".into(),
            4,
            4,
        ));
    }
    if cfg
        .integrations
        .github
        .as_ref()
        .is_some_and(|g| !g.repos.is_empty())
    {
        v.push(feed(
            "github:ci".into(),
            "CI status (repos)".into(),
            "CI".into(),
            4,
            2,
        ));
    }
    v
}

// ---- background work -------------------------------------------------------------

/// Waits until `pick(config)` changes.
async fn until_changed<T: PartialEq>(
    rx: &mut watch::Receiver<Arc<Config>>,
    pick: impl Fn(&Config) -> T,
) {
    let now = pick(&rx.borrow_and_update());
    loop {
        if rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
        if pick(&rx.borrow_and_update()) != now {
            return;
        }
    }
}

pub fn home() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(Into::into)
}

/// Waits until a phone is here and `wanted(config)`. Meanwhile the list
/// `id` is gone, and `off` runs.
pub async fn while_watched(hub: &Hub, id: &str, wanted: impl Fn(&Config) -> bool, off: impl Fn()) {
    let (mut cfg, mut here) = (hub.config.subscribe(), phones());
    loop {
        if *here.borrow_and_update() > 0 && wanted(&cfg.borrow_and_update()) {
            return;
        }
        hub.feeds.send_if_modified(|m| m.remove(id).is_some());
        off();
        tokio::select! {
            r = cfg.changed() => if r.is_err() { std::future::pending::<()>().await },
            r = here.changed() => if r.is_err() { std::future::pending::<()>().await },
        }
    }
}

pub fn spawn(hub: Arc<Hub>) {
    for prefix in ["dev:", "task:"] {
        let h = hub.clone();
        hub.on_feed_tap(
            prefix,
            Arc::new(move |tap: String| {
                let h = h.clone();
                Box::pin(async move {
                    let (o, target) = tap.split_once(':').ok_or_else(|| anyhow!("bad tap"))?;
                    op(&h, target, o, true).await
                })
            }),
        );
    }
    spawn_tasks(hub.clone());
    spawn_docker(hub.clone());
    servers::spawn(hub.clone());
    open::spawn(hub.clone());
    spawn_services(hub);
}

fn spawn_tasks(hub: Arc<Hub>) {
    // Feeds: on config changes and task changes (coalesced to 1/s).
    let h = hub.clone();
    tokio::spawn(async move {
        let mut cfg_rx = h.config.subscribe();
        let mut changed = runner().changed.subscribe();
        let mut last_dev = None;
        loop {
            let dev = cfg_rx.borrow_and_update().integrations.dev.clone();
            if last_dev.as_ref() != Some(&dev.projects) {
                for p in &dev.projects {
                    project_tasks(p, true);
                }
                last_dev = Some(dev.projects.clone());
            }
            sync_feeds(&h, &["task:", "dev:tasks"], task_feeds(&dev));
            tokio::select! {
                Ok(()) = cfg_rx.changed() => {}
                Ok(()) = changed.changed() => {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    changed.borrow_and_update();
                }
            }
        }
    });
    // State changes: rules and a toast when something finishes.
    tokio::spawn(async move {
        let mut rx = runner().transitions.subscribe();
        loop {
            let (id, label, state) = match rx.recv().await {
                Ok(x) => x,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => return,
            };
            match state {
                tasks::RunState::Failed => {
                    let code = runner().status(&id).exit;
                    hub.toast(match code {
                        Some(c) => format!("✗ {label} failed (exit {c})"),
                        None => format!("✗ {label} failed"),
                    });
                }
                tasks::RunState::Done => hub.toast(format!("✓ {label} done")),
                _ => {}
            }
            crate::rules::happen(crate::rules::Happening::Task {
                id,
                label,
                state: state.name().into(),
            });
        }
    });
}

fn spawn_docker(hub: Arc<Hub>) {
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        let pick = |c: &Config| c.integrations.dev.docker.clone();
        loop {
            let Some(dc) = pick(&cfg_rx.borrow_and_update()) else {
                *ENGINE.lock().unwrap() = None;
                DOCKER.send_replace(DockerState::default());
                sync_feeds(&hub, &["dev:docker"], BTreeMap::new());
                until_changed(&mut cfg_rx, pick).await;
                continue;
            };
            let publish = |st: DockerState| {
                let f = docker_feed(&st, &dc);
                DOCKER.send_replace(st);
                sync_feeds(
                    &hub,
                    &["dev:docker"],
                    BTreeMap::from([("dev:docker".to_string(), f)]),
                );
            };
            let retry = |cfg_rx: &mut watch::Receiver<Arc<Config>>, secs| {
                let mut rx = cfg_rx.clone();
                async move {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(secs)) => {}
                        _ = until_changed(&mut rx, pick) => {}
                    }
                }
            };
            let Some(sock) = docker::find_socket(&dc) else {
                *ENGINE.lock().unwrap() = None;
                publish(DockerState {
                    on: true,
                    error: "no Docker or Podman socket found".into(),
                    ..Default::default()
                });
                retry(&mut cfg_rx, 300).await;
                continue;
            };
            let e = match docker::Engine::new(&sock) {
                Ok(e) => Arc::new(e),
                Err(err) => {
                    publish(DockerState {
                        on: true,
                        error: format!("{err:#}"),
                        ..Default::default()
                    });
                    retry(&mut cfg_rx, 300).await;
                    continue;
                }
            };
            *ENGINE.lock().unwrap() = Some(e.clone());
            let socket = sock.display().to_string();
            let refresh = || async {
                match e.list().await {
                    Ok(containers) => DockerState {
                        on: true,
                        socket: socket.clone(),
                        error: String::new(),
                        containers,
                    },
                    Err(err) => DockerState {
                        on: true,
                        socket: socket.clone(),
                        error: format!("{err:#}"),
                        containers: vec![],
                    },
                }
            };
            let st = refresh().await;
            let ok = st.error.is_empty();
            publish(st);
            if !ok {
                retry(&mut cfg_rx, 60).await;
                continue;
            }
            // Live: one event stream; re-list shortly after events.
            let mut events = match e.events().await {
                Ok(r) => r,
                Err(err) => {
                    warn!("docker events: {err:#}");
                    retry(&mut cfg_rx, 60).await;
                    continue;
                }
            };
            let mut buf: Vec<u8> = Vec::new();
            let mut dirty = false;
            let mut cfg_watch = cfg_rx.clone();
            let cfg_change = until_changed(&mut cfg_watch, pick);
            tokio::pin!(cfg_change);
            loop {
                tokio::select! {
                    chunk = events.chunk() => match chunk {
                        Ok(Some(b)) => {
                            buf.extend_from_slice(&b);
                            while let Some(i) = buf.iter().position(|c| *c == b'\n') {
                                let line: Vec<u8> = buf.drain(..=i).collect();
                                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&line)
                                    && let Some((name, state)) = docker::event_change(&v)
                                {
                                    crate::rules::happen(crate::rules::Happening::Container { name, state });
                                }
                            }
                            dirty = true;
                        }
                        _ => break,
                    },
                    _ = tokio::time::sleep(Duration::from_millis(300)), if dirty => {
                        dirty = false;
                        publish(refresh().await);
                    }
                    _ = &mut cfg_change => break,
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

fn spawn_services(hub: Arc<Hub>) {
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        let pick = |c: &Config| c.integrations.dev.services.clone();
        loop {
            let units = pick(&cfg_rx.borrow_and_update());
            if units.is_empty() {
                SERVICES.send_replace(ServicesState::default());
                sync_feeds(&hub, &["dev:services"], BTreeMap::new());
                until_changed(&mut cfg_rx, pick).await;
                continue;
            }
            let refresh = || async {
                let mut st = ServicesState::default();
                for u in &units {
                    match systemd::status(u).await {
                        Ok(s) => st.units.push(s),
                        Err(e) => {
                            st.error = format!("{e:#}");
                            st.units.push(systemd::UnitStatus {
                                unit: u.unit.clone(),
                                system: u.system,
                                active: "unknown".into(),
                                ..Default::default()
                            });
                        }
                    }
                }
                let f = services_feed(&st);
                SERVICES.send_replace(st);
                sync_feeds(
                    &hub,
                    &["dev:services"],
                    BTreeMap::from([("dev:services".to_string(), f)]),
                );
            };
            let mut stream = match systemd::changes(&units).await {
                Ok(s) => Some(s),
                Err(e) => {
                    warn!("systemd: {e:#}");
                    None
                }
            };
            refresh().await;
            let mut cfg_watch = cfg_rx.clone();
            let cfg_change = until_changed(&mut cfg_watch, pick);
            tokio::pin!(cfg_change);
            loop {
                tokio::select! {
                    _ = async {
                        match stream.as_mut() {
                            Some(s) => systemd::next(s).await,
                            // No bus: look again now and then.
                            None => tokio::time::sleep(Duration::from_secs(300)).await,
                        }
                    } => {
                        // A start/stop sends a burst of changes: settle first.
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        refresh().await;
                        if stream.is_none() { break; }
                    }
                    _ = &mut cfg_change => break,
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feeds_for_tasks_and_targets() {
        let dir = std::env::temp_dir().join(format!("mira-dev-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("justfile"), "serve:\n  echo\nlint:\n  echo\n").unwrap();
        let cfg = DevCfg {
            projects: vec![tasks::Project {
                path: dir.display().to_string(),
                name: "p".into(),
                tasks: vec!["p/just:serve".into(), "p/just:gone".into()],
            }],
            docker: Some(docker::DockerCfg {
                socket: String::new(),
                only: vec!["db".into()],
            }),
            services: vec![systemd::ServiceRef {
                unit: "a.service".into(),
                system: false,
            }],
            ..Default::default()
        };
        let f = task_feeds(&cfg);
        assert_eq!(
            f["dev:tasks"].items.len(),
            1,
            "unknown chosen ids are skipped"
        );
        assert_eq!(
            f["dev:tasks"].items[0].tap.as_deref(),
            Some("toggle:task:p/just:serve")
        );
        assert_eq!(f["task:p/just:serve"].status, "not started");
        assert!(phone_may(&cfg, "task:p/just:serve"));
        assert!(
            !phone_may(&cfg, "task:p/just:lint"),
            "not picked for phones"
        );
        assert!(phone_may(&cfg, "docker:db") && !phone_may(&cfg, "docker:web"));
        assert!(phone_may(&cfg, "service:user:a.service"));
        assert!(!phone_may(&cfg, "service:system:a.service"));
        assert!(find_task(&cfg, "p/just:lint", false).is_some());
        let st = DockerState {
            on: true,
            containers: vec![
                docker::Container {
                    id: "1".into(),
                    name: "db".into(),
                    image: "pg".into(),
                    state: "exited".into(),
                    status: "Exited (1) now".into(),
                },
                docker::Container {
                    id: "2".into(),
                    name: "web".into(),
                    image: "x".into(),
                    state: "running".into(),
                    status: "Up".into(),
                },
            ],
            ..Default::default()
        };
        let d = docker_feed(&st, cfg.docker.as_ref().unwrap());
        assert_eq!(d.items.len(), 1);
        assert_eq!(d.items[0].accent, "red");
        assert_eq!(d.status, "0/1 running");
        std::fs::remove_dir_all(dir).unwrap();
        // Configs without a dev section stay that way.
        assert!(DevCfg::default().is_empty());
        let c: DevCfg = serde_json::from_str(r#"{"projects":[{"path":"/x"}]}"#).unwrap();
        assert_eq!(c.projects[0].name, "");
    }
}
