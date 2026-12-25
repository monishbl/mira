//! What the Now Playing card can't do for a film in mpv or VLC: subtitles,
//! audio track, speed, skipping back and forward. mpv answers on its own
//! socket, VLC on its web interface; both only on this PC.

use super::{feed, row};
use crate::hub::Hub;
use anyhow::{Context, Result, anyhow, bail};
use mira_proto::Feed;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct PlayerCfg {
    /// The same as `input-ipc-server` in mpv.conf ("" = not mpv).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mpv: String,
    /// VLC's web password ("" = not VLC).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub vlc: String,
    /// VLC's address, when it isn't the usual one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub vlc_url: String,
}

#[derive(Debug, PartialEq, Clone)]
struct Track {
    id: i64,
    name: String,
    on: bool,
}

#[derive(Debug, PartialEq, Default)]
struct Film {
    title: String,
    paused: bool,
    at: u64,
    len: u64,
    speed: f64,
    audio: Vec<Track>,
    subs: Vec<Track>,
}

const SPEEDS: [f64; 6] = [1.0, 1.25, 1.5, 2.0, 0.5, 0.75];

/// The next speed after this one (VLC rounds: 1.5 is 1.5015).
fn faster(now: f64) -> f64 {
    SPEEDS.iter().position(|s| (s - now).abs() < 0.03).map_or(1.0, |i| SPEEDS[(i + 1) % SPEEDS.len()])
}

fn clock(s: u64) -> String {
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

// ---- mpv --------------------------------------------------------------------------

trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

async fn mpv_open(path: &str) -> Result<Box<dyn Io>> {
    #[cfg(unix)]
    {
        let path = match (path.strip_prefix("~/"), directories::BaseDirs::new()) {
            (Some(p), Some(d)) => d.home_dir().join(p),
            _ => path.into(),
        };
        Ok(Box::new(tokio::net::UnixStream::connect(path).await?))
    }
    #[cfg(windows)]
    {
        let p = if path.starts_with(r"\\") { path.to_string() } else { format!(r"\\.\pipe\{path}") };
        Ok(Box::new(tokio::net::windows::named_pipe::ClientOptions::new().open(p)?))
    }
}

/// Sends these commands; the answers, in order (None: mpv said no).
async fn mpv(path: &str, cmds: &[Value]) -> Result<Vec<Option<Value>>> {
    let talk = async {
        let mut io = BufReader::new(mpv_open(path).await?);
        let ask: String = cmds.iter().enumerate().map(|(n, c)| format!("{}\n", json!({ "command": c, "request_id": n + 1 }))).collect();
        io.write_all(ask.as_bytes()).await?;
        let mut out = vec![None; cmds.len()];
        let (mut left, mut line) = (cmds.len(), String::new());
        while left > 0 {
            line.clear();
            if io.read_line(&mut line).await? == 0 {
                bail!("mpv closed");
            }
            // Its events come in between, without a number.
            let v: Value = serde_json::from_str(&line).unwrap_or_default();
            if let Some(slot) = v["request_id"].as_u64().and_then(|n| out.get_mut((n as usize).checked_sub(1)?)) {
                left -= 1;
                if v["error"] == "success" {
                    *slot = Some(v["data"].clone());
                }
            }
        }
        Ok(out)
    };
    tokio::time::timeout(Duration::from_secs(2), talk).await?
}

fn mpv_film(v: &[Option<Value>]) -> Option<Film> {
    let get = |n: usize| v.get(n).cloned().flatten().unwrap_or_default();
    let tracks = |kind: &str| {
        let all = get(5);
        let of = all.as_array().into_iter().flatten().filter(|t| t["type"] == kind);
        of.filter_map(|t| {
            let id = t["id"].as_i64()?;
            let name = t["title"].as_str().or(t["lang"].as_str()).map_or_else(|| format!("Track {id}"), String::from);
            Some(Track { id, name, on: t["selected"] == true })
        })
        .collect()
    };
    // Open without a film.
    let title = get(0).as_str()?.to_string();
    Some(Film { title, paused: get(1) == true, at: get(2).as_f64().unwrap_or(0.0).max(0.0) as u64, len: get(3).as_f64().unwrap_or(0.0) as u64, speed: get(4).as_f64().unwrap_or(1.0), audio: tracks("audio"), subs: tracks("sub") })
}

// ---- VLC --------------------------------------------------------------------------

async fn vlc(hub: &Hub, c: &PlayerCfg, cmd: &str) -> Result<Value> {
    let base = if c.vlc_url.is_empty() { "http://127.0.0.1:8080" } else { c.vlc_url.trim_end_matches('/') };
    let r = hub.http.get(format!("{base}/requests/status.json{cmd}")).basic_auth("", Some(&c.vlc)).timeout(Duration::from_secs(2)).send().await?;
    if r.status() == reqwest::StatusCode::UNAUTHORIZED {
        bail!("VLC: wrong password");
    }
    Ok(r.error_for_status()?.json().await?)
}

fn vlc_film(v: &Value) -> Option<Film> {
    if v["state"] == "stopped" {
        return None;
    }
    let cat = v["information"]["category"].as_object()?;
    let tracks = |kind: &str| {
        let mut t: Vec<Track> = cat
            .iter()
            .filter(|(_, s)| s["Type"] == kind)
            .filter_map(|(k, s)| {
                let id = k.strip_prefix("Stream ")?.parse().ok()?;
                let name = s["Description"].as_str().or(s["Language"].as_str()).map_or_else(|| format!("Track {id}"), String::from);
                // Only the one being played is decoded. (For subtitles VLC doesn't say.)
                Some(Track { id, name, on: s["Decoded_format"].is_string() })
            })
            .collect();
        t.sort_by_key(|t| t.id);
        t
    };
    let meta = &cat.get("meta")?;
    let title = meta["title"].as_str().or(meta["filename"].as_str()).unwrap_or("VLC").to_string();
    Some(Film { title, paused: v["state"] == "paused", at: v["time"].as_u64().unwrap_or(0), len: v["length"].as_u64().unwrap_or(0), speed: v["rate"].as_f64().unwrap_or(1.0), audio: tracks("Audio"), subs: tracks("Subtitle") })
}

// ---- the list ----------------------------------------------------------------------

fn show(f: &Film, app: &str) -> Feed {
    let tap = |what: String| Some(format!("{app}:{what}"));
    let mut rows = vec![
        row(&f.title, format!("{} of {}", clock(f.at), clock(f.len)), if f.paused { "paused" } else { "playing" }, if f.paused { "orange" } else { "green" }, tap("pause".into())),
        row("Back 10 seconds", "", "", "", tap("seek:-10".into())),
        row("Forward 30 seconds", "", "", "", tap("seek:30".into())),
        row("Speed", "", format!("{}×", (f.speed * 100.0).round() / 100.0), "", tap(format!("speed:{}", faster(f.speed)))),
        row("Full screen", "", "", "", tap("full".into())),
    ];
    let track = |t: &Track, what: &str, kind: &str| row(format!("{what}: {}", t.name), "", if t.on { "on" } else { "" }, if t.on { "blue" } else { "" }, tap(format!("{kind}:{}", t.id)));
    if f.audio.len() > 1 {
        rows.extend(f.audio.iter().map(|t| track(t, "Audio", "audio")));
    }
    if !f.subs.is_empty() {
        rows.extend(f.subs.iter().map(|t| track(t, "Subtitles", "sub")));
        rows.push(row("Subtitles off", "", "", "", tap("sub:-1".into())));
    }
    feed("Video player", if app == "mpv" { "mpv" } else { "VLC" }, rows)
}

pub async fn now(hub: Arc<Hub>) -> Result<Feed> {
    let c = super::cfg(&hub).player;
    if !c.mpv.is_empty() {
        let ask = ["media-title", "pause", "time-pos", "duration", "speed", "track-list"].map(|p| json!(["get_property", p]));
        if let Some(f) = mpv(&c.mpv, &ask).await.ok().and_then(|v| mpv_film(&v)) {
            return Ok(show(&f, "mpv"));
        }
    }
    if !c.vlc.is_empty() {
        match vlc(&hub, &c, "").await {
            Ok(v) => {
                if let Some(f) = vlc_film(&v) {
                    return Ok(show(&f, "vlc"));
                }
            }
            Err(e) if e.is::<reqwest::Error>() => {}
            Err(e) => return Err(e),
        }
    }
    Ok(feed("Video player", "Nothing playing in mpv or VLC", vec![]))
}

fn mpv_command(what: &str, v: &str) -> Option<Value> {
    Some(match what {
        "pause" => json!(["cycle", "pause"]),
        "full" => json!(["cycle", "fullscreen"]),
        "seek" => json!(["seek", v.parse::<i64>().ok()?]),
        "speed" => json!(["set_property", "speed", v.parse::<f64>().ok()?]),
        "audio" => json!(["set_property", "aid", v.parse::<i64>().ok()?]),
        "sub" if v == "-1" => json!(["set_property", "sid", "no"]),
        "sub" => json!(["set_property", "sid", v.parse::<i64>().ok()?]),
        _ => return None,
    })
}

fn vlc_command(what: &str, v: &str) -> Option<String> {
    Some(match what {
        "pause" => "?command=pl_pause".into(),
        "full" => "?command=fullscreen".into(),
        // The + must arrive as one, not as a space.
        "seek" => format!("?command=seek&val={}", match v.parse::<i64>().ok()? { n if n < 0 => n.to_string(), n => format!("%2B{n}") }),
        "speed" => format!("?command=rate&val={}", v.parse::<f64>().ok()?),
        "audio" => format!("?command=audio_track&val={}", v.parse::<i64>().ok()?),
        "sub" => format!("?command=subtitle_track&val={}", v.parse::<i64>().ok()?),
        _ => return None,
    })
}

pub async fn tap(hub: Arc<Hub>, tap: String) -> Result<()> {
    let c = super::cfg(&hub).player;
    let (app, rest) = tap.split_once(':').context("bad tap")?;
    let (what, v) = rest.split_once(':').unwrap_or((rest, ""));
    if app == "mpv" {
        let cmd = mpv_command(what, v).context("bad tap")?;
        mpv(&c.mpv, &[cmd]).await?.pop().flatten().ok_or_else(|| anyhow!("mpv couldn't do that"))?;
    } else {
        vlc(&hub, &c, &vlc_command(what, v).context("bad tap")?).await?;
        // It answers before it has done it.
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn films() {
        let v = [json!("Film"), json!(false), json!(3725.4), json!(7200.0), json!(1.0), json!([{"id": 1, "type": "video"}, {"id": 1, "type": "audio", "lang": "eng", "selected": true}, {"id": 2, "type": "audio", "lang": "hin"}, {"id": 1, "type": "sub", "title": "English CC"}])].map(Some);
        let f = show(&mpv_film(&v).unwrap(), "mpv");
        assert_eq!((f.items[0].sub.as_str(), f.items[3].tap.as_deref()), ("1:02:05 of 2:00:00", Some("mpv:speed:1.25")));
        assert_eq!(f.items[5..].iter().map(|i| i.title.as_str()).collect::<Vec<_>>(), ["Audio: eng", "Audio: hin", "Subtitles: English CC", "Subtitles off"]);
        assert!(mpv_film(&[None, None]).is_none());
        // As VLC 3.0.24 answers.
        let v = json!({"state": "playing", "time": 7, "length": 60, "rate": 1.5015, "information": {"category": {"Stream 0": {"Type": "Video"}, "Stream 1": {"Type": "Audio", "Language": "English", "Decoded_format": "f32l"}, "Stream 2": {"Type": "Audio", "Language": "Hindi"}, "Stream 3": {"Type": "Subtitle"}, "meta": {"filename": "t.mkv"}}}});
        let f = vlc_film(&v).unwrap();
        assert_eq!((f.title.as_str(), f.audio[0].on, f.audio[1].on, f.subs[0].name.as_str(), faster(f.speed)), ("t.mkv", true, false, "Track 3", 2.0));
        assert!(vlc_film(&json!({"state": "stopped"})).is_none());
    }

    #[test]
    fn commands_carry_numbers_only() {
        assert_eq!(vlc_command("seek", "30").unwrap(), "?command=seek&val=%2B30");
        assert_eq!(vlc_command("seek", "-10").unwrap(), "?command=seek&val=-10");
        assert!(vlc_command("audio", "1&command=in_play").is_none() && mpv_command("speed", "x").is_none() && mpv_command("run", "sh").is_none());
        assert_eq!(mpv_command("sub", "-1").unwrap(), json!(["set_property", "sid", "no"]));
    }
}
