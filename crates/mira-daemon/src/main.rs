mod adb;

use anyhow::Context;
use axum::extract::{State, WebSocketUpgrade};
use axum::response::{Html, IntoResponse};
use axum::routing::get;
use axum::serve::ListenerExt;
use axum::{Json, Router};
use clap::Parser;
use mira_link::{Accepted, Event, LinkConfig, Server};
use mira_proto::{decode, encode, ClientMsg, ServerMsg};
use serde_json::json;
use std::net::SocketAddr;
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
}

struct AppState {
    server: Server,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,mira_link=info".into()),
        )
        .init();
    let args = Args::parse();

    let (server, mut incoming) = Server::new(LinkConfig::default());
    let state = Arc::new(AppState { server });

    tokio::spawn(async move {
        while let Some(acc) = incoming.recv().await {
            tokio::spawn(handle_session(acc));
        }
    });

    if !args.no_adb {
        tokio::spawn(adb::watch(args.port));
    }

    let device_addr: SocketAddr = if args.lan {
        warn!("--lan: phones on your network can connect WITHOUT pairing (pairing arrives in M6)");
        ([0, 0, 0, 0], args.port).into()
    } else {
        ([127, 0, 0, 1], args.port).into()
    };
    let device_app = Router::new().route("/link", get(link)).with_state(state.clone());
    let device_listener = tokio::net::TcpListener::bind(device_addr)
        .await
        .with_context(|| format!("binding device port {device_addr}"))?
        .tap_io(|tcp| {
            let _ = tcp.set_nodelay(true);
        });
    info!(%device_addr, "device link listening");

    let admin_app = Router::new()
        .route("/", get(admin_index))
        .route("/api/status", get(status))
        .with_state(state);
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

async fn handle_session(acc: Accepted) {
    let Accepted { session, mut events, kind } = acc;
    let id = session.id();
    info!(session = %id, %kind, "phone connected");
    while let Some(ev) = events.recv().await {
        match ev {
            Event::Message(bytes) => match decode::<ClientMsg>(&bytes) {
                Ok(ClientMsg::Hello { device_name, platform, app_version, .. }) => {
                    info!(session = %id, device_name, platform, app_version, "device hello");
                    let reply = ServerMsg::Welcome {
                        daemon_version: env!("CARGO_PKG_VERSION").into(),
                        host: hostname(),
                        os: std::env::consts::OS.into(),
                    };
                    let _ = session.send(encode(&reply)).await;
                }
                Ok(ClientMsg::Echo { n, sent_us }) => {
                    let _ = session.send(encode(&ServerMsg::Echo { n, sent_us })).await;
                }
                Ok(other) => info!(session = %id, ?other, "input (actions arrive in M2)"),
                Err(e) => warn!(session = %id, %e, "undecodable message"),
            },
            Event::ActivePath(k) => info!(session = %id, active = ?k, "active path"),
            Event::Closed(reason) => {
                info!(session = %id, ?reason, "phone session ended");
                break;
            }
            _ => {}
        }
    }
}

async fn status(State(st): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let mut sessions = Vec::new();
    for s in st.server.sessions() {
        if let Ok(stats) = s.stats().await {
            sessions.push(json!({
                "id": stats.session_id.to_string(),
                "active": stats.active.map(|k| k.to_string()),
                "paths": stats.paths.iter().map(|p| json!({
                    "kind": p.kind.to_string(),
                    "up": p.up,
                    "active": p.active,
                    "rtt_ms": p.rtt.map(|d| d.as_secs_f64() * 1000.0),
                })).collect::<Vec<_>>(),
                "unacked": stats.unacked_frames,
                "tx_seq": stats.tx_seq,
                "rx_seq": stats.rx_seq,
            }));
        }
    }
    Json(json!({ "version": env!("CARGO_PKG_VERSION"), "host": hostname(), "sessions": sessions }))
}

async fn admin_index() -> Html<&'static str> {
    Html(
        "<!doctype html><meta charset=utf-8><title>Mira</title>\
         <body style=\"font:15px system-ui;max-width:40rem;margin:3rem auto\">\
         <h1>Mira</h1><p>The admin panel (Svelte) arrives in M2. \
         For now: <a href=/api/status>/api/status</a>.</p>",
    )
}

fn hostname() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok().map(|s| s.trim().to_string()))
        .unwrap_or_else(|| "unknown".into())
}
