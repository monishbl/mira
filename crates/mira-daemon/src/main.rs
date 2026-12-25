mod adb;
mod admin;
mod agents;
mod ai;
#[cfg(not(windows))]
mod aoa;
mod apps;
mod auth;
mod asks;
mod audiodev;
mod autostart;
mod battery;
mod catalog;
mod config;
mod connect;
mod continuity;
mod desktop;
mod discord;
mod discovery;
mod extras;
mod files;
mod forms;
mod dev;
mod everyday;
mod devport;
mod feeds;
mod ha;
mod hardware;
mod hook;
mod hub;
mod inbox;
mod integrations;
mod lyrics;
mod mcp;
mod media;
mod meetings;
mod net;
mod notifs;
mod pairing;
mod perf;
mod plugins;
mod presence;
mod quick;
mod radio;
mod radio_native;
mod rules;
mod security;
mod session;
mod setup;
mod wol;
mod sound;
mod speech;
mod statusline;
mod steer;
mod system;
mod templates;
mod termdrive;
mod tray;
mod update;
mod vcable;
mod winnet;
mod weather;

use anyhow::Context;
use axum::Router;
use axum::extract::{State, WebSocketUpgrade};
use axum::response::IntoResponse;
use axum::routing::get;
use clap::Parser;
use hub::Hub;
use mira_link::{LinkConfig, Server};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tracing::{info, warn};

#[derive(Parser)]
#[command(name = "mirad", version, about = "Mira desktop daemon")]
struct Args {
    /// Admin panel / API address. Keep it on loopback; expose via Tailscale or a tunnel.
    #[arg(long, default_value = "127.0.0.1:7700")]
    admin: SocketAddr,
    /// Device link port (USB via adb reverse, and Wi-Fi when --lan is set).
    #[arg(long, default_value_t = 7701)]
    port: u16,
    /// Don't accept phones over the network (USB only). Network paths are
    /// always encrypted and only paired devices get in.
    #[arg(long)]
    no_lan: bool,
    /// (Deprecated: Wi-Fi is on by default now.)
    #[arg(long, hide = true)]
    lan: bool,
    /// Don't manage `adb reverse` for Android USB.
    #[arg(long)]
    no_adb: bool,
    /// Don't switch plugged-in Android phones to accessory mode (USB
    /// without USB debugging).
    #[arg(long)]
    no_accessory: bool,
    /// Config file (default: ~/.config/mira/config.json).
    #[arg(long)]
    config: Option<PathBuf>,
    /// Don't show a system tray icon.
    #[arg(long)]
    no_tray: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(clap::Subcommand)]
enum Cmd {
    /// Start Mira when you log in: `on`, `off` or `status`.
    Autostart {
        #[arg(value_parser = ["on", "off", "status"])]
        state: String,
    },
    /// Claude Code decision hook: forwards the request on stdin to the
    /// running daemon and prints its answer (nothing = ask in the terminal).
    Hook {
        /// Observer hook: only tell the daemon (AI widget status), print
        /// nothing.
        #[arg(long)]
        observe: bool,
    },
    /// Claude Code status line: what this session waits for on the phone
    /// (reads the status line JSON on stdin, prints one line).
    Statusline,
    /// MCP server (stdio) with the `ask` tool: questions in the terminal
    /// and on the phone at once. Claude Code starts it; see the admin
    /// panel's Claude Code section.
    Mcp,
    /// Hook for another coding agent: tells the phone what its session is
    /// doing and brings its questions there (reads the event on stdin,
    /// prints only an answer the user gave).
    Agent {
        #[arg(value_parser = agents::NAMES)]
        name: String,
        /// OpenCode's plugin: stay and print what phones ask that window
        /// (open in this folder) to do.
        #[arg(long)]
        listen: Option<String>,
    },
    /// What this PC still needs (permissions, network, webcam), and how to
    /// fix it.
    Setup,
    /// Open the admin panel in the browser, signed in.
    Admin,
    /// Play a soundboard clip (by id) on the running daemon, or `stop` them
    /// all. The clips' PC hotkeys run this.
    Sound { clip: String },
    /// Pair a phone: with no code, list the phones waiting to pair; with
    /// the 6-digit code a phone shows, trust that phone.
    Pair {
        code: Option<String>,
        /// Which waiting phone (as listed); default: whichever shows `code`.
        #[arg(long)]
        id: Option<u64>,
    },
    /// Paired devices: `list` (default), or `revoke <key prefix | name>`
    /// (cuts its live sessions too).
    Devices {
        #[arg(value_parser = ["list", "revoke"], default_value = "list")]
        action: String,
        which: Option<String>,
    },
    /// Send files to a phone (the connected one, or `--to <name | key>`);
    /// follows them until they're there. `--text "…"` sends a text or link.
    Send {
        files: Vec<PathBuf>,
        /// A text or link instead (copied to the phone's clipboard).
        #[arg(long)]
        text: Option<String>,
        /// Which phone: its name or 6+ characters of its key (`mirad devices`).
        #[arg(long)]
        to: Option<String>,
        /// Don't wait for them to arrive.
        #[arg(long)]
        no_wait: bool,
    },
    /// Find my phone: makes the connected phone ring, even on silent
    /// (`mirad ring stop` ends it).
    Ring {
        #[arg(value_parser = ["start", "stop"], default_value = "start")]
        state: String,
    },
    /// Windows 11 phone camera: `status`, or `register` / `unregister` the
    /// camera source (`mira_vcam.dll` next to mirad; administrator prompt).
    Vcam {
        #[arg(value_parser = ["status", "register", "unregister"])]
        state: String,
    },
}

pub struct AppState {
    /// The device link's port.
    pub port: u16,
    /// The admin panel's port (always on loopback).
    pub admin_port: u16,
    pub server: Server,
    pub hub: Arc<Hub>,
    /// Security handshakes in progress on the device port (each costs a
    /// few X25519 operations): a flood gets "busy" instead of all the CPU.
    pub handshakes: Arc<tokio::sync::Semaphore>,
}

/// See [`AppState::handshakes`].
const MAX_HANDSHAKES: usize = 64;
/// Largest WebSocket message on the device port: a Noise message is at
/// most 64 KiB (+ a 3-byte header); plain frames only carry an old app's
/// Hello and update requests now.
const MAX_WS_MESSAGE: usize = 128 * 1024;

fn main() -> anyhow::Result<()> {
    // `mirad hook` runs on every Claude Code tool call (and `mirad
    // statusline` every second, `mirad mcp` once per session): answer it
    // before building the runtime, parsing with clap or starting logging
    // (its stdout is read by Claude Code).
    let argv: Vec<String> = std::env::args().collect();
    if let Some((admin, mode)) = hook::fast_args(&argv) {
        hook::run(admin, mode);
        return Ok(());
    }
    let args = Args::parse();
    if let Some(Cmd::Admin) = &args.cmd {
        auth::read().ok_or_else(|| anyhow::anyhow!("Mira hasn't run as this user yet: start it first"))?;
        let (status, v) = pairing::http(args.admin, "POST", "/api/login-code", None)?;
        let code = v["code"].as_str().filter(|_| status == 200).ok_or_else(|| anyhow::anyhow!("Mira didn't give a sign-in link (answered {status})"))?;
        return Ok(open::that_detached(format!("http://{}/login?c={code}&to=/", args.admin))?);
    }
    if let Some(Cmd::Setup) = &args.cmd {
        return setup::cli(args.admin);
    }
    if let Some(Cmd::Sound { clip }) = &args.cmd {
        return sound::cli(args.admin, clip);
    }
    if let Some(Cmd::Vcam { state }) = &args.cmd {
        return vcam_cli(state);
    }
    if let Some(Cmd::Send { files, text, to, no_wait }) = &args.cmd {
        if let Some(t) = text {
            return files::cli_text(args.admin, t, to.as_deref());
        }
        if files.is_empty() {
            anyhow::bail!("mirad send <file>… [--to <device>]");
        }
        return files::cli_send(args.admin, files, to.as_deref(), !no_wait);
    }
    if let Some(Cmd::Ring { state }) = &args.cmd {
        return continuity::cli_ring(args.admin, state == "start");
    }
    if let Some(Cmd::Pair { code, id }) = &args.cmd {
        return pairing::cli_pair(args.admin, code.as_deref(), *id);
    }
    if let Some(Cmd::Devices { action, which }) = &args.cmd {
        if action == "revoke" && which.is_none() {
            anyhow::bail!("mirad devices revoke <key prefix | name>");
        }
        return pairing::cli_devices(args.admin, which.as_deref().filter(|_| action == "revoke"));
    }
    let mode = match &args.cmd {
        Some(Cmd::Hook { observe: true }) => Some(hook::Mode::Observe),
        Some(Cmd::Hook { observe: false }) => Some(hook::Mode::Ask),
        Some(Cmd::Statusline) => Some(hook::Mode::StatusLine),
        Some(Cmd::Mcp) => Some(hook::Mode::Mcp),
        Some(Cmd::Agent { name, listen: Some(dir) }) if name == "opencode" => Some(hook::Mode::Listen(dir.clone().leak())),
        Some(Cmd::Agent { name, .. }) => agents::NAMES.iter().find(|n| *n == name).map(|n| hook::Mode::Agent(n)),
        _ => None,
    };
    if let Some(mode) = mode {
        hook::run(args.admin, mode);
        return Ok(());
    }
    let lite = perf::lite_at_start(&args.config.clone().unwrap_or_else(config::Config::path));
    #[cfg(target_os = "macos")]
    if !args.no_tray {
        return tray::run_daemon_with_menu_bar(move || runtime(lite).block_on(daemon(args)));
    }
    runtime(lite).block_on(daemon(args))
}

/// `mirad vcam status|register|unregister`.
fn vcam_cli(state: &str) -> anyhow::Result<()> {
    use mira_platform::vcam;
    if state != "status" {
        let dll = vcam::bundled_dll()
            .ok_or_else(|| anyhow::anyhow!("mira_vcam.dll isn't next to mirad"))?;
        vcam::register(&dll, state == "register").map_err(|e| anyhow::anyhow!("{e}"))?;
    }
    match vcam::status() {
        vcam::Status::Ready { dll } => println!("phone camera: ready ({dll})"),
        vcam::Status::NotRegistered => println!("phone camera: source not registered (run `mirad vcam register` as administrator)"),
        vcam::Status::Unavailable(why) => println!("phone camera: unavailable: {why}"),
    }
    Ok(())
}

/// The daemon's runtime. Two workers are plenty: the work is many small
/// I/O-bound tasks, and with a worker per CPU (12 here) under the unit's
/// MALLOC_ARENA_MAX=2 the workers fought over the allocator: ~300 context
/// switches and ~2 ms CPU per /api/catalog request under load, against
/// ~1 and ~0.2 ms with two. Blocking work (pactl, plugins, sensors) goes to
/// the blocking pool, capped so a burst can't grow hundreds of threads.
/// TOKIO_WORKER_THREADS still overrides the worker count. Lite mode (see
/// perf.rs): one worker.
fn runtime(lite: bool) -> tokio::runtime::Runtime {
    let mut b = tokio::runtime::Builder::new_multi_thread();
    if std::env::var_os("TOKIO_WORKER_THREADS").is_none() {
        let cpus = std::thread::available_parallelism().map_or(2, |n| n.get());
        b.worker_threads(if lite { 1 } else { cpus.clamp(1, 2) });
    }
    b.max_blocking_threads(if lite { 16 } else { 64 })
        .enable_all()
        .build()
        .expect("building the tokio runtime")
}

/// Started by a double-click (the console was made just for us, so we're
/// its only process): hide that window; the tray icon is the UI. Started
/// from a terminal, the window is the user's and stays.
#[cfg(windows)]
fn hide_own_console() {
    use windows::Win32::System::Console::{GetConsoleProcessList, GetConsoleWindow};
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
    let mut pids = [0u32; 4];
    // SAFETY: plain calls with a buffer on the stack.
    unsafe {
        if GetConsoleProcessList(&mut pids) == 1 {
            let w = GetConsoleWindow();
            if !w.is_invalid() {
                let _ = ShowWindow(w, SW_HIDE);
            }
        }
    }
}

async fn daemon(args: Args) -> anyhow::Result<()> {
    // The admin API has no login: on another address, anyone on that
    // network could drive the PC. Remote admin goes through a tunnel or
    // Tailscale serve to 127.0.0.1.
    if !args.admin.ip().is_loopback() {
        anyhow::bail!(
            "--admin {} isn't a loopback address; keep the admin panel on 127.0.0.1 (use a tunnel for remote access)",
            args.admin
        );
    }
    // The Spotify sign-in redirects back to the admin panel, wherever it is.
    feeds::music::set_admin_addr(args.admin);
    sound::set_admin_addr(args.admin);
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,mira_link=info".into()),
        )
        .init();

    if let Some(Cmd::Autostart { state }) = &args.cmd {
        match state.as_str() {
            "status" => {}
            s => autostart::set(s == "on")?,
        }
        println!(
            "start at login: {}",
            if autostart::enabled() { "on" } else { "off" }
        );
        return Ok(());
    }

    #[cfg(windows)]
    hide_own_console();

    // Started by an update that keeps failing? Back to the version before.
    let config_path = args.config.clone().unwrap_or_else(config::Config::path);
    update::on_start(config_path.parent().unwrap_or(std::path::Path::new(".")));

    let lan_on = !args.no_lan;
    let lan_urls = if lan_on {
        let mut v = lan_urls(args.port);
        // Phones learn it over USB and dial it only with "Remote over
        // Tailscale" switched on (it's off by default).
        v.extend(tailscale_url(args.port).await);
        v
    } else {
        Vec::new()
    };
    let hub = Hub::start(
        args.config.clone().unwrap_or_else(config::Config::path),
        lan_urls.clone(),
    )
    .await?;
    hub.spawn_plugin_refresh();
    perf::spawn(hub.clone());
    hardware::spawn(hub.clone());
    weather::spawn(hub.clone());
    extras::spawn(hub.clone());
    notifs::spawn(hub.clone());
    hub.ai.clone().spawn();
    ai::spawn_quota(hub.clone());
    hub.obs.clone().spawn(hub.clone());
    hub.discord.clone().spawn(hub.clone());
    meetings::spawn(hub.clone());
    desktop::spawn(hub.clone());
    presence::spawn(hub.clone());
    continuity::spawn(hub.continuity.clone());
    sound::spawn(hub.clone());
    audiodev::spawn(hub.clone());
    hub.ha.clone().spawn(hub.clone());
    rules::spawn(hub.clone());
    dev::spawn(hub.clone());
    quick::spawn(hub.clone());
    everyday::spawn(hub.clone());
    agents::spawn(hub.clone());
    steer::spawn(hub.clone());
    inbox::spawn(hub.clone());
    feeds::calendar::spawn(hub.clone());
    feeds::github::spawn(hub.clone());
    feeds::music::spawn(hub.clone());
    feeds::services::spawn(hub.clone());
    feeds::mqtt::spawn(hub.clone());
    feeds::streams::spawn(hub.clone());
    apps::spawn(hub.clone());
    templates::spawn(hub.clone());
    update::spawn_auto(hub.clone());
    winnet::spawn();
    {
        let hub = hub.clone();
        tokio::spawn(async move {
            let mut playing = hub.radio.playing.subscribe();
            loop {
                // Only while a station plays.
                if playing.wait_for(Option::is_some).await.is_err() {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                if let Some(name) = hub.radio.reap() {
                    tracing::warn!(station = %name, "radio stopped: the stream didn't play");
                    hub.toast(format!("{name} stopped: the station's stream didn't play"));
                }
            }
        });
    }
    // A phone whose connection was closed (the app was killed) doesn't stay
    // listed for a minute; one that went quiet (Wi-Fi drop, phone asleep)
    // still gets the full linger to come back and resume.
    let (server, mut incoming) = Server::new(LinkConfig {
        linger_closed: std::time::Duration::from_secs(10),
        ..LinkConfig::default()
    });
    let state = Arc::new(AppState {
        admin_port: args.admin.port(),
        port: args.port,
        server,
        hub: hub.clone(),
        handshakes: Arc::new(tokio::sync::Semaphore::new(MAX_HANDSHAKES)),
    });

    tokio::spawn(async move {
        while let Some(acc) = incoming.recv().await {
            tokio::spawn(session::run(hub.clone(), acc));
        }
    });

    let phones = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    {
        let (st, phones) = (state.clone(), phones.clone());
        // Recounted when a session comes, goes or changes path, not every
        // second (that asked every session's actor for stats, phone or not).
        let mut changes = st.server.changes();
        tokio::spawn(async move {
            loop {
                changes.borrow_and_update();
                let mut n = 0;
                for s in st.server.sessions() {
                    if s.stats().await.is_ok_and(|x| x.active.is_some()) {
                        n += 1;
                    }
                }
                phones.store(n, std::sync::atomic::Ordering::Relaxed);
                if changes.changed().await.is_err() {
                    return;
                }
            }
        });
    }
    if !args.no_tray {
        tray::spawn(tray::TrayInfo {
            admin_url: format!("http://{}", args.admin),
            phones,
            files: state.hub.files.clone(),
            continuity: state.hub.continuity.clone(),
            rt: tokio::runtime::Handle::current(),
        });
    }

    if !args.no_adb {
        tokio::spawn(adb::watch(args.port));
    }
    #[cfg(not(windows))]
    if !args.no_accessory {
        aoa::spawn(args.port);
    }
    if lan_on {
        discovery::spawn(state.hub.clone(), args.port);
    }

    let device_addr: SocketAddr = if lan_on {
        info!(
            ?lan_urls,
            "Wi-Fi: encrypted, paired devices only (phones learn these addresses over USB)"
        );
        ([0, 0, 0, 0], args.port).into()
    } else {
        ([127, 0, 0, 1], args.port).into()
    };
    let device_app = Router::new()
        .route("/link", get(link))
        // Incoming webhooks from other machines (rules with a secret only).
        .route("/hooks/{name}", axum::routing::post(rules::lan_hook))
        .with_state(state.clone());
    let device_listener = bind_retry(device_addr)
        .await
        .with_context(|| format!("binding device port {device_addr}"))?;
    info!(%device_addr, "device link listening");

    let admin_app = admin::router(state.clone(), args.admin);
    let admin_listener = bind_retry(args.admin)
        .await
        .with_context(|| format!("binding admin {}", args.admin))?;
    info!("admin panel at http://{}", args.admin);

    let serve = async {
        tokio::try_join!(
            // With a header timeout and connection caps; connect info tells
            // loopback (USB/adb) from network peers.
            devport::serve(device_listener, device_app),
            async { axum::serve(admin_listener, admin_app).await },
        )
    };
    tokio::select! {
        r = serve => { r?; }
        // systemd stops us with SIGTERM: save the Claude log offsets first,
        // so the next start resumes instead of re-reading recent logs.
        _ = stop_signal() => info!("stopping"),
        // Quit in the tray, or an update: through the same clean-up.
        _ = update::quit_asked() => info!("stopping"),
    }
    state.hub.ai.persist();
    // Stop dev tasks; remove the soundboard mic, put muted / ducked /
    // faded volumes back, drop the hotkeys.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        tokio::join!(dev::shutdown(), state.hub.sound.shutdown(&state.hub))
    })
    .await;
    update::finish_quit();
    Ok(())
}

async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = term.recv() => {}
                    _ = tokio::signal::ctrl_c() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn link(
    ws: WebSocketUpgrade,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<SocketAddr>,
    axum::Extension(slot): axum::Extension<Arc<devport::Slot>>,
    headers: axum::http::HeaderMap,
    State(st): State<Arc<AppState>>,
) -> axum::response::Response {
    // Browsers always send Origin on a WebSocket (and CORS doesn't cover
    // them): without this, any web page could open ws://127.0.0.1:7701 and
    // be "local" (no pairing). Phones, the USB bridges and mira-sim don't.
    if headers.contains_key(axum::http::header::ORIGIN) {
        warn!(%remote, "refused a link from a web page");
        return (axum::http::StatusCode::FORBIDDEN, "not for browsers\n").into_response();
    }
    let Ok(permit) = st.handshakes.clone().try_acquire_owned() else {
        return (axum::http::StatusCode::SERVICE_UNAVAILABLE, "busy\n").into_response();
    };
    ws.max_message_size(MAX_WS_MESSAGE)
        .max_frame_size(MAX_WS_MESSAGE)
        .on_upgrade(move |socket| async move {
        // The WebSocket counts against the port's connection caps.
        let _slot = slot;
        let queue = LinkConfig::default().path_queue;
        let io = mira_link::ws_axum::path(socket, queue);
        let sec = st.hub.security.clone();
        let policy = mira_link::secure::ServerPolicy {
            identity: sec.identity.clone(),
            local: remote.ip().is_loopback(),
            trusted: Arc::new(move |k| sec.is_trusted(k)),
        };
        let (path, peer) = match mira_link::secure::server(io, &policy, queue).await {
            Ok(x) => x,
            Err(e) => {
                warn!(%remote, %e, "connection refused");
                return;
            }
        };
        // Unknown key: the session will wait for the code (see
        // pairing::admit); note where it came from for the prompt.
        if let mira_link::secure::Peer::Unverified { key, .. } = peer {
            let (path, addr) = if remote.ip().is_loopback() {
                ("usb", "USB".to_string())
            } else {
                ("wifi", remote.ip().to_string())
            };
            st.hub.security.note_source(key, path, &addr);
        }
        // The permit covers the wait for Hello too.
        let accepted = st.server.accept(path, peer).await;
        drop(permit);
        if let Err(e) = accepted {
            warn!(%e, "path handshake failed");
        }
    })
    .into_response()
}

/// Seconds since 1970.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn hostname() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|s| s.trim().to_string())
        })
        .unwrap_or_else(|| "unknown".into())
}

/// Private IPv4 addresses of this PC's real network interfaces.
fn lan_urls(port: u16) -> Vec<String> {
    let skip = [
        "lo",
        "docker",
        "veth",
        "br-",
        "virbr",
        "vEthernet",
        "tailscale",
    ];
    let mut urls: Vec<String> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback() && !skip.iter().any(|p| i.name.starts_with(p)))
        .filter(|i| discovery::is_lan(&i.name, i.ip(), i.is_loopback()))
        .filter_map(|i| match i.ip() {
            std::net::IpAddr::V4(v4) if v4.is_private() => Some(format!("ws://{v4}:{port}/link")),
            _ => None,
        })
        .collect();
    urls.dedup();
    urls
}

/// This PC's Tailscale address as a link URL: the `tailscale*` / `utun`
/// interface's 100.64/10 address, else `tailscale ip -4` (userspace
/// networking has no interface). IPv4 only: the device port listens on
/// 0.0.0.0. None without Tailscale.
async fn tailscale_url(port: u16) -> Option<String> {
    let from_if = if_addrs::get_if_addrs().unwrap_or_default().into_iter().find_map(|i| match i.ip() {
        std::net::IpAddr::V4(v4) if mira_link::local::is_cgnat_v4(v4) && (i.name.starts_with("tailscale") || i.name.to_ascii_lowercase().contains("tailscale") || i.name.starts_with("utun")) => Some(v4),
        _ => None,
    });
    let ip = match from_if {
        Some(ip) => ip,
        None => {
            let out = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                tokio::process::Command::new("tailscale").args(["ip", "-4"]).kill_on_drop(true).output(),
            )
            .await
            .ok()?
            .ok()?;
            let ip: std::net::Ipv4Addr = String::from_utf8_lossy(&out.stdout).lines().next()?.trim().parse().ok()?;
            if !mira_link::local::is_cgnat_v4(ip) {
                return None;
            }
            ip
        }
    };
    Some(format!("ws://{ip}:{port}/link"))
}

/// Binds, retrying for a few seconds: right after an update or restart the
/// previous process may still be letting go of the port.
async fn bind_retry(addr: SocketAddr) -> std::io::Result<tokio::net::TcpListener> {
    let mut tries = 0;
    loop {
        match tokio::net::TcpListener::bind(addr).await {
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && tries < 20 => {
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
            r => return r,
        }
    }
}
