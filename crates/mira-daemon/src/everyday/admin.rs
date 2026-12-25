//! The admin panel's side: signing in to accounts and to Stremio. (Plain
//! settings are saved with the rest of the config.)

use super::accounts::{self, ALL, Account};
use super::{cfg, stremio};
use crate::AppState;
use crate::admin::html_escape;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

/// Where Microsoft and Google send the browser back to. Registered with
/// them: it can't change.
pub const CALLBACK: &str = "/api/oauth/callback";

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/everyday", get(status))
        .route("/api/oauth/start", get(start))
        .route(CALLBACK, get(callback))
        .route("/api/everyday/signout", post(sign_out))
        .route("/api/everyday/twitch", post(twitch_in).delete(twitch_out))
        .route("/api/everyday/stremio", post(stremio_in).delete(stremio_out))
}

fn no(e: anyhow::Error) -> Response {
    (StatusCode::BAD_REQUEST, crate::net::explain(&e)).into_response()
}

/// What can be signed in to, and who is.
async fn status(State(st): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let c = cfg(&st.hub);
    let services: Vec<_> = ALL.iter().map(|p| json!({ "id": p.id, "name": p.name, "available": accounts::available(p, &c.clients) })).collect();
    Json(json!({ "services": services, "accounts": c.accounts, "stremio": c.stremio.map(|s| s.email), "twitch": { "ready": accounts::available(&accounts::TWITCH, &c.clients), "name": c.twitch.map(|t| t.login) } }))
}

#[derive(Deserialize)]
struct Start {
    service: String,
}

async fn start(State(st): State<Arc<AppState>>, Query(q): Query<Start>) -> Response {
    match accounts::login_url(&st.hub, &q.service) {
        Ok(u) => Redirect::to(&u).into_response(),
        Err(e) => no(e),
    }
}

#[derive(Deserialize)]
struct Back {
    #[serde(default)]
    state: String,
    code: Option<String>,
    error: Option<String>,
}

async fn callback(State(st): State<Arc<AppState>>, Query(q): Query<Back>) -> Response {
    let text = match q.code {
        None => format!("Sign-in cancelled ({})", q.error.unwrap_or_default()),
        Some(code) => match accounts::finish(&st.hub, &q.state, &code).await {
            Ok(a) => format!("{} connected ✓", a.name),
            Err(e) => format!("Sign-in failed: {}", crate::net::explain(&e)),
        },
    };
    Html(format!("<!doctype html><meta charset=utf-8><title>Mira</title><body style='font:16px system-ui;background:#000;color:#fff;padding:40px'><h2>{}</h2><a style='color:#9b8cff' href='/integrations'>Back to Mira</a>", html_escape(&text))).into_response()
}

async fn sign_out(State(st): State<Arc<AppState>>, Json(a): Json<Account>) -> Response {
    match accounts::sign_out(&st.hub, &a).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => no(e),
    }
}

async fn twitch_in(State(st): State<Arc<AppState>>) -> Response {
    match super::streams::twitch_start(st.hub.clone()).await {
        Ok(c) => Json(c).into_response(),
        Err(e) => no(e),
    }
}

async fn twitch_out(State(st): State<Arc<AppState>>) -> Response {
    super::streams::twitch_out(&st.hub).await.map_or_else(no, |()| Json(json!({ "ok": true })).into_response())
}

#[derive(Deserialize)]
struct Login {
    email: String,
    password: String,
}

async fn stremio_in(State(st): State<Arc<AppState>>, Json(l): Json<Login>) -> Response {
    let r = match stremio::sign_in(&st.hub, l.email.trim(), &l.password).await {
        Ok(s) => st.hub.update_config(|c| {
            c.integrations.everyday.stremio = Some(s);
            true
        }),
        Err(e) => Err(e),
    };
    r.map_or_else(no, |()| Json(json!({ "ok": true })).into_response())
}

async fn stremio_out(State(st): State<Arc<AppState>>) -> Response {
    let r = st.hub.update_config(|c| c.integrations.everyday.stremio.take().is_some());
    r.map_or_else(no, |()| Json(json!({ "ok": true })).into_response())
}
