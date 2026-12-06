//! Internet radio (C3): one station at a time, played on the PC with mpv
//! where it's installed; on Windows without mpv, by Mira itself
//! ([crate::radio_native]), so nothing needs installing.

use crate::config::Station;
use anyhow::{Context, Result};
use std::process::Stdio;
use std::sync::Mutex;
use tokio::process::{Child, Command};
use tokio::sync::watch;
use tracing::info;


/// What's playing: mpv, or Mira's own player.
enum Playing {
    Mpv(Child),
    Native(crate::radio_native::Player),
}

pub struct Radio {
    child: Mutex<Option<Playing>>,
    url: Mutex<Option<String>>,
    /// Name of the station playing, if any.
    pub playing: watch::Sender<Option<String>>,
}

impl Radio {
    pub fn new() -> Self {
        Self {
            child: Mutex::new(None),
            url: Mutex::new(None),
            playing: watch::Sender::new(None),
        }
    }

    /// The stream URL of the station playing, if any.
    pub fn playing_url(&self) -> Option<String> {
        self.url.lock().unwrap().clone()
    }

    /// Plays `station`, or stops if it's the one already playing.
    pub fn toggle(&self, http: &crate::net::Net, station: Option<&Station>) -> Result<()> {
        let mut c = self.child.lock().unwrap();
        let current = self.playing.borrow().clone();
        match c.take() {
            Some(Playing::Mpv(mut old)) => {
                let _ = old.start_kill();
            }
            Some(Playing::Native(p)) => p.stop(),
            None => {}
        }
        self.playing.send_replace(None);
        *self.url.lock().unwrap() = None;
        let Some(st) = station else { return Ok(()) };
        if current.as_deref() == Some(&st.name) {
            return Ok(()); // second tap stops
        }
        if !(st.url.starts_with("http://") || st.url.starts_with("https://")) {
            anyhow::bail!("station URL must be http(s)");
        }
        let child = if cfg!(windows) && !on_path("mpv") {
            Playing::Native(crate::radio_native::play(http, &st.url)?)
        } else {
            Playing::Mpv(
                Command::new("mpv")
                    .args(["--no-video", "--really-quiet", "--no-terminal", "--force-media-title", &st.name, &st.url])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .context("starting mpv (install it to play radio)")?,
            )
        };
        info!(station = %st.name, "radio playing");
        *c = Some(child);
        *self.url.lock().unwrap() = Some(st.url.clone());
        self.playing.send_replace(Some(st.name.clone()));
        Ok(())
    }

    /// Notices when the player exits on its own (stream ended, network
    /// error). Returns the station's name when it stopped with an error.
    pub fn reap(&self) -> Option<String> {
        let mut c = self.child.lock().unwrap();
        let ok = match c.as_mut()? {
            Playing::Mpv(ch) => ch.try_wait().ok().flatten()?.success(),
            Playing::Native(p) => p.ended()?,
        };
        *c = None;
        *self.url.lock().unwrap() = None;
        let name = self.playing.send_replace(None);
        (!ok).then_some(name).flatten()
    }
}

/// Is `exe` on the PATH?
fn on_path(exe: &str) -> bool {
    let names: Vec<String> = if cfg!(windows) { vec![format!("{exe}.exe")] } else { vec![exe.to_string()] };
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| names.iter().any(|n| d.join(n).is_file())))
}

/// radio-browser.info search (free, no key): (name, stream url, country, tags).
pub async fn search(http: &crate::net::Net, q: &str) -> Result<Vec<serde_json::Value>> {
    let v: Vec<serde_json::Value> = http
        .get("https://all.api.radio-browser.info/json/stations/search")
        .header("User-Agent", "Mira/0.1")
        .query(&[
            ("name", q),
            ("limit", "20"),
            ("hidebroken", "true"),
            ("order", "clickcount"),
            ("reverse", "true"),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(v.into_iter()
        .map(|s| {
            serde_json::json!({
                "name": s["name"].as_str().unwrap_or_default().trim(),
                "url": s["url_resolved"].as_str().or(s["url"].as_str()).unwrap_or_default(),
                "country": s["countrycode"],
                "tags": s["tags"],
                "bitrate": s["bitrate"],
            })
        })
        .collect())
}
