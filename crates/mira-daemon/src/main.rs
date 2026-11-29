mod adb;
#[cfg(not(windows))]
mod aoa;
mod admin;
mod ai;
mod asks;
mod autostart;
mod catalog;
mod config;
mod discord;
mod feeds;
mod hub;
mod integrations;
mod extras;
mod lyrics;
mod media;
mod net;
mod meetings;
mod plugins;
mod radio;
mod rules;
mod security;
mod session;
mod system;
mod tray;
mod update;
mod weather;

use anyhow::Context;
use axum::Router;
use axum::extract::{State, WebSocketUpgrade};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::serve::ListenerExt;
use clap::Parser;
use hub::Hub;
use mira_link::{LinkConfig, Server};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tracing::{info, warn};

#[derive(Parser)]
#[command(name = "mirad", about = "Mira desktop daemon")]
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
    Hook,
}

pub struct AppState {
    pub server: Server,
    pub hub: Arc<Hub>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    // The Spotify sign-in redirects back to the admin panel, wherever it is.
    feeds::music::set_admin_addr(args.admin);
    // Before logging starts: Claude Code reads this command's stdout.
    if let Some(Cmd::Hook) = &args.cmd {
        hook(args.admin).await;
        return Ok(());
    }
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

    let lan_on = !args.no_lan;
    let lan_urls = if lan_on {
        lan_urls(args.port)
    } else {
        Vec::new()
    };
    let hub = Hub::start(
        args.config.clone().unwrap_or_else(config::Config::path),
        lan_urls.clone(),
    )
    .await?;
    hub.spawn_plugin_refresh();
    weather::spawn(hub.clone());
    extras::spawn(hub.clone());
    hub.spawn_notifications();
    hub.ai.clone().spawn();
    ai::spawn_quota(hub.clone());
    hub.obs.clone().spawn(hub.clone());
    hub.discord.clone().spawn(hub.clone());
    meetings::spawn(hub.clone());
    hub.ha.clone().spawn(hub.clone());
    rules::spawn(hub.clone());
    feeds::calendar::spawn(hub.clone());
    feeds::github::spawn(hub.clone());
    feeds::music::spawn(hub.clone());
    feeds::services::spawn(hub.clone());
    feeds::mqtt::spawn(hub.clone());
    feeds::streams::spawn(hub.clone());
    {
        // Check for updates now and every 6 hours.
        let hub = hub.clone();
        tokio::spawn(async move {
            loop {
                hub.check_update().await;
                tokio::time::sleep(std::time::Duration::from_secs(6 * 3600)).await;
            }
        });
    }
    {
        let radio = hub.radio.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                radio.reap();
            }
        });
    }
    let (server, mut incoming) = Server::new(LinkConfig::default());
    let state = Arc::new(AppState {
        server,
        hub: hub.clone(),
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
        });
    }

    if !args.no_adb {
        tokio::spawn(adb::watch(args.port));
    }
    #[cfg(not(windows))]
    if !args.no_accessory {
        aoa::spawn(args.port);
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
        .with_state(state.clone());
    let device_listener = bind_retry(device_addr)
        .await
        .with_context(|| format!("binding device port {device_addr}"))?
        .tap_io(|tcp| {
            let _ = tcp.set_nodelay(true);
        });
    info!(%device_addr, "device link listening");

    let admin_app = admin::router(state.clone(), args.admin);
    let admin_listener = bind_retry(args.admin)
        .await
        .with_context(|| format!("binding admin {}", args.admin))?;
    info!("admin panel at http://{}", args.admin);

    tokio::try_join!(
        async {
            // Connect info tells loopback (USB/adb) from network peers.
            axum::serve(
                device_listener,
                device_app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
        },
        async { axum::serve(admin_listener, admin_app).await },
    )?;
    Ok(())
}

async fn link(
    ws: WebSocketUpgrade,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<SocketAddr>,
    State(st): State<Arc<AppState>>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| async move {
        let queue = LinkConfig::default().path_queue;
        let io = mira_link::ws_axum::path(socket, queue);
        let sec = st.hub.security.clone();
        let sec2 = sec.clone();
        let policy = mira_link::secure::ServerPolicy {
            identity: sec.identity.clone(),
            local: remote.ip().is_loopback(),
            trusted: Arc::new(move |k| sec.is_trusted(k)),
            pairing_code: Arc::new(move || sec2.pairing_attempt()),
        };
        let (path, peer) = match mira_link::secure::server(io, &policy, queue).await {
            Ok(x) => x,
            Err(e) => {
                warn!(%remote, %e, "connection refused");
                return;
            }
        };
        if let mira_link::secure::Peer::Paired(k) = peer {
            st.hub.security.trust(&k, "New device");
            st.hub.security.paired();
        }
        if let Err(e) = st.server.accept(path, peer).await {
            warn!(%e, "path handshake failed");
        }
    })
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
        .filter_map(|i| match i.ip() {
            std::net::IpAddr::V4(v4) if v4.is_private() => Some(format!("ws://{v4}:{port}/link")),
            _ => None,
        })
        .collect();
    urls.dedup();
    urls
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

/// `mirad hook`: never fails or blocks Claude Code for long. Any problem
/// (daemon not running, bad input) prints nothing, which leaves the
/// decision to the terminal.
async fn hook(admin: SocketAddr) {
    use std::io::Read;
    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        return;
    }
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&input) else {
        return;
    };
    // Our parent is Claude Code (or a shell it started): its terminal is
    // what "Open on PC" brings forward.
    #[cfg(unix)]
    {
        v["mira_pid"] = std::os::unix::process::parent_id().into();
    }
    let Ok(http) = reqwest::Client::builder()
        .no_proxy()
        .timeout(ai_hook_wait())
        .build()
    else {
        return;
    };
    let url = format!("http://{admin}/api/claude-ask");
    if let Ok(r) = http.post(url).json(&v).send().await
        && r.status().is_success()
        && let Ok(body) = r.text().await
    {
        print!("{body}");
    }
}

/// A little longer than the daemon waits, and shorter than Claude Code's
/// timeout for the hook.
fn ai_hook_wait() -> std::time::Duration {
    asks::WAIT + std::time::Duration::from_secs(5)
}
