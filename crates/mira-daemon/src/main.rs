mod adb;
mod admin;
mod autostart;
mod catalog;
mod config;
mod hub;
mod media;
mod plugins;
mod session;
mod tray;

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
    /// Accept phones over the network. Off until pairing/encryption lands (M6).
    #[arg(long)]
    lan: bool,
    /// Don't manage `adb reverse` for Android USB.
    #[arg(long)]
    no_adb: bool,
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
}

pub struct AppState {
    pub server: Server,
    pub hub: Arc<Hub>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,mira_link=info".into()),
        )
        .init();
    let args = Args::parse();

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

    let lan_urls = if args.lan {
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
        tokio::spawn(async move {
            loop {
                let mut n = 0;
                for s in st.server.sessions() {
                    if s.stats().await.is_ok_and(|x| x.active.is_some()) {
                        n += 1;
                    }
                }
                phones.store(n, std::sync::atomic::Ordering::Relaxed);
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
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

    let device_addr: SocketAddr = if args.lan {
        warn!("--lan: phones on your network can connect WITHOUT pairing (pairing arrives in M6)");
        info!(?lan_urls, "phones learn these Wi-Fi addresses over USB");
        ([0, 0, 0, 0], args.port).into()
    } else {
        ([127, 0, 0, 1], args.port).into()
    };
    let device_app = Router::new()
        .route("/link", get(link))
        .with_state(state.clone());
    let device_listener = tokio::net::TcpListener::bind(device_addr)
        .await
        .with_context(|| format!("binding device port {device_addr}"))?
        .tap_io(|tcp| {
            let _ = tcp.set_nodelay(true);
        });
    info!(%device_addr, "device link listening");

    let admin_app = admin::router(state.clone(), args.admin);
    let admin_listener = tokio::net::TcpListener::bind(args.admin)
        .await
        .with_context(|| format!("binding admin {}", args.admin))?;
    info!("admin panel at http://{}", args.admin);

    tokio::try_join!(
        async { axum::serve(device_listener, device_app).await },
        async { axum::serve(admin_listener, admin_app).await },
    )?;
    Ok(())
}

async fn link(ws: WebSocketUpgrade, State(st): State<Arc<AppState>>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| async move {
        let path = mira_link::ws_axum::path(socket, LinkConfig::default().path_queue);
        if let Err(e) = st.server.accept(path).await {
            warn!(%e, "path handshake failed");
        }
    })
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
