//! Admin HTTP API (and, from M2b, the embedded Svelte panel).
//!
//! Loopback only. Requests whose Host header isn't this address are
//! refused, which blocks DNS-rebinding attacks from websites. JSON bodies
//! force a CORS preflight that we never answer, which blocks cross-site POSTs.

use crate::AppState;
use crate::config::{Action, Config};
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;
use std::net::SocketAddr;
use std::sync::Arc;

pub fn router(state: Arc<AppState>, addr: SocketAddr) -> Router {
    let allowed: Arc<Vec<String>> = Arc::new(vec![
        addr.to_string(),
        format!("localhost:{}", addr.port()),
        format!("127.0.0.1:{}", addr.port()),
        format!("[::1]:{}", addr.port()),
    ]);
    Router::new()
        .route("/api/status", get(status))
        .route("/api/state", get(live_state))
        .route("/api/config", get(get_config).put(put_config))
        .route("/api/run", post(run_action))
        .fallback(get(static_file))
        .layer(middleware::from_fn(move |req: Request, next: Next| {
            let allowed = allowed.clone();
            async move {
                let host = req
                    .headers()
                    .get(header::HOST)
                    .and_then(|h| h.to_str().ok())
                    .unwrap_or("");
                if !allowed.iter().any(|a| a == host) {
                    return (StatusCode::FORBIDDEN, "bad Host header").into_response();
                }
                next.run(req).await
            }
        }))
        .with_state(state)
}

type St = State<Arc<AppState>>;

fn err(code: StatusCode, e: impl std::fmt::Display) -> Response {
    (code, Json(json!({ "error": e.to_string() }))).into_response()
}

/// The Svelte panel, built into the binary (`cd admin && pnpm build`).
#[derive(rust_embed::Embed)]
#[folder = "../../admin/build"]
#[allow_missing = true]
struct Panel;

async fn static_file(uri: axum::http::Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let file = Panel::get(if path.is_empty() { "index.html" } else { path })
        .or_else(|| Panel::get("index.html")); // SPA routes
    match file {
        Some(f) => {
            let mime = f.metadata.mimetype().to_string();
            let cache = if path.starts_with("_app/immutable/") {
                "public, max-age=31536000, immutable"
            } else {
                "no-cache"
            };
            (
                [
                    (header::CONTENT_TYPE, mime),
                    (header::CACHE_CONTROL, cache.to_string()),
                ],
                f.data,
            )
                .into_response()
        }
        None => index().await.into_response(),
    }
}

async fn index() -> Html<&'static str> {
    Html(
        "<!doctype html><meta charset=utf-8><title>Mira</title>\
         <body style=\"font:15px system-ui;max-width:40rem;margin:3rem auto\">\
         <h1>Mira</h1><p>Admin panel build not found. API: \
         <a href=/api/status>/api/status</a>, <a href=/api/state>/api/state</a>, \
         <a href=/api/config>/api/config</a>.</p>",
    )
}

async fn status(State(st): St) -> Json<serde_json::Value> {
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
    Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "host": crate::hostname(),
        "os": std::env::consts::OS,
        "config_path": st.hub.config_path.display().to_string(),
        "features": { "audio": st.hub.audio.is_some(), "media": st.hub.media.is_some() },
        "sessions": sessions,
    }))
}

async fn live_state(State(st): St) -> Json<serde_json::Value> {
    let np = st
        .hub
        .media
        .as_ref()
        .and_then(|m| m.now_playing().borrow().clone());
    let tiles: serde_json::Map<_, _> = st
        .hub
        .tile_states()
        .into_iter()
        .map(|(k, v)| (k, serde_json::to_value(v).unwrap_or_default()))
        .collect();
    Json(json!({
        "audio": st.hub.audio_state(),
        "now_playing": np,
        "stats": *st.hub.stats.borrow(),
        "tiles": tiles,
    }))
}

async fn get_config(State(st): St) -> Json<Config> {
    Json((**st.hub.config.borrow()).clone())
}

async fn put_config(State(st): St, Json(cfg): Json<Config>) -> Response {
    match st.hub.replace_config(cfg) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

/// Runs an action right away (the editor's "Test" button).
async fn run_action(State(st): St, Json(action): Json<Action>) -> Response {
    match st.hub.run(action).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")),
    }
}
