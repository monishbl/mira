//! Admin HTTP API (and, from M2b, the embedded Svelte panel).
//!
//! Loopback only. Requests whose Host header isn't this address are
//! refused, which blocks DNS-rebinding attacks from websites. JSON bodies
//! force a CORS preflight that we never answer, which blocks cross-site POSTs.

use crate::AppState;
use crate::config::{Action, Config};
use axum::extract::{Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;
use std::net::SocketAddr;
use std::sync::Arc;

pub fn router(state: Arc<AppState>, addr: SocketAddr) -> Router {
    let r = Router::new()
        .route("/api/status", get(status))
        .route("/api/state", get(live_state))
        .route("/api/config", get(get_config).put(put_config))
        .route("/api/login-code", post(|| async { Json(json!({ "code": crate::auth::login_code() })) }))
        .route("/api/setup", get(setup_checks))
        .route("/api/config/backups", get(config_backups))
        .route("/api/config/restore", post(config_restore))
        .route("/api/run", post(run_action))
        .route("/api/catalog", get(catalog))
        .route("/api/notes", get(get_notes).put(put_notes))
        .route("/api/edit", post(edit))
        .route("/api/tile", axum::routing::put(put_tile))
        .route("/api/templates", get(templates_list))
        .route("/api/templates/apply", post(templates_apply))
        .route("/api/templates/undo", post(templates_undo))
        .route("/hooks/{name}", post(incoming_hook))
        .route("/api/claude-hook", post(claude_hook))
        .route("/api/agent-event/{agent}", post(agent_event))
        .route("/api/agent-listen", post(agent_listen))
        .route("/api/plugins/{id}/hosts", axum::routing::put(plugin_hosts))
        .route("/api/claude-ask", post(claude_ask))
        // The PC's question page (panel → Questions).
        .route("/api/asks", get(desk_asks))
        .route("/api/asks/{id}", post(desk_answer))
        .route("/api/ai-apps", get(ai_apps))
        .route("/api/ai-apps/{id}", post(ai_app_connect).delete(ai_app_disconnect))
        .route("/api/claude-mcp-ask", post(claude_mcp_ask))
        .route("/api/claude-mcp-ask/end", post(claude_mcp_end))
        .route("/api/claude-status", get(claude_status))
        .route("/api/claude-terminals", get(claude_terminals))
        .route("/api/claude-terminals/kitty", post(enable_kitty))
        .route(
            "/api/claude-hooks",
            get(claude_hooks_status)
                .post(install_claude_hooks)
                .delete(remove_claude_hooks),
        )
        .route("/api/ai", get(ai_overview))
        .route("/api/ai/{session}", get(ai_detail))
        .route(
            "/api/integrations/weather",
            post(set_weather).delete(clear_weather),
        )
        .route("/api/world-cities", axum::routing::put(put_world_cities))
        .route("/api/phone-battery", get(get_phone_battery).put(put_phone_battery))
        .route(
            "/api/integrations/obs",
            get(obs_status).post(set_obs).delete(clear_obs),
        )
        .route(
            "/api/integrations/discord",
            get(discord_status).post(set_discord).delete(clear_discord),
        )
        .route("/api/integrations/discord/connect", post(discord_connect))
        .route("/api/integrations/discord/signout", post(discord_signout))
        .route("/api/integrations/meeting", get(meeting_status))
        .route("/api/radio", get(radio_stations).put(put_radio))
        .route("/api/rules", get(get_rules).put(put_rules))
        .route("/api/update", get(update_status).put(set_update_url))
        .route("/api/feeds", get(feeds_status))
        .route("/api/music/services", get(music_services))
        .route("/api/music/connect", post(music_connect))
        .route("/api/spotify/login", get(spotify_login))
        .route("/api/spotify/callback", get(spotify_callback))
        .route("/api/update/check", post(update_check))
        .route("/api/update/apply", post(update_apply))
        .route("/api/update/phones", post(update_phones))
        .route("/api/network", get(network_status))
        .route("/api/virtual-mic", get(vmic_status))
        .route("/api/virtual-mic/install", post(vmic_install))
        .route("/api/network/private", post(network_private))
        .route(
            "/api/update/phone-apk",
            post(offer_apk).layer(axum::extract::DefaultBodyLimit::max(200 << 20)),
        )
        .route("/api/radio/search", get(radio_search))
        .route(
            "/api/integrations/home-assistant",
            get(ha_status).post(set_ha).delete(clear_ha),
        )
        .route("/api/devices", get(devices))
        .route("/api/speech", get(speech).post(get_speech).delete(remove_speech))
        .route(
            "/api/devices/{key}",
            axum::routing::put(rename_device).delete(revoke_device),
        )
        .route("/api/plugins", get(plugins_status))
        .route("/api/plugins/reload", post(plugins_reload))
        .route(
            "/api/plugins/{id}/settings",
            axum::routing::put(plugin_settings),
        )
        .merge(crate::desktop::admin::router())
        .merge(crate::hardware::router())
        .merge(crate::pairing::router())
        .merge(crate::sound::routes())
        .merge(crate::dev::admin::routes())
        .merge(crate::everyday::admin::routes())
        .merge(crate::files::routes(state.hub.files.clone()))
        .merge(crate::continuity::routes(state.hub.continuity.clone()))
        .fallback(get(static_file));
    let token = crate::auth::ensure(&state.hub.config_path).expect("writing the admin token next to the config");
    protect(r, addr, Arc::new(token)).with_state(state)
}

/// Set on each request by [`protect`]: it carried the admin token.
#[derive(Clone, Copy)]
pub(crate) struct Authed(pub bool);

/// The admin API's guard (see [`guard`]) and security headers, on `r`.
pub(crate) fn protect<S: Clone + Send + Sync + 'static>(r: Router<S>, addr: SocketAddr, token: Arc<String>) -> Router<S> {
    let allowed: Arc<Vec<String>> = Arc::new(vec![
        addr.to_string(),
        format!("localhost:{}", addr.port()),
        format!("127.0.0.1:{}", addr.port()),
        format!("[::1]:{}", addr.port()),
    ]);
    r.layer(middleware::from_fn(move |mut req: Request, next: Next| {
            let allowed = allowed.clone();
            let token = token.clone();
            async move {
                if let Err(why) = guard(&allowed, req.method(), req.headers()) {
                    return (StatusCode::FORBIDDEN, why).into_response();
                }
                let path = req.uri().path().to_string();
                // The tray / `mirad admin` open /login?c=<code>: a cookie
                // for the panel, then the panel itself.
                if path == "/login" {
                    let c = req.uri().query().unwrap_or("").split('&').find_map(|kv| kv.strip_prefix("c=")).unwrap_or("");
                    // Signed in already (the page reloaded): nothing to check.
                    let known = presented(req.headers()).is_some_and(|t| crate::auth::same(&t, &token));
                    if !known && !crate::auth::use_code(c) {
                        return (StatusCode::FORBIDDEN, LOGIN_HELP).into_response();
                    }
                    // Where to: a page of the panel only (no other site).
                    let to = req.uri().query().unwrap_or("").split('&').find_map(|kv| kv.strip_prefix("to=")).unwrap_or("/");
                    let to = if to.starts_with('/') && !to.starts_with("//") && !to.contains(['\\', '%', ':']) { to } else { "/" };
                    let cookie = format!("{}={}; Path=/; HttpOnly; SameSite=Strict; Max-Age=34560000", crate::auth::COOKIE, token);
                    return ([(header::SET_COOKIE, cookie), (header::LOCATION, to.to_string()), (header::CACHE_CONTROL, "no-store".to_string())], StatusCode::SEE_OTHER).into_response();
                }
                let authed = presented(req.headers()).is_some_and(|t| crate::auth::same(&t, &token));
                // The API needs the token. Open: the panel's own files (no
                // data in them), webhooks (they check their rule's secret
                // when unauthenticated) and Spotify's sign-in redirect (a
                // top-level visit from spotify.com carries no Strict cookie;
                // its PKCE verifier protects it) and that of other
                // accounts (the same, and its `state` must be one Mira gave).
                // `/v1/` (the desktop's API, crate::continuity) too.
                let open = !(path.starts_with("/api/") || path.starts_with("/v1/")) || path == "/api/spotify/callback" || path == crate::everyday::admin::CALLBACK;
                if !authed && !open {
                    return (StatusCode::UNAUTHORIZED, LOGIN_HELP).into_response();
                }
                req.extensions_mut().insert(Authed(authed));
                let nonce = req.headers().get(crate::auth::NONCE).and_then(|v| v.to_str().ok()).map(String::from);
                let mut res = next.run(req).await;
                // Tools check they talk to the real mirad, not a program
                // squatting the port while it's down.
                if let (true, Some(n)) = (authed, nonce)
                    && let Ok(v) = header::HeaderValue::from_str(&crate::auth::proof(&token, &n))
                {
                    res.headers_mut().insert(crate::auth::PROOF, v);
                }
                // Never framed (clickjacking), never type-sniffed.
                let h = res.headers_mut();
                h.insert(header::X_FRAME_OPTIONS, header::HeaderValue::from_static("DENY"));
                h.insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
                h.insert(header::REFERRER_POLICY, header::HeaderValue::from_static("no-referrer"));
                h.entry(header::CONTENT_SECURITY_POLICY)
                    .or_insert(header::HeaderValue::from_static("frame-ancestors 'none'"));
                res
            }
        }))
}

const LOGIN_HELP: &str = "Open Mira's admin panel from Mira's tray icon or Start menu, or run `mirad admin`.";

/// The admin token a request carries: `Authorization: Bearer`, or the
/// panel's cookie.
fn presented(h: &axum::http::HeaderMap) -> Option<String> {
    if let Some(t) = h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")) {
        return Some(t.trim().to_string());
    }
    h.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|kv| {
        kv.trim().strip_prefix(crate::auth::COOKIE).and_then(|r| r.strip_prefix('=')).map(String::from)
    })
}

/// Who may use the admin API: this PC's own panel and local programs
/// (curl, `mirad hook`, `mirad pair`), nothing a website can trigger.
///
/// * Host must name this loopback address (DNS rebinding: a website's name
///   resolving to 127.0.0.1 still sends its own Host).
/// * A browser request must come from the panel itself: an Origin, when
///   sent, is this address; a change (POST/PUT/DELETE) that the browser
///   marks `Sec-Fetch-Site: cross-site`/`same-site` is refused. That stops
///   cross-site form posts and `fetch(.., {mode: "no-cors"})` to body-less
///   endpoints (CSRF), which the CORS preflight on JSON bodies didn't
///   cover. Programs send neither header and are let through.
fn guard(
    allowed: &[String],
    method: &axum::http::Method,
    headers: &axum::http::HeaderMap,
) -> Result<(), &'static str> {
    use axum::http::Method;
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if !allowed.iter().any(|a| a == host) {
        return Err("bad Host header");
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let o = origin.to_str().unwrap_or("");
        let h = o.strip_prefix("http://").unwrap_or("");
        // `pnpm dev` (debug builds only): vite's proxy keeps its own Origin.
        let dev = cfg!(debug_assertions) && matches!(h, "localhost:5173" | "127.0.0.1:5173");
        if !(allowed.iter().any(|a| a == h) || dev) {
            return Err("cross-origin request refused");
        }
        return Ok(());
    }
    let safe = matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS);
    let site = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok());
    if !safe && matches!(site, Some("cross-site" | "same-site")) {
        return Err("cross-site request refused");
    }
    Ok(())
}

/// Text into HTML (the Spotify callback page echoes what it was given).
pub(crate) fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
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
    // Each session's phone: the paired device it belongs to, by name.
    let mut names = std::collections::HashMap::new();
    for d in st.hub.security.devices() {
        for s in st.hub.security.sessions_of(&d.key) {
            if let Ok(Ok(stats)) = tokio::time::timeout(std::time::Duration::from_millis(50), s.stats()).await {
                names.insert(stats.session_id.to_string(), d.name.clone());
            }
        }
    }
    let mut sessions = Vec::new();
    for s in st.server.sessions() {
        if let Ok(stats) = s.stats().await {
            let id = stats.session_id.to_string();
            sessions.push(json!({
                "name": names.get(&id),
                "id": id,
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
        // Phones' batteries (connected ones first); settings are config
        // `integrations.phone_battery`.
        "phone_battery": crate::battery::phones(),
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
    // Looking at stats here keeps them sampled for a while.
    let now = crate::unix_now();
    let before = st.hub.stats_admin.swap(now, std::sync::atomic::Ordering::Relaxed);
    if before + 10 <= now {
        st.hub.watch_wake.wake(); // the sampler sleeps while nobody looks
    }
    let stats = st.hub.stats.borrow().clone();
    Json(json!({
        "audio": st.hub.audio_state(),
        "now_playing": np,
        "stats": stats,
        "tiles": tiles,
        "focus": *st.hub.focus.borrow(),
        "weather": *st.hub.weather.borrow(),
    }))
}

async fn get_config(State(st): St) -> Response {
    let cfg = st.hub.config.borrow().clone();
    ([(axum::http::header::ETAG, format!("\"{}\"", cfg.revision()))], Json((*cfg).clone())).into_response()
}

/// Replaces the config. `If-Match` (the `ETag` it was read with): refused
/// with 409 if it changed since, e.g. on a phone.
async fn put_config(State(st): St, headers: axum::http::HeaderMap, Json(cfg): Json<Config>) -> Response {
    let rev = headers.get(axum::http::header::IF_MATCH).and_then(|v| v.to_str().ok()).map(|v| v.trim_matches('"'));
    match st.hub.replace_config_if(cfg, rev) {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => err(StatusCode::CONFLICT, "Something changed since you opened this (on a phone, or in another tab). Reload it, then make your change again."),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

async fn setup_checks(State(st): St) -> Json<serde_json::Value> {
    Json(json!({ "checks": crate::setup::checks(&st.hub, st.port).await }))
}

/// Earlier versions of the config, newest first.
async fn config_backups(State(st): St) -> Json<serde_json::Value> {
    let list: Vec<_> = crate::config::backups(&st.hub.config_path)
        .into_iter()
        .filter_map(|p| Some(p.file_name()?.to_string_lossy().into_owned()))
        .collect();
    Json(json!({ "backups": list }))
}

#[derive(serde::Deserialize)]
struct RestoreReq {
    name: String,
}

/// Brings back the screens from an earlier version. Only them: sign-ins
/// and settings made since stay. The current version is backed up first.
async fn config_restore(State(st): St, Json(r): Json<RestoreReq>) -> Response {
    let Some(p) = crate::config::backups(&st.hub.config_path).into_iter().find(|p| p.file_name().is_some_and(|n| n.to_string_lossy() == r.name)) else {
        return err(StatusCode::NOT_FOUND, "no such version");
    };
    let res = std::fs::read(&p).map_err(anyhow::Error::from).and_then(|b| Ok(serde_json::from_slice::<Config>(&b)?)).and_then(|old| {
        st.hub.try_update(|cfg| {
            cfg.layouts = old.layouts;
            Ok(())
        })
    });
    match res {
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

/// Built and encoded once per gallery change (see [`crate::catalog::built`]).
async fn catalog(State(st): St) -> Response {
    let body = crate::catalog::built(&st.hub).admin_json.clone();
    ([(axum::http::header::CONTENT_TYPE, "application/json")], body).into_response()
}

#[derive(serde::Deserialize)]
struct EditReq {
    form: String,
    edit: mira_proto::LayoutEdit,
}

/// Same edit operations the phone uses (move, resize, add, remove, screens).
async fn edit(State(st): St, Json(req): Json<EditReq>) -> Response {
    match st.hub.apply_edit(&req.form, req.edit) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

// ---- home screen templates (templates.rs) ----------------------------------

async fn templates_list(State(st): St) -> Json<serde_json::Value> {
    let list: Vec<_> = crate::templates::TEMPLATES.iter().map(|t| json!({ "id": t.id, "name": t.name, "about": t.about })).collect();
    let backups: serde_json::Map<String, serde_json::Value> =
        crate::config::FORMS.iter().map(|f| (f.to_string(), json!(crate::templates::has_backup(&st.hub, f)))).collect();
    Json(json!({ "templates": list, "backup": backups }))
}

#[derive(serde::Deserialize)]
struct TemplateReq {
    #[serde(default)]
    id: String,
    form: String,
}

async fn templates_apply(State(st): St, Json(req): Json<TemplateReq>) -> Response {
    match crate::templates::apply(&st.hub, &req.id, &req.form) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

async fn templates_undo(State(st): St, Json(req): Json<TemplateReq>) -> Response {
    match crate::templates::undo(&st.hub, &req.form) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

#[derive(serde::Deserialize)]
struct TileReq {
    form: String,
    tile: crate::config::TileCfg,
}

/// Replaces one tile's settings (label, icon, kind, bind, actions); its
/// position and size stay as they are.
async fn put_tile(State(st): St, Json(req): Json<TileReq>) -> Response {
    match st.hub.put_tile(&req.form, req.tile) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

async fn plugins_status(State(st): St) -> Json<serde_json::Value> {
    let host = st.hub.plugins();
    let cfg = st.hub.config.borrow().clone();
    let list: Vec<_> = host
        .status()
        .into_iter()
        .map(|mut s| {
            // What it really asks for: `{address}` as the user's address.
            s.manifest.local_hosts = crate::plugins::wanted_hosts(&s.manifest, cfg.plugin_settings.get(&s.manifest.id));
            let mut values = host
                .get(&s.manifest.id)
                .map(|p| p.settings(cfg.plugin_settings.get(&s.manifest.id)));
            // Secrets are written here, never read back.
            let mut saved = Vec::new();
            if let Some(v) = &mut values {
                for d in s.manifest.settings.iter().filter(|d| d.secret) {
                    if v.get(&d.key).is_some_and(|x| !x.is_empty()) {
                        saved.push(d.key.clone());
                    }
                    v.insert(d.key.clone(), String::new());
                }
            }
            let hosts = cfg.plugin_hosts.get(&s.manifest.id).cloned().unwrap_or_default();
            json!({ "status": s, "values": values, "saved_secrets": saved, "allowed_hosts": hosts })
        })
        .collect();
    Json(json!({ "dir": host.dir.display().to_string(), "plugins": list }))
}

async fn plugins_reload(State(st): St) -> Json<serde_json::Value> {
    st.hub.reload_plugins();
    Json(json!({ "ok": true, "loaded": st.hub.plugins().all().count() }))
}

async fn plugin_settings(
    State(st): St,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(mut values): Json<std::collections::BTreeMap<String, String>>,
) -> Response {
    let secret: Vec<String> = st.hub.plugins().get(&id).map(|p| p.manifest.settings.iter().filter(|s| s.secret).map(|s| s.key.clone()).collect()).unwrap_or_default();
    let saved = st.hub.update_config(|cfg| {
        // A secret left empty stays as it was.
        for k in &secret {
            if values.get(k).is_none_or(String::is_empty)
                && let Some(old) = cfg.plugin_settings.get(&id).and_then(|m| m.get(k))
            {
                values.insert(k.clone(), old.clone());
            }
        }
        cfg.plugin_settings.insert(id.clone(), values);
        true
    });
    // A new address changes which hosts it may reach.
    if saved.is_ok() && st.hub.plugins().get(&id).is_some_and(|p| p.manifest.local_hosts.iter().any(|h| h.starts_with('{'))) {
        st.hub.reload_plugins();
    }
    match saved {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

/// Which local addresses an add-on may reach (of those it asks for).
async fn plugin_hosts(State(st): St, axum::extract::Path(id): axum::extract::Path<String>, Json(hosts): Json<Vec<String>>) -> Response {
    let saved = st.hub.update_config(|cfg| {
        if hosts.is_empty() {
            cfg.plugin_hosts.remove(&id);
        } else {
            cfg.plugin_hosts.insert(id, hosts);
        }
        true
    });
    match saved {
        Ok(()) => {
            st.hub.reload_plugins();
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

/// `mirad agent <name>` (see agents.rs).
async fn agent_event(State(st): St, axum::extract::Path(agent): axum::extract::Path<String>, Json(v): Json<serde_json::Value>) -> Response {
    if !crate::agents::NAMES.contains(&agent.as_str()) {
        return err(StatusCode::NOT_FOUND, "unknown agent");
    }
    let pid = v["pid"].as_u64().and_then(|p| u32::try_from(p).ok());
    Json(crate::agents::event(&st.hub, &agent, &v["event"], pid).await).into_response()
}

/// OpenCode's plugin waits here for what phones ask (see crate::steer).
async fn agent_listen(State(st): St, Json(v): Json<serde_json::Value>) -> Response {
    let Some(pid) = v["pid"].as_u64().and_then(|p| u32::try_from(p).ok()) else {
        return err(StatusCode::BAD_REQUEST, "no pid");
    };
    Json(st.hub.steer.listen(&st.hub, pid, v["dir"].as_str().unwrap_or_default()).await).into_response()
}

async fn speech(State(st): St) -> Json<serde_json::Value> {
    Json(st.hub.speech.status())
}

/// `{ "model": "base" | "small" }`: downloads it (follow with GET).
async fn get_speech(State(st): St, Json(v): Json<serde_json::Value>) -> Response {
    let id = v["model"].as_str().unwrap_or_default().to_string();
    if !crate::speech::MODELS.iter().any(|m| m.id == id) {
        return err(StatusCode::BAD_REQUEST, "no such model");
    }
    let hub = st.hub.clone();
    tokio::spawn(async move { hub.speech.get(&hub.http, &id).await });
    Json(json!({ "ok": true })).into_response()
}

async fn remove_speech(State(st): St) -> Json<serde_json::Value> {
    st.hub.speech.remove();
    Json(st.hub.speech.status())
}

async fn devices(State(st): St) -> Json<serde_json::Value> {
    let sec = &st.hub.security;
    let mut list = Vec::new();
    for d in sec.devices() {
        // How it is connected right now: the active path of its session
        // ("usb", "tether", "lan"), and every path that is up.
        let (mut via, mut paths) = (None::<String>, Vec::<String>::new());
        for s in sec.sessions_of(&d.key) {
            let Ok(Ok(stats)) = tokio::time::timeout(std::time::Duration::from_millis(50), s.stats()).await else {
                continue;
            };
            if via.is_none() {
                via = stats.active.map(|k| k.to_string());
            }
            for p in stats.paths.iter().filter(|p| p.up) {
                let k = p.kind.to_string();
                if !paths.contains(&k) {
                    paths.push(k);
                }
            }
        }
        list.push(json!({ "key": d.key, "name": d.name, "added": d.added, "last_seen": d.last_seen, "connected": sec.is_connected(&d.key), "via": via, "paths": paths, "can_ring": st.hub.continuity.phone(&d.key).is_some_and(|p| p.can_ring), "ringing": st.hub.continuity.phone(&d.key).is_some_and(|p| p.ringing) }));
    }
    Json(json!({
        "devices": list,
        "pc_key": crate::security::hex(&sec.identity.public),
        "lan_urls": st.hub.lan_urls,
        // "Active" | "Locked" | "DisplayOff" | "Sleeping" | "Idle"
        "presence": *st.hub.presence.borrow(),
        "phone_sleep_idle_min": st.hub.config.borrow().integrations.phone_sleep_idle_secs() / 60,
    }))
}

#[derive(serde::Deserialize)]
struct Rename {
    name: String,
}

async fn rename_device(
    State(st): St,
    axum::extract::Path(key): axum::extract::Path<String>,
    Json(r): Json<Rename>,
) -> Response {
    if st.hub.security.rename(&key, r.name.trim()) {
        Json(json!({ "ok": true })).into_response()
    } else {
        err(StatusCode::NOT_FOUND, "no such device")
    }
}

async fn revoke_device(
    State(st): St,
    axum::extract::Path(key): axum::extract::Path<String>,
) -> Response {
    if st.hub.security.revoke(&key).await {
        Json(json!({ "ok": true })).into_response()
    } else {
        err(StatusCode::NOT_FOUND, "no such device")
    }
}

#[derive(serde::Deserialize, Default)]
struct Hook {
    text: Option<String>,
    value: Option<f32>,
    on: Option<bool>,
    card: Option<crate::plugins::Card>,
    /// Shows a toast on every phone.
    notify: Option<String>,
}

/// Incoming webhook from local scripts/tools:
/// `curl -XPOST 127.0.0.1:7700/hooks/build -H 'content-type: application/json' -d '{"text":"passing"}'`
async fn incoming_hook(
    State(st): St,
    axum::extract::Path(name): axum::extract::Path<String>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
    headers: axum::http::HeaderMap,
    axum::Extension(Authed(authed)): axum::Extension<Authed>,
    Json(h): Json<Hook>,
) -> Response {
    // Without the admin token it's any program on the PC: like a webhook
    // from the network, only rules whose secret it carries fire, and it
    // can't put cards or states on the phone.
    if !authed {
        let secret = headers.get("x-mira-secret").and_then(|v| v.to_str().ok()).map(String::from).or_else(|| q.get("secret").cloned());
        crate::rules::happen(crate::rules::Happening::Webhook {
            name: name.clone(),
            secret,
            lan: true,
            body: h.text.clone().or(h.notify.clone()).unwrap_or_default(),
        });
        return Json(json!({ "ok": true })).into_response();
    }
    // Rules see the hook with its secret (if any).
    let secret = headers
        .get("x-mira-secret")
        .and_then(|v| v.to_str().ok())
        .map(String::from)
        .or_else(|| q.get("secret").cloned());
    crate::rules::happen(crate::rules::Happening::Webhook {
        name: name.clone(),
        secret,
        lan: false,
        body: h.text.clone().or(h.notify.clone()).unwrap_or_default(),
    });
    let state = if let Some(c) = h.card {
        Some(mira_proto::TileState::Card {
            title: c.title,
            value: c.value,
            sub: c.sub,
        })
    } else if let Some(on) = h.on {
        Some(mira_proto::TileState::On(on))
    } else if let Some(v) = h.value {
        Some(mira_proto::TileState::Value(v))
    } else {
        h.text.map(mira_proto::TileState::Text)
    };
    if let Some(s) = state {
        st.hub.hooks.send_modify(|m| {
            m.insert(name.clone(), s);
        });
    }
    if let Some(n) = h.notify {
        st.hub.toast(n);
    }
    let _ = st.hub.events.send(crate::hub::HubEvent::Hook(name));
    Json(json!({ "ok": true })).into_response()
}

#[derive(serde::Deserialize)]
struct WeatherReq {
    place: String,
    #[serde(default)]
    fahrenheit: bool,
}

/// Looks the place up (Open-Meteo geocoding) and saves it.
async fn set_weather(State(st): St, Json(r): Json<WeatherReq>) -> Response {
    let (label, lat, lon) = match crate::weather::geocode(&st.hub.http, r.place.trim()).await {
        Ok(x) => x,
        Err(e) => return err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    };
    let saved = st.hub.update_config(|cfg| {
        cfg.integrations.weather = Some(crate::config::WeatherCfg {
            place: label.clone(),
            lat,
            lon,
            fahrenheit: r.fahrenheit,
        });
        true
    });
    match saved {
        Ok(()) => Json(json!({ "ok": true, "place": label })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

/// Replaces the world clock cities (IANA names, checked by the page).
async fn put_world_cities(State(st): St, Json(cities): Json<Vec<String>>) -> Response {
    if cities.iter().any(|c| c.is_empty() || c.len() > 64 || !c.contains('/')) {
        return err(StatusCode::BAD_REQUEST, "use time zone names like Europe/London".to_string());
    }
    let saved = st.hub.update_config(|cfg| {
        cfg.integrations.world_cities = cities;
        true
    });
    match saved {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

/// Phone battery notices (thresholds) and the phones' last reports.
async fn get_phone_battery(State(st): St) -> Json<serde_json::Value> {
    let cfg = st.hub.config.borrow().integrations.phone_battery.clone();
    Json(json!({ "config": cfg, "phones": crate::battery::phones() }))
}

async fn put_phone_battery(State(st): St, Json(mut c): Json<crate::battery::BatteryCfg>) -> Response {
    if c.low.iter().any(|l| *l > 100) || c.full > 100 {
        return err(StatusCode::BAD_REQUEST, "levels are percentages (0–100)".to_string());
    }
    c.low.sort_unstable_by(|a, b| b.cmp(a));
    c.low.dedup();
    c.low.retain(|l| *l > 0);
    match st.hub.update_config(|cfg| {
        cfg.integrations.phone_battery = c;
        true
    }) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

async fn clear_weather(State(st): St) -> Response {
    let saved = st.hub.update_config(|cfg| {
        cfg.integrations.weather = None;
        true
    });
    match saved {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

async fn get_notes(State(st): St) -> Json<Vec<mira_proto::Note>> {
    Json(st.hub.config.borrow().notes.clone())
}

/// Replaces all checklists (admin editor).
async fn put_notes(State(st): St, Json(notes): Json<Vec<mira_proto::Note>>) -> Response {
    let mut ids = std::collections::HashSet::new();
    if notes
        .iter()
        .any(|n| n.id.is_empty() || !ids.insert(n.id.clone()))
    {
        return err(
            StatusCode::BAD_REQUEST,
            "checklist ids must be unique and non-empty",
        );
    }
    let saved = st.hub.update_config(|cfg| {
        cfg.notes = notes;
        true
    });
    match saved {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

/// Claude Code hook events (installed via the admin panel, opt-in).
async fn claude_hook(State(st): St, Json(v): Json<serde_json::Value>) -> Json<serde_json::Value> {
    st.hub.ai.hook(&v);
    st.hub.asks.note_profile(&v);
    st.hub.asks.on_event(&v);
    st.hub.steer.event(&st.hub, "claude", &v, None, v["last_assistant_message"].as_str());
    Json(json!({}))
}

/// A Claude Code decision hook (forwarded by `mirad hook`): shows it on the
/// phone and waits for the answer. `{}` = no decision, the terminal asks.
async fn claude_ask(State(st): St, Json(mut v): Json<serde_json::Value>) -> Json<serde_json::Value> {
    let pid = v["mira_pid"].as_u64().and_then(|p| u32::try_from(p).ok());
    let term = v["mira_term"].take();
    if let Some(o) = v.as_object_mut() {
        o.remove("mira_pid");
        o.remove("mira_term");
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if v["hook_event_name"] == "Elicitation" {
        return Json(claude_form(&st, &v, pid).await);
    }
    let asks = st.hub.asks.clone();
    // The plan prompt after "Approve · auto-accept edits" on the phone.
    if asks.take_plan_accept(v["session_id"].as_str().unwrap_or_default())
        && let Some(r) = crate::asks::plan_accept_reply(&v)
    {
        return Json(r);
    }
    let Some(mut ask) = crate::asks::ask_of(&v, now) else {
        return Json(json!({}));
    };
    asks.note_profile(&v);
    let profile = match v["transcript_path"].as_str().map(crate::asks::profile_of) {
        Some(p) if !p.is_empty() => p,
        _ => asks.profile(&ask.ask.session),
    };
    let route = st.hub.config.borrow().integrations.ai_questions.route_for(&profile);
    // A background session has no terminal, whichever it was started from.
    let background = term["CLAUDE_JOB_DIR"].is_string();
    let found = if background { Default::default() } else { crate::termdrive::detect(&term, crate::termdrive::which) };
    asks.note_term(&ask.ask.session, found.clone(), v["cwd"].as_str().unwrap_or_default(), &profile);
    // The rest of a question ask the phone timed out on: Claude asks it
    // again as told, and the terminal shows it (the phone had its turn).
    if asks.take_terminal_bound(&v) {
        asks.notice(&ask, &profile, "Asked in the terminal");
        return Json(json!({}));
    }
    let mut delivery = crate::asks::delivery(route, &ask.ask.kind);
    // Nobody sees a background session's own box: the card is the only
    // place to answer, so it waits as long as it may.
    // Without a phone too, once phones may start such sessions.
    let steer = st.hub.config.borrow().integrations.ai_steer.on;
    if background && delivery != crate::asks::Delivery::Terminal {
        delivery = crate::asks::Delivery::Phone(if steer { crate::asks::Window::Long } else { crate::asks::Window::Full });
    }
    if delivery == crate::asks::Delivery::Terminal {
        if asks.has_phone() {
            asks.notice(&ask, &profile, "Claude is asking in the terminal");
        }
        return Json(json!({}));
    }
    // No phone with a live link: `{}` at once, so the terminal asks now. (A
    // background session has none: a phone may come back meanwhile, and the
    // panel's Questions page shows it.)
    if !(background && steer) && !asks.has_phone() {
        return Json(json!({}));
    }
    ask.session_title = st
        .hub
        .ai
        .overview
        .borrow()
        .sessions
        .iter()
        .find(|s| s.id == ask.ask.session)
        .map(|s| s.title.clone())
        .unwrap_or_default();
    // The AI widget shows the session as waiting meanwhile.
    st.hub.ai.hook(&json!({
        "session_id": ask.ask.session, "hook_event_name": "Notification", "message": ask.ask.title,
    }));
    // "Both" in a terminal Mira can type into: Claude Code's own box shows
    // at once and the card types the phone's answer into it.
    let drv = crate::termdrive::Term::of(&found).map(|t| Arc::new(t) as Arc<dyn crate::termdrive::Driver>);
    Json(crate::asks::decide(&asks, &v, ask, delivery, drv, pid, &profile).await)
}

/// A form one of Claude Code's MCP servers shows (its Elicitation hook):
/// on the phone for its glance, else Claude Code's own dialog.
async fn claude_form(st: &AppState, v: &serde_json::Value, pid: Option<u32>) -> serde_json::Value {
    use crate::agents::Outcome;
    let none = json!({});
    let asks = &st.hub.asks;
    let server = v["mcp_server_name"].as_str().unwrap_or("An MCP server");
    let (message, schema) = (v["message"].as_str().unwrap_or_default(), &v["requested_schema"]);
    // A sign-in page (url mode) belongs on the PC; Mira's own forms are on
    // the phone already.
    if v["mode"] == "url" || server == "mira" {
        return none;
    }
    let Some(input) = crate::forms::questions(message, schema) else { return none };
    let n = json!({ "session_id": v["session_id"], "cwd": v["cwd"], "transcript_path": v["transcript_path"],
        "hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion", "tool_input": input, "form": true });
    let Some(mut ask) = crate::asks::ask_of(&n, crate::unix_now()) else { return none };
    ask.ask.title = format!("{server} (used by Claude) needs an answer").chars().take(120).collect();
    asks.note_profile(v);
    let profile = asks.profile(&ask.ask.session);
    let delivery = crate::asks::delivery(st.hub.config.borrow().integrations.ai_questions.route_for(&profile), "question");
    if delivery == crate::asks::Delivery::Terminal {
        asks.notice(&ask, &profile, "Claude is asking in the terminal");
        return none;
    }
    if !asks.has_phone() {
        return none;
    }
    let out = |action: &str, content: serde_json::Value| {
        let mut o = json!({ "hookEventName": "Elicitation", "action": action });
        if !content.is_null() {
            o["content"] = content;
        }
        json!({ "hookSpecificOutput": o })
    };
    match crate::agents::decide(asks, &n, ask, delivery, false, pid).await {
        // Partly answered, or not what the form takes: its own dialog.
        Outcome::Answers { answers, .. } => crate::forms::content(message, schema, &answers).map_or(none, |c| out("accept", c)),
        Outcome::Skip(_) => out("decline", serde_json::Value::Null),
        _ => none,
    }
}

/// The asks waiting now, for the PC's question page.
async fn desk_asks(State(st): St) -> Json<serde_json::Value> {
    let l: Vec<_> = st
        .hub
        .asks
        .desk()
        .into_iter()
        .map(|(a, step, in_terminal)| json!({ "ask": a, "step": step, "in_terminal": in_terminal, "who": crate::agents::label(&a.ask.agent) }))
        .collect();
    Json(json!({ "asks": l, "now": crate::unix_now() }))
}

#[derive(serde::Deserialize)]
struct DeskAnswer {
    /// None: someone started on it (it stays up, see [`crate::asks::Asks::seen`]).
    #[serde(default)]
    answer: Option<mira_proto::AgentAnswer>,
}

async fn desk_answer(State(st): St, axum::extract::Path(id): axum::extract::Path<String>, Json(b): Json<DeskAnswer>) -> Response {
    match b.answer {
        None => st.hub.asks.seen(&id),
        Some(a) => {
            if !st.hub.asks.answer(&id, a) {
                return err(StatusCode::GONE, "That question was already answered or is no longer waiting.");
            }
        }
    }
    Json(json!({ "ok": true })).into_response()
}

fn own_exe() -> String {
    std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "mirad".into())
}

/// AI apps on this PC and whether they use Mira (see connect.rs).
async fn ai_apps() -> Json<serde_json::Value> {
    Json(crate::connect::Dirs::here().map_or(json!([]), |d| crate::connect::list(&d, &own_exe())))
}

fn ai_app_set(id: &str, exe: Option<&str>) -> Response {
    let Some(d) = crate::connect::Dirs::here() else { return err(StatusCode::BAD_REQUEST, "no home directory") };
    match crate::connect::set(&d, id, exe) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

async fn ai_app_connect(axum::extract::Path(id): axum::extract::Path<String>) -> Response {
    ai_app_set(&id, Some(&own_exe()))
}

async fn ai_app_disconnect(axum::extract::Path(id): axum::extract::Path<String>) -> Response {
    ai_app_set(&id, None)
}

/// What `mirad mcp` sends to open an ask (see [`crate::mcp`]).
#[derive(serde::Deserialize)]
struct McpAskReq {
    /// AskUserQuestion's `questions`.
    #[serde(default)]
    questions: serde_json::Value,
    #[serde(default)]
    cwd: String,
    /// From CLAUDE_CONFIG_DIR ("default", "sol"…).
    #[serde(default)]
    profile: String,
    /// Claude Code's process (for Open on PC).
    #[serde(default)]
    pid: Option<u32>,
    /// Claude Code's id for the call, to find its session (see
    /// [`crate::asks::Asks::mcp_session`]).
    #[serde(default)]
    tool_use_id: String,
    /// The app can show the question itself (as a form). If not, Mira's
    /// page on the PC does. (Older `mirad mcp` don't say: Claude Code can.)
    #[serde(default = "yes")]
    form: bool,
    /// Which app asks (see [`crate::mcp::client_of`]); none: Claude Code.
    #[serde(default)]
    agent: String,
    #[serde(default)]
    agent_name: String,
}

fn yes() -> bool {
    true
}

/// The MCP tool's ask: the same card as the hook's AskUserQuestion, its
/// events streamed back as JSON lines for as long as the connection stays
/// (see [`crate::mcp::stream`]).
async fn claude_mcp_ask(State(st): St, Json(r): Json<McpAskReq>) -> Response {
    let asks = st.hub.asks.clone();
    let input = json!({ "questions": r.questions });
    let (session, transcript) = asks.mcp_session(&r.tool_use_id, &input, &r.cwd).unwrap_or_default();
    let v = json!({
        "session_id": session, "cwd": r.cwd, "transcript_path": transcript,
        "hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion", "tool_input": input,
    });
    let Some(mut ask) = crate::asks::ask_of(&v, crate::unix_now()) else {
        return err(StatusCode::BAD_REQUEST, "no questions");
    };
    let other = !r.agent.is_empty() && r.agent != "claude";
    let profile = if other {
        ask.ask.agent = r.agent.clone();
        let k = ask.ask.questions.len();
        ask.ask.title = if k == 1 { format!("{} has a question", r.agent_name) } else { format!("{} has {k} questions", r.agent_name) };
        // Desktop apps start this from the home folder or "/": no project.
        if !matches!(r.agent.as_str(), "codex" | "cursor" | "vscode" | "windsurf") {
            ask.ask.project = String::new();
        }
        String::new()
    } else {
        let p = [r.profile.clone(), crate::asks::profile_of(&transcript), asks.profile(&session)]
            .into_iter()
            .find(|p| !p.is_empty())
            .unwrap_or_else(|| "default".into());
        asks.set_profile(&session, &p);
        p
    };
    let route = st.hub.config.borrow().integrations.ai_questions.route_for(if other { &r.agent } else { &profile });
    let desk = (!r.form && other).then(|| {
        if route == crate::asks::Route::Terminal { crate::asks::Desk::Only } else { crate::asks::Desk::AndPhones }
    });
    if desk.is_some() && !asks.desk_open() {
        // The app has no question box, so Mira's opens, as its box would.
        let url = format!("http://127.0.0.1:{}/login?c={}&to=/ask", st.admin_port, crate::auth::login_code());
        tokio::task::spawn_blocking(move || open::that_detached(url));
    }
    if !session.is_empty() {
        ask.session_title = st
            .hub
            .ai
            .overview
            .borrow()
            .sessions
            .iter()
            .find(|s| s.id == session)
            .map(|s| s.title.clone())
            .unwrap_or_default();
        // The AI widget shows the session as waiting, as for the hook.
        st.hub.ai.hook(&json!({ "session_id": session, "hook_event_name": "Notification", "message": ask.ask.title }));
    }
    let rx = crate::mcp::stream(asks, route, ask, input, r.pid, &profile, desk);
    let lines = futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|l| (Ok::<_, std::io::Error>(l), rx)) });
    ([(header::CONTENT_TYPE, "application/x-ndjson")], axum::body::Body::from_stream(lines)).into_response()
}

#[derive(serde::Deserialize)]
struct McpEnd {
    id: String,
    /// "terminal" (answered or declined there) or "gone".
    #[serde(default)]
    how: String,
    /// "Answered" / "Declined".
    #[serde(default)]
    result: String,
}

/// The MCP tool's form won (or its call was cancelled): the card says so
/// on the phone and folds.
async fn claude_mcp_end(State(st): St, Json(e): Json<McpEnd>) -> Json<serde_json::Value> {
    Json(json!({ "ok": st.hub.asks.settle(&e.id, &e.how, &e.result) }))
}

#[derive(serde::Deserialize)]
struct StatusQuery {
    #[serde(default)]
    session: String,
    #[serde(default)]
    cwd: String,
    /// The Claude Code profile, from the status line's `transcript_path`
    /// (else the one the session's hooks last showed).
    #[serde(default)]
    profile: String,
    /// The terminal's environment (see [`crate::termdrive::env_json`]).
    #[serde(default)]
    term: String,
}

/// The line `mirad statusline` prints for a Claude Code session (plain
/// text with colour codes). Answered from memory: it's asked every second.
async fn claude_status(State(st): St, Query(q): Query<StatusQuery>) -> Response {
    use crate::statusline::Link;
    let asks = &st.hub.asks;
    let live = asks.live(&q.session, &q.cwd);
    let profile = if q.profile.is_empty() { asks.profile(&q.session) } else { q.profile.clone() };
    let route = st.hub.config.borrow().integrations.ai_questions.route_for(&profile);
    let terminal = route == crate::asks::Route::Terminal;
    let found = match serde_json::from_str::<serde_json::Value>(&q.term) {
        Ok(env) => {
            let f = crate::termdrive::detect(&env, crate::termdrive::which);
            asks.note_term(&q.session, f.clone(), &q.cwd, &profile);
            Some(f)
        }
        // An older `mirad statusline` (or none): what the hook last saw.
        Err(_) => asks.term(&q.session),
    };
    let both = match route {
        crate::asks::Route::Both => crate::statusline::both_label(found.as_ref()),
        _ => String::new(),
    };
    let link = if live.is_some() || terminal {
        Link::Phone // not shown while there's an ask
    } else if !asks.has_phone() {
        Link::None
    } else {
        let mut best = Link::Phone;
        for s in st.server.sessions() {
            // A busy link task mustn't hold up the status line.
            let Ok(Ok(stats)) = tokio::time::timeout(std::time::Duration::from_millis(15), s.stats()).await else {
                continue;
            };
            match stats.active.map(|k| k.to_string()).as_deref() {
                // USB tethering is the cable as well.
                Some("usb" | "tether") => {
                    best = Link::Usb;
                    break;
                }
                Some("lan") => best = Link::WiFi,
                Some("remote") if best == Link::Phone => best = Link::Remote,
                _ => {}
            }
        }
        best
    };
    (
        [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        crate::statusline::text(live.as_ref(), link, terminal, &both),
    )
        .into_response()
}

/// For the admin panel's Claude Code section: per terminal type whether
/// Mira can type phone answers into it, and each recent session's terminal.
async fn claude_terminals(State(st): St) -> Json<serde_json::Value> {
    let titles = st.hub.ai.overview.borrow().sessions.iter().map(|s| (s.id.clone(), s.title.clone())).collect::<std::collections::HashMap<_, _>>();
    let sessions: Vec<_> = st
        .hub
        .asks
        .terms()
        .into_iter()
        .map(|(id, t)| {
            json!({
                "session": id,
                "title": titles.get(&id).cloned().unwrap_or_default(),
                "cwd": t.cwd,
                "profile": t.profile,
                "kind": t.found.kind,
                "drivable": t.found.target.is_some(),
                "label": t.found.label(),
                "note": t.found.note,
                "age": t.at.elapsed().as_secs(),
            })
        })
        .collect();
    Json(json!({ "kinds": crate::termdrive::kinds(), "sessions": sessions }))
}

/// "Enable kitty remote control": appends `allow_remote_control
/// socket-only` and Mira's `listen_on` to kitty.conf where missing (backup
/// first). Only runs when the user clicks it; windows opened before need
/// reopening, since kitty reads these at start.
async fn enable_kitty() -> Response {
    let Some(path) = crate::termdrive::kitty_conf() else {
        return err(StatusCode::NOT_FOUND, "no home folder for kitty.conf");
    };
    match crate::termdrive::kitty_enable_at(&path) {
        Ok(added) => Json(json!({
            "ok": true,
            "path": path.display().to_string(),
            "added": added,
            "backup": if added.is_empty() { serde_json::Value::Null } else { json!(path.with_file_name("kitty.conf.mira-backup").display().to_string()) },
            "note": "Close and reopen kitty (every window started before this) for it to take effect.",
        }))
        .into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

async fn ai_overview(State(st): St) -> Json<mira_proto::AiOverview> {
    Json(st.hub.ai.overview.borrow().clone())
}

/// The observer hook used before `mirad hook --observe` (spawning curl took
/// ~4 ms per event, two events per tool call). Still recognised, so it is
/// replaced on the next connect and removed on disconnect.
const OLD_HOOK_CMD: &str = "/api/claude-hook";
const HOOK_EVENTS: &[&str] = &[
    "Notification",
    "Stop",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
];

/// settings.json of every Claude Code profile: ~/.claude and the extra
/// config dirs next to it (~/.claude-work… used via CLAUDE_CONFIG_DIR).
fn claude_settings() -> Vec<std::path::PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else {
        return Vec::new();
    };
    let mut dirs = vec![home.join(".claude")];
    if let Ok(rd) = std::fs::read_dir(&home) {
        let mut extra: Vec<_> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(".claude-"))
                    && (p.join("settings.json").exists() || p.join("projects").is_dir())
            })
            .collect();
        extra.sort();
        dirs.extend(extra);
    }
    dirs.into_iter().map(|d| d.join("settings.json")).collect()
}

/// The decision hook: this mirad, so Claude Code waits on the phone.
fn ask_cmd() -> String {
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string().replace('\\', "/"))
        .unwrap_or_else(|_| "mirad".into());
    format!("\"{exe}\" hook")
}

/// The observer hook: the same mirad, posting the event and printing
/// nothing (it reads the event on stdin, like the decision hook). `|| true`
/// as with curl before: an observer must never fail a tool call (an older
/// mirad at this path would reject `--observe` with exit code 2, which
/// Claude Code treats as "block").
fn observe_cmd(ask: &str) -> String {
    format!("{ask} --observe || true")
}

/// One of Mira's handlers (the observer or the decision hook)?
fn is_mira(h: &serde_json::Value) -> bool {
    let c = h["command"].as_str().unwrap_or_default();
    c.contains(OLD_HOOK_CMD) || (c.contains("mirad") && (c.ends_with("\" hook") || c.contains("\" hook --observe")))
}

fn has_handler(v: &serde_json::Value, event: &str, f: impl Fn(&str) -> bool) -> bool {
    v["hooks"][event].as_array().into_iter().flatten().any(|g| {
        g["hooks"].as_array().into_iter().flatten().any(|h| is_mira(h) && f(h["command"].as_str().unwrap_or_default()))
    })
}

fn is_observer(c: &str) -> bool {
    c.contains(OLD_HOOK_CMD) || c.contains("\" hook --observe")
}

fn hooks_installed(v: &serde_json::Value) -> bool {
    has_handler(v, "Notification", is_observer) && has_handler(v, "PermissionRequest", |c| c.ends_with("\" hook"))
}

/// Installed, but with the old curl observer: connecting again updates it.
fn hooks_outdated(v: &serde_json::Value) -> bool {
    HOOK_EVENTS.iter().any(|ev| has_handler(v, ev, |c| c.contains(OLD_HOOK_CMD)))
}

/// One profile's hooks: "installed" (this mirad's, current), "outdated"
/// (Mira's, but the old curl observer, another mirad path or missing a
/// part: Update fixes it) or "not installed".
fn hooks_state(v: Option<&serde_json::Value>, ask: &str) -> &'static str {
    let Some(v) = v else { return "not installed" };
    let any = HOOK_EVENTS.iter().chain(&["PermissionRequest", "Elicitation"]).any(|ev| has_handler(v, ev, |_| true));
    if !any {
        return "not installed";
    }
    let current = |c: &str| c == ask || c == observe_cmd(ask);
    let all_current = v["hooks"].as_object().into_iter().flatten().all(|(ev, _)| !has_handler(v, ev, |c| !current(c)));
    // An install from before 1.13.1: the decide hooks' short timeout and no
    // status line (where the user has none of their own). Update fixes both.
    let decide_current = ["PermissionRequest", "PreToolUse", "Elicitation"].iter().all(|ev| {
        v["hooks"][ev].as_array().into_iter().flatten().flat_map(|g| g["hooks"].as_array().into_iter().flatten()).all(|h| {
            !(is_mira(h) && h["command"].as_str().is_some_and(|c| c.ends_with("\" hook")))
                || (h["timeout"] == crate::asks::HOOK_TIMEOUT && h["statusMessage"] == crate::asks::HOOK_STATUS)
        })
    });
    let line_current = match statusline_of(v) {
        "other" => true,
        "mira" => v["statusLine"]["command"].as_str() == Some(statusline_cmd(ask).as_str()),
        _ => false,
    };
    // MCP servers' forms on the phone (added after 1.27).
    let forms = has_handler(v, "Elicitation", |c| c.ends_with("\" hook"));
    if hooks_installed(v) && forms && !hooks_outdated(v) && all_current && decide_current && line_current {
        "installed"
    } else {
        "outdated"
    }
}

/// The profile's name as the phone shows it: `~/.claude` → "default",
/// `~/.claude-sol` → "sol".
fn profile_name(settings: &std::path::Path) -> String {
    let dir = settings.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    match dir.as_str() {
        ".claude" => "default".into(),
        d => d.strip_prefix(".claude-").unwrap_or(d).to_string(),
    }
}

/// The names of the Claude Code profiles on this PC ("default", "sol"…).
pub(crate) fn claude_profiles() -> Vec<String> {
    claude_settings().iter().map(|p| profile_name(p)).collect()
}

async fn claude_hooks_status() -> Json<serde_json::Value> {
    let ask = ask_cmd();
    let profiles: Vec<_> = claude_settings()
        .into_iter()
        .map(|p| {
            let v = read_json(&p);
            let mcp = mcp_state(read_json(&claude_json(&p)).as_ref(), v.as_ref());
            // Mira's old MCP server (1.15–1.16) still set up: Update takes
            // it out, so Claude isn't offered a second way to ask.
            let state = match hooks_state(v.as_ref(), &ask) {
                "installed" if mcp != "none" => "outdated",
                s => s,
            };
            json!({
                "name": profile_name(&p),
                "path": p.display().to_string(),
                "state": state,
                // "none", or what's left of Mira's old MCP server:
                // "registered" (in .claude.json) or "allowed" (only its
                // allow rule in settings.json).
                "mcp": mcp,
                // "mira", "other" (the user's own, never replaced) or "none".
                "statusline": v.as_ref().map_or("none", statusline_of),
                // Kept for older admin pages.
                "installed": state != "not installed",
                "outdated": state == "outdated",
            })
        })
        .collect();
    let installed = !profiles.is_empty() && profiles.iter().all(|p| p["state"] == "installed");
    let outdated = profiles.iter().any(|p| p["state"] == "outdated");
    Json(json!({ "installed": installed, "outdated": outdated, "profiles": profiles }))
}

/// `?profile=<name>` picks one profile; without it, every profile.
#[derive(serde::Deserialize, Default)]
struct HookTarget {
    profile: Option<String>,
}

/// Adds Mira's hooks and status line to the profile's settings.json, or
/// every profile's (keeps everything else, writes a backup), and takes out
/// what 1.15–1.16 added for "both" and no longer uses: the
/// `mcp__mira__ask` allow rule and Mira's MCP server (see [`remove_mcp`]).
/// Only runs when the user clicks it in the admin panel.
async fn install_claude_hooks(axum::extract::Query(t): axum::extract::Query<HookTarget>) -> Response {
    let ask = ask_cmd();
    let line = statusline_cmd(&ask);
    let paths = match target_settings(t.profile.as_deref()) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::NOT_FOUND, e),
    };
    let claude = find_claude();
    let (mut done, mut failed) = (Vec::new(), Vec::new());
    for path in paths {
        if let Err(e) = edit_settings_in(&path, |v| {
            add_hooks(v, &ask);
            add_statusline(v, &line);
            strip_allow(v);
        }) {
            return err(StatusCode::BAD_REQUEST, e);
        }
        done.push(path.display().to_string());
        if let Err(e) = remove_mcp(&path, claude.as_deref()).await {
            failed.push(format!("{}: {e}", profile_name(&path)));
        }
    }
    let mut r = json!({ "ok": true, "paths": done });
    if !failed.is_empty() {
        // The hooks are in; the old server only offers Claude a second way.
        r["error"] = json!(format!("Hooks installed, but Mira's old MCP server couldn't be removed: {}", failed.join("; ")));
    }
    Json(r).into_response()
}

/// Takes only Mira's hooks, status line, and any old allow rule and MCP
/// server out again.
async fn remove_claude_hooks(axum::extract::Query(t): axum::extract::Query<HookTarget>) -> Response {
    let paths = match target_settings(t.profile.as_deref()) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::NOT_FOUND, e),
    };
    let claude = find_claude();
    let mut done = Vec::new();
    for path in paths {
        if let Err(e) = edit_settings_in(&path, |v| {
            strip_hooks(v);
            strip_statusline(v);
            strip_allow(v);
        }) {
            return err(StatusCode::BAD_REQUEST, e);
        }
        if let Err(e) = remove_mcp(&path, claude.as_deref()).await {
            return err(StatusCode::BAD_REQUEST, e);
        }
        done.push(path.display().to_string());
    }
    Json(json!({ "ok": true, "paths": done })).into_response()
}


fn read_json(p: &std::path::Path) -> Option<serde_json::Value> {
    std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str(&t).ok())
}

/// Where a profile's user-scope MCP servers live (what `claude mcp add
/// --scope user` writes): `~/.claude.json` for the default profile,
/// `<dir>/.claude.json` for a CLAUDE_CONFIG_DIR one (`~/.claude-sol`…).
fn claude_json(settings: &std::path::Path) -> std::path::PathBuf {
    let dir = settings.parent().unwrap_or(std::path::Path::new("."));
    match (profile_name(settings).as_str(), dir.parent()) {
        ("default", Some(home)) => home.join(".claude.json"),
        _ => dir.join(".claude.json"),
    }
}

/// A `mira` entry that is Mira's (any mirad path), not someone else's
/// server of that name.
fn is_mira_mcp(e: &serde_json::Value) -> bool {
    e["command"].as_str().is_some_and(|c| c.contains("mirad")) && e["args"] == json!(["mcp"])
}

fn has_allow(settings: &serde_json::Value) -> bool {
    settings["permissions"]["allow"].as_array().is_some_and(|a| a.iter().any(|r| r == crate::asks::MCP_TOOL))
}

/// What's left in a profile of Mira's old MCP server (1.15–1.16):
/// "registered" (Mira's `mira` server in its .claude.json), "allowed" (only
/// the `mcp__mira__ask` allow rule in settings.json) or "none". Anything
/// but "none" makes the profile "outdated": Update takes it out.
fn mcp_state(claude_json: Option<&serde_json::Value>, settings: Option<&serde_json::Value>) -> &'static str {
    if claude_json.and_then(|v| v["mcpServers"].get("mira")).is_some_and(is_mira_mcp) {
        "registered"
    } else if settings.is_some_and(has_allow) {
        "allowed"
    } else {
        "none"
    }
}

/// Removes the allow rule, and `allow` / `permissions` left empty by that.
fn strip_allow(v: &mut serde_json::Value) {
    let Some(p) = v.get_mut("permissions").and_then(|p| p.as_object_mut()) else { return };
    if let Some(a) = p.get_mut("allow").and_then(|a| a.as_array_mut()) {
        if !a.iter().any(|r| r == crate::asks::MCP_TOOL) {
            return;
        }
        a.retain(|r| r != crate::asks::MCP_TOOL);
        if a.is_empty() {
            p.remove("allow");
        }
    }
    if p.is_empty() {
        v.as_object_mut().map(|o| o.remove("permissions"));
    }
}

/// Takes Mira's server out of `mcpServers` (only Mira's).
fn unset_mcp(v: &mut serde_json::Value) -> Result<bool, String> {
    if !v["mcpServers"].get("mira").is_some_and(is_mira_mcp) {
        return Ok(false);
    }
    Ok(v["mcpServers"].as_object_mut().is_some_and(|m| m.remove("mira").is_some()))
}

/// Changes a JSON file Claude Code also writes (`.claude.json`, rewritten
/// while it runs): written to a temp file next to it and renamed over it,
/// so it's never half-written, and only if the file didn't change since it
/// was read (else read again and retry), so Claude Code's own writes
/// aren't lost. Keeps the file's permissions (it is private).
fn edit_json_atomic(
    path: &std::path::Path,
    f: impl Fn(&mut serde_json::Value) -> Result<bool, String>,
) -> Result<bool, String> {
    for _ in 0..8 {
        let text = std::fs::read_to_string(path).ok();
        let mut v: serde_json::Value = serde_json::from_str(text.as_deref().unwrap_or("{}"))
            .map_err(|e| format!("{} isn't valid JSON: {e}", path.display()))?;
        if !f(&mut v)? {
            return Ok(false);
        }
        let out = serde_json::to_string_pretty(&v).unwrap_or_default();
        let tmp = path.with_extension(format!("json.mira-{}.tmp", std::process::id()));
        std::fs::write(&tmp, out).map_err(|e| format!("{}: {e}", tmp.display()))?;
        match std::fs::metadata(path) {
            Ok(m) => {
                let _ = std::fs::set_permissions(&tmp, m.permissions());
            }
            #[cfg(unix)]
            Err(_) => {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
            }
            #[cfg(not(unix))]
            Err(_) => {}
        }
        if std::fs::read_to_string(path).ok() != text {
            let _ = std::fs::remove_file(&tmp);
            std::thread::sleep(std::time::Duration::from_millis(50));
            continue;
        }
        return std::fs::rename(&tmp, path).map(|()| true).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("{}: {e}", path.display())
        });
    }
    Err(format!("{} kept changing; try again", path.display()))
}

/// Claude Code's CLI, for registering the MCP server its own way. The
/// daemon runs from a login service, often without ~/.local/bin on PATH.
fn find_claude() -> Option<std::path::PathBuf> {
    let names: &[&str] = if cfg!(windows) { &["claude.exe", "claude.cmd"] } else { &["claude"] };
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(std::path::PathBuf::from);
    let mut dirs: Vec<std::path::PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(h) = home {
        dirs.extend([h.join(".local/bin"), h.join(".claude/local"), h.join(".npm-global/bin")]);
    }
    dirs.iter().flat_map(|d| names.iter().map(move |n| d.join(n))).find(|p| p.is_file())
}

/// Runs `claude <args>` for the profile of `settings`: CLAUDE_CONFIG_DIR
/// set to its folder, unset for the default profile (else the CLI would
/// write the wrong .claude.json). True if it succeeded.
async fn claude_cli(claude: &std::path::Path, settings: &std::path::Path, args: &[&str]) -> bool {
    let mut c = tokio::process::Command::new(claude);
    c.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).kill_on_drop(true);
    match (profile_name(settings).as_str(), settings.parent()) {
        ("default", _) | (_, None) => c.env_remove("CLAUDE_CONFIG_DIR"),
        (_, Some(dir)) => c.env("CLAUDE_CONFIG_DIR", dir),
    };
    let run = async { c.status().await.is_ok_and(|s| s.success()) };
    tokio::time::timeout(std::time::Duration::from_secs(20), run).await.unwrap_or(false)
}

/// Takes Mira's old MCP server out of the profile of `settings` (only
/// Mira's: someone else's "mira" stays): `claude mcp remove --scope user
/// mira` with the profile's CLAUDE_CONFIG_DIR when the CLI is there, so
/// Claude Code edits its own config; else (or if that didn't take) by
/// editing its .claude.json directly (see [`edit_json_atomic`]).
async fn remove_mcp(settings: &std::path::Path, claude: Option<&std::path::Path>) -> Result<(), String> {
    let path = claude_json(settings);
    if !read_json(&path).is_some_and(|v| v["mcpServers"].get("mira").is_some_and(is_mira_mcp)) {
        return Ok(());
    }
    if let Some(cli) = claude {
        claude_cli(cli, settings, &["mcp", "remove", "--scope", "user", "mira"]).await;
        if !read_json(&path).is_some_and(|v| v["mcpServers"].get("mira").is_some()) {
            return Ok(());
        }
    }
    tokio::task::spawn_blocking(move || edit_json_atomic(&path, unset_mcp))
        .await
        .map_err(|e| e.to_string())?
        .map(|_| ())
}

/// The status line command: the same mirad as the hooks.
fn statusline_cmd(ask: &str) -> String {
    match ask.strip_suffix(" hook") {
        Some(exe) => format!("{exe} statusline"),
        None => "mirad statusline".into(),
    }
}

/// Mira's own status line (any mirad path)?
fn is_mira_statusline(v: &serde_json::Value) -> bool {
    let c = v["statusLine"]["command"].as_str().unwrap_or_default();
    c.contains("mirad") && c.trim_end().ends_with(" statusline")
}

/// "mira" (ours), "other" (the user's own: left alone) or "none".
fn statusline_of(v: &serde_json::Value) -> &'static str {
    match v.get("statusLine") {
        None | Some(serde_json::Value::Null) => "none",
        Some(_) if is_mira_statusline(v) => "mira",
        Some(_) => "other",
    }
}

/// Mira's live status line, refreshed every second (the fastest Claude
/// Code allows) so the phone's countdown shows in the terminal. Only where
/// there's no status line yet or it is Mira's already: a user's own is
/// never replaced (the status reports it instead).
fn add_statusline(v: &mut serde_json::Value, cmd: &str) {
    if statusline_of(v) == "other" {
        return;
    }
    if !v.is_object() {
        *v = json!({});
    }
    v["statusLine"] = json!({ "type": "command", "command": cmd, "refreshInterval": 1 });
}

/// Removes the status line only if it is Mira's.
fn strip_statusline(v: &mut serde_json::Value) {
    if is_mira_statusline(v)
        && let Some(o) = v.as_object_mut()
    {
        o.remove("statusLine");
    }
}

/// The settings.json of `profile`, or of every profile (else why not,
/// for a 404).
fn target_settings(profile: Option<&str>) -> Result<Vec<std::path::PathBuf>, String> {
    let paths: Vec<_> = claude_settings().into_iter().filter(|p| profile.is_none_or(|n| profile_name(p) == n)).collect();
    if paths.is_empty() {
        return Err(profile.map_or("no home directory".into(), |n| format!("no Claude Code profile named {n}")));
    }
    Ok(paths)
}

/// Changes one settings.json, backing it up first (next to it, as
/// `settings.json.mira-backup`). Left alone when nothing changes.
fn edit_settings_in(path: &std::path::Path, f: impl Fn(&mut serde_json::Value)) -> Result<(), String> {
    let text = std::fs::read_to_string(path).ok();
    let mut v: serde_json::Value = serde_json::from_str(text.as_deref().unwrap_or("{}"))
        .map_err(|e| format!("{} isn't valid JSON: {e}", path.display()))?;
    let before = v.clone();
    f(&mut v);
    if v == before {
        return Ok(());
    }
    if let Some(t) = &text {
        std::fs::write(path.with_extension("json.mira-backup"), t)
            .map_err(|e| format!("backing up {}: {e}", path.display()))?;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(path, serde_json::to_string_pretty(&v).unwrap_or_default())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Removes Mira's handlers, and groups and events left empty by that.
fn strip_hooks(v: &mut serde_json::Value) {
    let Some(hooks) = v["hooks"].as_object_mut() else {
        return;
    };
    for groups in hooks.values_mut() {
        let Some(gs) = groups.as_array_mut() else { continue };
        gs.retain_mut(|g| match g["hooks"].as_array_mut() {
            Some(hs) if hs.iter().any(is_mira) => {
                hs.retain(|h| !is_mira(h));
                !hs.is_empty()
            }
            _ => true,
        });
    }
    hooks.retain(|_, g| g.as_array().is_none_or(|a| !a.is_empty()));
    if hooks.is_empty() {
        v.as_object_mut().map(|o| o.remove("hooks"));
    }
}

/// Mira's hooks, fresh (an older install or another mirad path is replaced).
fn add_hooks(v: &mut serde_json::Value, ask: &str) {
    strip_hooks(v);
    if !v.is_object() {
        *v = json!({});
    }
    if !v["hooks"].is_object() {
        v["hooks"] = json!({});
    }
    let decide = |matcher: &str| {
        json!({ "matcher": matcher, "hooks": [{
            "type": "command", "command": ask,
            "timeout": crate::asks::HOOK_TIMEOUT, "statusMessage": crate::asks::HOOK_STATUS,
        }] })
    };
    let mut add = |ev: &str, entry: serde_json::Value| match v["hooks"][ev].as_array_mut() {
        Some(a) => a.push(entry),
        None => v["hooks"][ev] = json!([entry]),
    };
    let observe = observe_cmd(ask);
    for ev in HOOK_EVENTS {
        add(ev, json!({ "matcher": "", "hooks": [{ "type": "command", "command": observe }] }));
    }
    add("PermissionRequest", decide(""));
    add("PreToolUse", decide("AskUserQuestion|ExitPlanMode"));
    add("Elicitation", decide(""));
}

#[cfg(test)]
mod hook_tests {
    use super::*;

    #[test]
    fn connect_and_disconnect_keep_other_hooks() {
        let mine = json!({ "matcher": "Bash", "hooks": [{ "type": "command", "command": "~/lint.sh" }] });
        let mut v = json!({ "model": "x", "hooks": { "PreToolUse": [mine.clone()] } });
        add_hooks(&mut v, "\"/usr/bin/mirad\" hook");
        assert!(hooks_installed(&v));
        assert_eq!(v["hooks"]["PreToolUse"][0], mine);
        assert_eq!(v["hooks"]["PreToolUse"].as_array().unwrap().len(), 3);
        assert_eq!(v["hooks"]["PermissionRequest"][0]["hooks"][0]["timeout"], 600);
        assert!(v["hooks"]["PreToolUse"][2]["hooks"][0]["statusMessage"].as_str().unwrap().starts_with("📱 On your phone (Mira)"));
        // Again (e.g. mirad moved): replaced, not doubled.
        add_hooks(&mut v, "\"/opt/mirad\" hook");
        assert_eq!(v["hooks"]["PreToolUse"].as_array().unwrap().len(), 3);
        assert_eq!(v["hooks"]["PermissionRequest"].as_array().unwrap().len(), 1);
        strip_hooks(&mut v);
        assert_eq!(v, json!({ "model": "x", "hooks": { "PreToolUse": [mine] } }));
        let mut only = json!({});
        add_hooks(&mut only, "\"mirad\" hook");
        strip_hooks(&mut only);
        assert_eq!(only, json!({}));
    }

    #[test]
    fn old_curl_observer_is_replaced() {
        let curl = "curl -s -m 2 -X POST http://127.0.0.1:7700/api/claude-hook -H 'content-type: application/json' --data-binary @- >/dev/null 2>&1 || true";
        let mut v = json!({ "hooks": {} });
        for ev in HOOK_EVENTS {
            v["hooks"][ev] = json!([{ "matcher": "", "hooks": [{ "type": "command", "command": curl }] }]);
        }
        v["hooks"]["PermissionRequest"] = json!([{ "matcher": "", "hooks": [{ "type": "command", "command": "\"/usr/bin/mirad\" hook", "timeout": 120 }] }]);
        assert!(hooks_installed(&v) && hooks_outdated(&v));
        add_hooks(&mut v, "\"/usr/bin/mirad\" hook");
        assert!(hooks_installed(&v) && !hooks_outdated(&v));
        assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 1);
        assert_eq!(v["hooks"]["Stop"][0]["hooks"][0]["command"], "\"/usr/bin/mirad\" hook --observe || true");
        strip_hooks(&mut v);
        assert_eq!(v, json!({}));
    }

    #[test]
    fn status_line_never_replaces_the_users_own() {
        let cmd = statusline_cmd("\"/usr/bin/mirad\" hook");
        assert_eq!(cmd, "\"/usr/bin/mirad\" statusline");
        // None yet: Mira's goes in, and comes out again.
        let mut v = json!({ "model": "x" });
        assert_eq!(statusline_of(&v), "none");
        add_statusline(&mut v, &cmd);
        assert_eq!(v["statusLine"], json!({ "type": "command", "command": cmd, "refreshInterval": 1 }));
        assert_eq!(statusline_of(&v), "mira");
        // Mira's from another path: updated.
        add_statusline(&mut v, "\"/opt/mirad\" statusline");
        assert_eq!(v["statusLine"]["command"], "\"/opt/mirad\" statusline");
        strip_statusline(&mut v);
        assert_eq!(v, json!({ "model": "x" }));
        // The user's own: left as it is, by install and removal alike.
        let own = json!({ "type": "command", "command": "~/.claude/statusline.sh", "padding": 0 });
        let mut v = json!({ "statusLine": own.clone() });
        add_statusline(&mut v, &cmd);
        add_hooks(&mut v, "\"/usr/bin/mirad\" hook");
        assert_eq!(v["statusLine"], own);
        assert_eq!(statusline_of(&v), "other");
        strip_statusline(&mut v);
        strip_hooks(&mut v);
        assert_eq!(v, json!({ "statusLine": own }));
    }

    #[test]
    fn each_profile_has_a_state_and_a_name() {
        let ask = "\"/usr/bin/mirad\" hook";
        assert_eq!(hooks_state(None, ask), "not installed");
        assert_eq!(hooks_state(Some(&json!({ "theme": "dark" })), ask), "not installed");
        let mut v = json!({});
        add_hooks(&mut v, ask);
        assert_eq!(hooks_state(Some(&v), ask), "outdated", "no status line yet");
        add_statusline(&mut v, &statusline_cmd(ask));
        assert_eq!(hooks_state(Some(&v), ask), "installed");
        // The user's own status line doesn't make it outdated.
        let mut own = v.clone();
        own["statusLine"] = json!({ "type": "command", "command": "~/line.sh" });
        assert_eq!(hooks_state(Some(&own), ask), "installed");
        // A 1.13.0 install (timeout 120, no spinner text): Update.
        let mut old = v.clone();
        old["hooks"]["PermissionRequest"][0]["hooks"][0]["timeout"] = json!(120);
        assert_eq!(hooks_state(Some(&old), ask), "outdated");
        // Another mirad path (moved, or an old build): Update replaces it.
        assert_eq!(hooks_state(Some(&v), "\"/opt/mirad\" hook"), "outdated");
        // Only part of it left.
        v["hooks"].as_object_mut().unwrap().remove("PermissionRequest");
        assert_eq!(hooks_state(Some(&v), ask), "outdated");
        let p = |s: &str| std::path::PathBuf::from(s);
        assert_eq!(profile_name(&p("/home/u/.claude/settings.json")), "default");
        assert_eq!(profile_name(&p("/home/u/.claude-sol/settings.json")), "sol");
        assert_eq!(profile_name(&p("/home/u/.claude-mov/settings.json")), "mov");
    }

    /// Update takes out what 1.15–1.16 set up for "both" (Mira's MCP
    /// server and its allow rule); other servers, rules and keys stay as
    /// they are, and someone else's "mira" is never touched.
    #[test]
    fn the_old_mcp_server_and_its_allow_rule_go() {
        let dir = std::env::temp_dir().join(format!("mira-mcp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let profile = dir.join(".claude-sol");
        std::fs::create_dir_all(&profile).unwrap();
        let settings = profile.join("settings.json");
        let cj = claude_json(&settings);
        assert_eq!(cj, profile.join(".claude.json"));
        assert_eq!(claude_json(&dir.join(".claude/settings.json")), dir.join(".claude.json"), "the default profile's is in the home folder");
        let other = json!({ "type": "stdio", "command": "npx", "args": ["x"], "env": {} });
        let mira = json!({ "type": "stdio", "command": "/usr/bin/mirad", "args": ["mcp"], "env": {} });
        std::fs::write(&cj, json!({ "numStartups": 3, "mcpServers": { "other": other, "mira": mira }, "projects": { "/p": {} } }).to_string()).unwrap();
        std::fs::write(&settings, json!({ "permissions": { "allow": ["Bash(ls:*)", "mcp__mira__ask"], "deny": ["WebFetch"] } }).to_string()).unwrap();
        assert_eq!(mcp_state(read_json(&cj).as_ref(), read_json(&settings).as_ref()), "registered");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&cj, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        // No CLI here: the direct edit.
        rt.block_on(remove_mcp(&settings, None)).unwrap();
        let v = read_json(&cj).unwrap();
        assert_eq!(v["mcpServers"], json!({ "other": other }));
        assert_eq!((v["numStartups"].clone(), v["projects"].clone()), (json!(3), json!({ "/p": {} })));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&cj).unwrap().permissions().mode() & 0o777, 0o600, "kept private");
        }
        assert_eq!(mcp_state(Some(&v), read_json(&settings).as_ref()), "allowed", "the rule alone still counts");
        edit_settings_in(&settings, strip_allow).unwrap();
        assert_eq!(read_json(&settings).unwrap()["permissions"], json!({ "allow": ["Bash(ls:*)"], "deny": ["WebFetch"] }));
        assert_eq!(mcp_state(Some(&v), read_json(&settings).as_ref()), "none");
        // Again: nothing to do.
        rt.block_on(remove_mcp(&settings, None)).unwrap();
        let mut only = json!({ "permissions": { "allow": ["mcp__mira__ask"] } });
        strip_allow(&mut only);
        assert_eq!(only, json!({}));
        // Someone else's "mira": never removed, and not counted.
        std::fs::write(&cj, json!({ "mcpServers": { "mira": other } }).to_string()).unwrap();
        rt.block_on(remove_mcp(&settings, None)).unwrap();
        assert_eq!(read_json(&cj).unwrap()["mcpServers"]["mira"], other);
        assert_eq!(mcp_state(read_json(&cj).as_ref(), None), "none");
        // No .claude.json at all: fine.
        std::fs::remove_file(&cj).unwrap();
        rt.block_on(remove_mcp(&settings, None)).unwrap();
        assert!(!cj.exists());
        assert!(std::fs::read_dir(&profile).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".tmp")), "no temp file left");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The removal through Claude Code's own CLI, when one is there:
    /// `cargo test -- --ignored claude_cli_removes` (it runs `claude mcp
    /// remove` against a temporary CLAUDE_CONFIG_DIR, never a real profile).
    #[test]
    #[ignore]
    fn claude_cli_removes() {
        let claude = find_claude().expect("claude on PATH");
        let dir = std::env::temp_dir().join(format!("mira-cli-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let profile = dir.join(".claude-test");
        std::fs::create_dir_all(&profile).unwrap();
        let settings = profile.join("settings.json");
        std::fs::write(
            profile.join(".claude.json"),
            r#"{"mcpServers":{"other":{"type":"stdio","command":"x","args":[],"env":{}},"mira":{"type":"stdio","command":"/usr/bin/mirad","args":["mcp"],"env":{}}}}"#,
        )
        .unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(remove_mcp(&settings, Some(&claude))).unwrap();
        let v = read_json(&profile.join(".claude.json")).unwrap();
        assert!(v["mcpServers"].get("mira").is_none() && v["mcpServers"]["other"]["command"] == "x");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn settings_file_is_backed_up() {
        let dir = std::env::temp_dir().join(format!("mira-hooks-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("settings.json");
        std::fs::write(&p, r#"{"theme":"dark"}"#).unwrap();
        edit_settings_in(&p, |v| add_hooks(v, "\"mirad\" hook")).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("settings.json.mira-backup")).unwrap(), r#"{"theme":"dark"}"#);
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert!(hooks_installed(&v) && v["theme"] == "dark");
        edit_settings_in(&p, strip_hooks).unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v, json!({ "theme": "dark" }));
        let _ = std::fs::remove_dir_all(dir);
    }
}

async fn save_integration(
    st: &AppState,
    f: impl FnOnce(&mut crate::config::Integrations),
) -> Response {
    let saved = st.hub.update_config(|cfg| {
        f(&mut cfg.integrations);
        true
    });
    match saved {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

async fn obs_status(State(st): St) -> Json<serde_json::Value> {
    let s = st.hub.obs.state.borrow().clone();
    let cfg = st.hub.config.borrow().integrations.obs.clone();
    Json(json!({
        "configured": cfg.is_some(),
        "host": cfg.as_ref().map(|c| c.host.clone()),
        "port": cfg.as_ref().map(|c| c.port),
        "connected": s.connected, "scene": s.scene, "scenes": s.scenes,
        "recording": s.recording, "streaming": s.streaming,
        "paused": s.record_paused, "virtualcam": s.virtualcam,
        "inputs": s.inputs.len(), "sources": s.sources.len(),
    }))
}

async fn set_obs(State(st): St, Json(c): Json<crate::config::ObsCfg>) -> Response {
    save_integration(&st, |i| i.obs = Some(c)).await
}

async fn clear_obs(State(st): St) -> Response {
    save_integration(&st, |i| i.obs = None).await
}

/// Discord settings and live state. Never the secret or the tokens.
async fn discord_status(State(st): St) -> Json<serde_json::Value> {
    use crate::discord::Link;
    let cfg = st.hub.config.borrow().integrations.discord.clone();
    let secrets = st.hub.discord.secrets.get();
    let s = st.hub.discord.state.borrow().clone();
    let (link, error) = match &s.link {
        Link::Off => ("off", None),
        Link::NotRunning => ("not_running", None),
        Link::Authorizing => ("authorizing", None),
        Link::Declined => ("declined", None),
        Link::Connected => ("connected", None),
        Link::Failed(e) => ("failed", Some(e.clone())),
    };
    Json(json!({
        "configured": cfg.as_ref().is_some_and(|c| !c.client_id.is_empty()) || !crate::discord::MIRA_APP_ID.is_empty(),
        // Mira's own app is built in: nothing to set up, just Connect.
        "builtin": !crate::discord::MIRA_APP_ID.is_empty(),
        "client_id": cfg.as_ref().map(|c| c.client_id.clone()).unwrap_or_default(),
        "redirect_uri": cfg.as_ref().map(|c| c.redirect_uri.clone()).unwrap_or_else(crate::config::discord_redirect),
        "keys": cfg.map(|c| c.keys).unwrap_or_default(),
        "has_secret": !secrets.client_secret.is_empty(),
        "signed_in": secrets.token.is_some(),
        "link": link, "error": error, "user": s.user,
        "mute": s.mute, "deaf": s.deaf, "vesktop": s.vesktop,
        "channel": s.channel.as_ref().map(|c| c.name.clone()),
        "members": s.channel.as_ref().map(|c| c.members.len()).unwrap_or(0),
    }))
}

#[derive(serde::Deserialize)]
struct DiscordForm {
    #[serde(default)]
    client_id: String,
    /// Empty keeps the saved one.
    #[serde(default)]
    client_secret: String,
    #[serde(default = "crate::config::discord_redirect")]
    redirect_uri: String,
    #[serde(default)]
    keys: crate::config::DiscordKeys,
}

async fn set_discord(State(st): St, Json(f): Json<DiscordForm>) -> Response {
    let id = f.client_id.trim().to_string();
    if !id.is_empty() && !id.chars().all(|c| c.is_ascii_digit()) {
        return err(StatusCode::BAD_REQUEST, "the application id is a number (General Information → Application ID)");
    }
    let secret = f.client_secret.trim().to_string();
    if !secret.is_empty() {
        st.hub.discord.secrets.update(|s| s.client_secret = secret);
    }
    let cfg = crate::config::DiscordCfg {
        client_id: id,
        redirect_uri: match f.redirect_uri.trim() {
            "" => crate::config::discord_redirect(),
            r => r.to_string(),
        },
        keys: f.keys,
        channels: st.hub.config.borrow().integrations.discord.as_ref().map(|d| d.channels.clone()).unwrap_or_default(),
    };
    let r = save_integration(&st, |i| i.discord = Some(cfg)).await;
    st.hub.discord.connect_now();
    r
}

async fn clear_discord(State(st): St) -> Response {
    st.hub.discord.secrets.update(|s| *s = Default::default());
    let r = save_integration(&st, |i| i.discord = None).await;
    st.hub.discord.sign_out();
    r
}

/// Try now and allow Discord's Authorize prompt again.
async fn discord_connect(State(st): St) -> Json<serde_json::Value> {
    st.hub.discord.connect_now();
    Json(json!({ "ok": true }))
}

async fn discord_signout(State(st): St) -> Json<serde_json::Value> {
    st.hub.discord.sign_out();
    Json(json!({ "ok": true }))
}

async fn meeting_status(State(st): St) -> Json<serde_json::Value> {
    let m = crate::meetings::current(&st.hub).await;
    Json(json!({
        "app": m.app.map(|a| a.name()),
        "mic": m.mic,
        "mic_any": m.mic_any,
        "windows_visible": m.window.is_some()
            || !tokio::task::spawn_blocking(mira_platform::focus::windows).await.unwrap_or_default().is_empty(),
    }))
}

async fn ha_status(State(st): St) -> Json<serde_json::Value> {
    let cfg = st.hub.config.borrow().integrations.home_assistant.clone();
    let status = st.hub.ha.status.borrow().clone();
    let list: Vec<_> = st.hub.ha.entities.borrow().iter().map(|(id, e)| json!({ "id": id, "name": e.name, "state": e.text(id) })).collect();
    Json(json!({ "configured": cfg.is_some(), "url": cfg.map(|c| c.url), "entities": list.len(), "connected": status.connected, "error": status.error, "list": list }))
}

async fn set_ha(State(st): St, Json(c): Json<crate::config::HaCfg>) -> Response {
    // Check the URL and token before saving.
    let probe = st
        .hub
        .http
        .get(format!("{}/api/", c.url.trim_end_matches('/')))
        .bearer_auth(&c.token)
        .send()
        .await;
    match probe.map(|r| r.status()) {
        Ok(s) if s.is_success() => save_integration(&st, |i| i.home_assistant = Some(c)).await,
        Ok(s) => err(
            StatusCode::BAD_REQUEST,
            format!("Home Assistant answered {s} (check the token)"),
        ),
        Err(e) => err(
            StatusCode::BAD_REQUEST,
            format!("can't reach Home Assistant: {e}"),
        ),
    }
}

async fn clear_ha(State(st): St) -> Response {
    save_integration(&st, |i| i.home_assistant = None).await
}

#[derive(serde::Deserialize)]
struct Q {
    q: String,
}

async fn radio_search(State(st): St, axum::extract::Query(q): axum::extract::Query<Q>) -> Response {
    match crate::radio::search(&st.hub.http, q.q.trim()).await {
        Ok(v) => Json(json!(v)).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, format!("{e:#}")),
    }
}

async fn radio_stations(State(st): St) -> Json<serde_json::Value> {
    let playing = st.hub.radio.playing.borrow().clone();
    Json(json!({ "stations": st.hub.config.borrow().integrations.radio, "playing": playing }))
}

async fn put_radio(State(st): St, Json(stations): Json<Vec<crate::config::Station>>) -> Response {
    save_integration(&st, |i| i.radio = stations).await
}

async fn get_rules(State(st): St) -> Json<Vec<crate::config::Rule>> {
    Json(st.hub.config.borrow().rules.clone())
}

async fn put_rules(State(st): St, Json(rules): Json<Vec<crate::config::Rule>>) -> Response {
    let saved = st.hub.update_config(|cfg| {
        cfg.rules = rules;
        true
    });
    match saved {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

async fn update_status(State(st): St) -> Json<serde_json::Value> {
    Json(json!({
        "version": crate::update::VERSION,
        "platform": crate::update::platform(),
        "url": st.hub.config.borrow().update_url,
        "default_url": crate::update::DEFAULT_URL,
        "auto": st.hub.config.borrow().auto_update,
        "available": *st.hub.update.borrow(),
        // Why this copy can't update itself (a package manager's job).
        "managed": crate::update::managed_elsewhere(),
    }))
}

#[derive(serde::Deserialize)]
struct UrlReq {
    url: Option<String>,
    /// Install new releases by themselves; left as is when missing.
    #[serde(default)]
    auto: Option<bool>,
}

async fn set_update_url(State(st): St, Json(r): Json<UrlReq>) -> Response {
    let saved = st.hub.update_config(|cfg| {
        cfg.update_url = r.url.filter(|u| !u.trim().is_empty());
        if let Some(a) = r.auto {
            cfg.auto_update = a;
        }
        true
    });
    if let Err(e) = saved {
        return err(StatusCode::BAD_REQUEST, format!("{e:#}"));
    }
    update_check(State(st)).await
}

async fn update_check(State(st): St) -> Response {
    match st.hub.check_update().await {
        None => Json(json!({ "ok": true, "available": *st.hub.update.borrow() })).into_response(),
        Some(e) => err(StatusCode::BAD_GATEWAY, e),
    }
}

/// Downloads, verifies and installs the new mirad, then restarts.
async fn update_apply(State(st): St) -> Response {
    let Some(m) = st.hub.update.borrow().clone() else {
        return err(StatusCode::BAD_REQUEST, "no update available");
    };
    let dir = st.hub.config_path.parent().map(std::path::Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
    match crate::update::apply_self(&st.hub.http, &m, &dir).await {
        Ok(crate::update::Applied::Restart(exe)) => {
            // Answer first, then restart.
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                crate::update::restart(exe);
            });
            Json(json!({ "ok": true, "version": m.version })).into_response()
        }
        Ok(crate::update::Applied::Installer) => {
            Json(json!({ "ok": true, "version": m.version, "installer": true })).into_response()
        }
        Err(e) => err(StatusCode::BAD_GATEWAY, format!("{e:#}")),
    }
}

/// Virtual microphones for the phone's mic (Windows: VB-CABLE).
async fn vmic_status() -> Json<serde_json::Value> {
    Json(json!({ "windows": cfg!(windows), "cables": crate::vcable::installed() }))
}

/// Installs VB-CABLE (Windows asks for admin rights).
async fn vmic_install(State(st): St) -> Response {
    let dir = st.hub.config_path.parent().map(std::path::Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
    match crate::vcable::install(&st.hub.http, &dir).await {
        Ok(()) => Json(json!({ "ok": true, "cables": crate::vcable::installed() })).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, format!("{e:#}")),
    }
}

/// Windows networks set to Public (Mira's port is blocked on those).
async fn network_status() -> Json<serde_json::Value> {
    Json(json!({ "public": crate::winnet::check().await }))
}

/// Makes the Public networks Private (Windows asks for admin rights).
async fn network_private() -> Response {
    let idx: Vec<u32> = crate::winnet::check().await.iter().map(|n| n.index).collect();
    match crate::winnet::make_private(&idx) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

/// Installs the release's Android app on phones connected over USB.
async fn update_phones(State(st): St) -> Response {
    let url = st.hub.update_url();
    let m = match crate::update::check(&st.hub.http, &url).await {
        Ok(m) => m,
        Err(e) => return err(StatusCode::BAD_GATEWAY, format!("{e:#}")),
    };
    match crate::update::update_phones(&st.hub, &m).await {
        Ok(r) => Json(json!({ "ok": true, "results": r })).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, format!("{e:#}")),
    }
}

#[derive(serde::Deserialize)]
struct ApkQuery {
    version: String,
}

/// Offers a local APK (the request body) to connected phones, e.g.
/// `curl --data-binary @app.apk 'localhost:7700/api/update/phone-apk?version=1.2.0'`.
async fn offer_apk(
    State(st): St,
    axum::extract::Query(q): axum::extract::Query<ApkQuery>,
    body: axum::body::Bytes,
) -> Response {
    use sha2::Digest;
    if body.len() < 4 || &body[..4] != b"PK\x03\x04" {
        return err(StatusCode::BAD_REQUEST, "not an APK");
    }
    let sha256: String = sha2::Sha256::digest(&body).iter().map(|b| format!("{b:02x}")).collect();
    st.hub.apk.send_replace(Some(Arc::new(crate::update::Apk {
        version: q.version,
        sha256: sha256.clone(),
        bytes: body.to_vec(),
    })));
    Json(json!({ "ok": true, "sha256": sha256 })).into_response()
}

/// Starts Spotify sign-in (PKCE) with the client id saved in the config.
async fn spotify_login(State(st): St) -> Response {
    let id = st
        .hub
        .config
        .borrow()
        .integrations
        .music
        .as_ref()
        .map(|m| m.spotify_client_id.clone())
        .unwrap_or_default();
    if id.is_empty() {
        return err(StatusCode::BAD_REQUEST, "save your Spotify client id first");
    }
    axum::response::Redirect::to(&st.hub.spotify.login_url(&id)).into_response()
}

#[derive(serde::Deserialize)]
struct SpotifyCb {
    code: Option<String>,
    error: Option<String>,
}

async fn spotify_callback(
    State(st): St,
    axum::extract::Query(q): axum::extract::Query<SpotifyCb>,
) -> Response {
    let page = |msg: &str| {
        Html(format!("<!doctype html><meta charset=utf-8><body style='font:16px system-ui;background:#000;color:#fff;padding:40px'><h2>{}</h2><a style='color:#9b8cff' href='/integrations'>Back to Mira</a>", html_escape(msg))).into_response()
    };
    let Some(code) = q.code else {
        return page(&format!(
            "Spotify sign-in cancelled ({})",
            q.error.unwrap_or_default()
        ));
    };
    let Some(client_id) = st.hub.config.borrow().integrations.music.as_ref().map(|m| m.spotify_client_id.clone()) else {
        return page("Save your Spotify client id first.");
    };
    match st
        .hub
        .spotify
        .finish_login(&st.hub.http, &client_id, &code)
        .await
    {
        Ok(refresh) => {
            // Into the config as it is now, not as it was before Spotify answered.
            match st.hub.update_config(|cfg| cfg.integrations.music.as_mut().map(|m| m.spotify_refresh_token = refresh).is_some()) {
                Ok(()) => page("Spotify connected ✓"),
                Err(e) => page(&format!("Couldn't save: {e:#}")),
            }
        }
        Err(e) => page(&format!("Spotify sign-in failed: {e:#}")),
    }
}

/// Feed titles/status (for the Integrations page) and MQTT connectivity.
async fn feeds_status(State(st): St) -> Json<serde_json::Value> {
    let feeds: serde_json::Map<String, serde_json::Value> = st
        .hub
        .feeds
        .borrow()
        .iter()
        .map(|(k, f)| {
            (
                k.clone(),
                json!({ "title": f.title, "status": f.status, "items": f.items.len() }),
            )
        })
        .collect();
    Json(json!({ "feeds": feeds, "mqtt_connected": *st.hub.mqtt.connected.borrow() }))
}

async fn ai_detail(
    State(st): St,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    let ai = st.hub.ai.clone();
    match tokio::task::spawn_blocking(move || ai.detail(&id)).await {
        Ok(Some(d)) => Json(d).into_response(),
        _ => err(StatusCode::NOT_FOUND, "no such session"),
    }
}

/// Probed now, not the poller's copy: the panel asks every few seconds and
/// should see Cider the moment it starts.
async fn music_services(State(st): St) -> Json<Vec<mira_proto::MusicService>> {
    Json(crate::feeds::services::status_now(&st.hub).await)
}

#[derive(serde::Deserialize)]
struct ConnectBody {
    id: String,
}

async fn music_connect(State(st): St, Json(b): Json<ConnectBody>) -> Response {
    match crate::feeds::services::connect(&st.hub, &b.id).await {
        Ok(message) => Json(json!({ "ok": true, "message": message })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, HeaderValue, Method};

    fn h(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut m = HeaderMap::new();
        for (k, v) in pairs {
            m.insert(*k, HeaderValue::from_static(v));
        }
        m
    }

    #[test]
    fn only_this_pc_may_use_the_admin_api() {
        let allowed = vec!["127.0.0.1:7700".to_string(), "localhost:7700".to_string()];
        let ok = |m: &Method, hs: &[(&'static str, &'static str)]| guard(&allowed, m, &h(hs)).is_ok();
        // curl / mirad CLI: no Origin.
        assert!(ok(&Method::POST, &[("host", "127.0.0.1:7700")]));
        // The panel itself.
        assert!(ok(&Method::POST, &[("host", "127.0.0.1:7700"), ("origin", "http://127.0.0.1:7700"), ("sec-fetch-site", "same-origin")]));
        // DNS rebinding: someone else's name.
        assert!(!ok(&Method::GET, &[("host", "evil.example:7700")]));
        // CSRF: a website posting to the panel.
        assert!(!ok(&Method::POST, &[("host", "127.0.0.1:7700"), ("origin", "https://evil.example")]));
        assert!(!ok(&Method::POST, &[("host", "127.0.0.1:7700"), ("origin", "null")]));
        assert!(!ok(&Method::POST, &[("host", "127.0.0.1:7700"), ("sec-fetch-site", "cross-site")]));
        // Following a link to the panel is fine; reading it from a site isn't.
        assert!(ok(&Method::GET, &[("host", "127.0.0.1:7700"), ("sec-fetch-site", "cross-site")]));
        assert!(!ok(&Method::GET, &[("host", "127.0.0.1:7700"), ("origin", "https://evil.example")]));
    }

    #[test]
    fn echoed_text_is_escaped() {
        assert_eq!(html_escape("<script>a&'\"</script>"), "&lt;script&gt;a&amp;&#39;&quot;&lt;/script&gt;");
    }
}
