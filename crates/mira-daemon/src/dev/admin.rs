//! Admin API for the Dev page and the rule builder (merged into the
//! loopback-only admin router).

use super::{DevCfg, docker, systemd, tasks};
use crate::AppState;
use axum::extract::{Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

type St = State<Arc<AppState>>;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/dev", get(overview))
        .route("/api/dev/projects", post(add_project).put(put_projects))
        .route("/api/dev/rescan", post(rescan))
        .route("/api/dev/run", post(run_op))
        .route("/api/dev/logs", get(get_logs))
        .route("/api/dev/docker", put(set_docker))
        .route("/api/dev/units", get(units))
        .route("/api/dev/services", put(set_services))
        .route("/api/dev/servers", put(set_servers))
        .route("/api/dev/open", put(set_open))
        .route("/api/dev/github", get(gh_repos).put(set_gh_repos))
        .route("/api/dev/targets", get(targets))
        .route("/api/rules/log", get(rules_log))
        .route("/api/rules/test", post(rules_test))
        .route("/api/rules/hook-urls", get(hook_urls))
}

fn err(code: StatusCode, e: impl std::fmt::Display) -> Response {
    (code, Json(json!({ "error": e.to_string() }))).into_response()
}

fn save_dev(st: &AppState, f: impl FnOnce(&mut DevCfg) -> Result<(), String>) -> Response {
    let saved = st.hub.try_update(|cfg| f(&mut cfg.integrations.dev).map_err(anyhow::Error::msg));
    match saved {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

async fn overview(State(st): St) -> Json<serde_json::Value> {
    let cfg = st.hub.config.borrow().clone();
    let dev = &cfg.integrations.dev;
    let projects: Vec<_> = dev
        .projects
        .iter()
        .map(|p| {
            let list: Vec<_> = super::project_tasks(p, false)
                .into_iter()
                .map(|d| {
                    let status = super::runner().status(&d.id);
                    json!({ "task": d, "chosen": p.tasks.contains(&d.id), "status": status })
                })
                .collect();
            json!({ "path": p.path, "name": p.name, "exists": std::path::Path::new(&p.path).is_dir(), "tasks": list })
        })
        .collect();
    let gh = cfg.integrations.github.as_ref();
    Json(json!({
        "projects": projects,
        "docker": { "cfg": dev.docker, "state": super::docker_state() },
        "services": { "cfg": dev.services, "state": super::services_state() },
        "servers": dev.servers,
        "open": { "cfg": dev.open, "ideas": super::open::ideas() },
        "github": { "on": gh.is_some(), "repos": gh.map(|g| g.repos.clone()).unwrap_or_default() },
        "phones": *super::phones().borrow(),
    }))
}

#[derive(Deserialize)]
struct AddProject {
    path: String,
    #[serde(default)]
    name: String,
}

pub fn expand(p: &str) -> std::path::PathBuf {
    let p = p.trim();
    match (p.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => std::path::PathBuf::from(home).join(rest),
        _ => std::path::PathBuf::from(p),
    }
}

fn slug(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "project".into() } else { s }
}

async fn add_project(State(st): St, Json(r): Json<AddProject>) -> Response {
    let path = match std::fs::canonicalize(expand(&r.path)) {
        Ok(p) if p.is_dir() => p,
        _ => {
            return err(
                StatusCode::BAD_REQUEST,
                format!("{} isn't a folder", r.path.trim()),
            );
        }
    };
    let path_s = path.display().to_string();
    let base = if r.name.trim().is_empty() {
        path.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    } else {
        r.name.trim().to_string()
    };
    save_dev(&st, |d| {
        if d.projects.iter().any(|p| p.path == path_s) {
            return Err("that folder is already added".into());
        }
        let base = slug(&base);
        let mut name = base.clone();
        let mut n = 2;
        while d.projects.iter().any(|p| p.name == name) {
            name = format!("{base}-{n}");
            n += 1;
        }
        let p = tasks::Project {
            path: path_s.clone(),
            name,
            tasks: vec![],
        };
        super::project_tasks(&p, true);
        d.projects.push(p);
        Ok(())
    })
}

/// Replaces the project list (remove a project, pick tasks).
async fn put_projects(State(st): St, Json(projects): Json<Vec<tasks::Project>>) -> Response {
    let mut names = std::collections::HashSet::new();
    if projects
        .iter()
        .any(|p| p.name.is_empty() || p.path.is_empty() || !names.insert(p.name.clone()))
    {
        return err(
            StatusCode::BAD_REQUEST,
            "projects need a unique name and a path",
        );
    }
    save_dev(&st, |d| {
        d.projects = projects;
        Ok(())
    })
}

async fn rescan(State(st): St) -> Json<serde_json::Value> {
    let projects = st.hub.config.borrow().integrations.dev.projects.clone();
    let n: usize = projects
        .iter()
        .map(|p| super::project_tasks(p, true).len())
        .sum();
    st.hub.config.send_modify(|_| {}); // refresh feeds and the phones' gallery
    Json(json!({ "ok": true, "tasks": n }))
}

#[derive(Deserialize)]
struct RunReq {
    target: String,
    op: String,
}

async fn run_op(State(st): St, Json(r): Json<RunReq>) -> Response {
    match super::op(&st.hub, &r.target, &r.op, false).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")),
    }
}

#[derive(Deserialize)]
struct LogsQ {
    source: String,
}

async fn get_logs(State(st): St, Query(q): Query<LogsQ>) -> Response {
    match super::logs(&st.hub, &q.source, false).await {
        Ok((title, lines)) => Json(json!({ "title": title, "lines": lines })).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, format!("{e:#}")),
    }
}

async fn set_docker(State(st): St, Json(c): Json<Option<docker::DockerCfg>>) -> Response {
    save_dev(&st, |d| {
        d.docker = c;
        Ok(())
    })
}

#[derive(Deserialize)]
struct UnitsQ {
    #[serde(default)]
    system: bool,
}

async fn units(Query(q): Query<UnitsQ>) -> Response {
    match systemd::list(q.system).await {
        Ok(l) => Json(json!(l)).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, format!("{e:#}")),
    }
}

/// `{ "on": bool }`
async fn set_servers(State(st): St, Json(v): Json<serde_json::Value>) -> Response {
    save_dev(&st, |d| {
        d.servers = v["on"] == true;
        Ok(())
    })
}

/// `{ "folder", "command" }`, or null: off.
async fn set_open(State(st): St, Json(v): Json<Option<super::open::OpenCfg>>) -> Response {
    if let Some(c) = &v {
        if !expand(&c.folder).is_dir() {
            return err(StatusCode::BAD_REQUEST, format!("{} isn't a folder", c.folder.trim()));
        }
        if let Err(e) = super::open::words(&c.command, "x") {
            return err(StatusCode::BAD_REQUEST, format!("{e:#}"));
        }
    }
    save_dev(&st, |d| {
        d.open = v;
        Ok(())
    })
}

async fn set_services(State(st): St, Json(mut list): Json<Vec<systemd::ServiceRef>>) -> Response {
    if let Some(bad) = list.iter().find(|s| !systemd::valid_unit(&s.unit)) {
        return err(
            StatusCode::BAD_REQUEST,
            format!("`{}` isn't a unit name", bad.unit),
        );
    }
    list.dedup();
    save_dev(&st, |d| {
        d.services = list;
        Ok(())
    })
}

/// The user's repos, from `gh repo list` (for picking).
async fn gh_repos() -> Response {
    let out = tokio::process::Command::new("gh")
        .args([
            "repo",
            "list",
            "--limit",
            "100",
            "--json",
            "nameWithOwner",
            "-q",
            ".[].nameWithOwner",
        ])
        .output()
        .await;
    match out {
        Ok(o) if o.status.success() => {
            let list: Vec<String> = String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(String::from)
                .collect();
            Json(json!(list)).into_response()
        }
        Ok(o) => err(
            StatusCode::BAD_GATEWAY,
            String::from_utf8_lossy(&o.stderr).trim(),
        ),
        Err(_) => err(StatusCode::NOT_FOUND, "the gh CLI isn't installed"),
    }
}

async fn set_gh_repos(State(st): St, Json(repos): Json<Vec<String>>) -> Response {
    let repos: Vec<String> = repos
        .into_iter()
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .collect();
    if let Some(bad) = repos.iter().find(|r| !crate::feeds::github::valid_repo(r)) {
        return err(StatusCode::BAD_REQUEST, format!("`{bad}` isn't owner/name"));
    }
    let saved = st.hub.update_config(|cfg| {
        cfg.integrations
            .github
            .get_or_insert_with(Default::default)
            .repos = repos;
        true
    });
    match saved {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

/// Everything a "Dev" action can point at (action editor picker).
async fn targets(State(st): St) -> Json<serde_json::Value> {
    let dev = st.hub.config.borrow().integrations.dev.clone();
    let mut v = Vec::new();
    for p in &dev.projects {
        for d in super::project_tasks(p, false) {
            v.push(json!({ "target": format!("task:{}", d.id), "label": format!("{} · {}", p.name, d.label), "kind": "Task" }));
        }
    }
    for c in super::docker_state().containers {
        v.push(
            json!({ "target": format!("docker:{}", c.name), "label": c.name, "kind": "Container" }),
        );
    }
    for s in &dev.services {
        v.push(json!({ "target": s.source(), "label": s.unit, "kind": if s.system { "System service" } else { "Service" } }));
    }
    Json(json!(v))
}

async fn rules_log() -> Json<Vec<crate::rules::RuleRun>> {
    Json(crate::rules::log())
}

async fn rules_test(
    State(st): St,
    Json(r): Json<crate::config::Rule>,
) -> Json<crate::rules::RuleRun> {
    Json(crate::rules::test(st.hub.clone(), r).await)
}

/// Base URLs for incoming webhooks: this PC (admin port) and the LAN
/// (device port; needs a secret).
async fn hook_urls(State(st): St, headers: axum::http::HeaderMap) -> Json<serde_json::Value> {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("127.0.0.1:7700");
    let lan: Vec<String> = st
        .hub
        .lan_urls
        .iter()
        .map(|u| {
            u.replacen("ws://", "http://", 1)
                .trim_end_matches("/link")
                .to_string()
                + "/hooks/"
        })
        .collect();
    Json(json!({ "local": format!("http://{host}/hooks/"), "lan": lan }))
}
