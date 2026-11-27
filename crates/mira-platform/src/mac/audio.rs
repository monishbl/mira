//! Output/input volume and mute via AppleScript (polled every 2 s). No
//! per-app volume on macOS without a virtual audio driver.

use super::osascript;
use crate::{PlatformError, Result};
use mira_proto::{AudioState, AudioStream};
use std::time::Duration;
use tokio::sync::watch;

pub struct AppleScriptAudio {
    state: watch::Receiver<AudioState>,
    tx: watch::Sender<AudioState>,
}

async fn read() -> Result<AudioState> {
    let s = osascript("get volume settings").await?;
    // "output volume:50, input volume:75, alert volume:100, output muted:false"
    let field = |k: &str| {
        s.split(", ")
            .find_map(|p| p.strip_prefix(k))
            .unwrap_or("")
            .to_string()
    };
    let num = |k: &str| field(k).parse::<f32>().unwrap_or(0.0) / 100.0;
    let out_mute = field("output muted:") == "true";
    let input = num("input volume:");
    Ok(AudioState {
        outputs: vec![AudioStream {
            id: "out:default".into(),
            label: "Output".into(),
            volume: num("output volume:"),
            mute: out_mute,
            is_default: true,
        }],
        inputs: vec![AudioStream {
            id: "in:default".into(),
            label: "Microphone".into(),
            volume: input,
            mute: input == 0.0,
            is_default: true,
        }],
        apps: vec![],
    })
}

impl AppleScriptAudio {
    pub async fn start() -> Result<Self> {
        let (tx, rx) = watch::channel(read().await?);
        let t2 = tx.clone();
        tokio::spawn(async move {
            while !t2.is_closed() {
                tokio::time::sleep(Duration::from_secs(2)).await;
                if let Ok(st) = read().await {
                    t2.send_if_modified(|c| {
                        let changed = *c != st;
                        *c = st;
                        changed
                    });
                }
            }
        });
        Ok(Self { state: rx, tx })
    }

    pub fn state(&self) -> watch::Receiver<AudioState> {
        self.state.clone()
    }

    async fn refresh(&self) {
        if let Ok(st) = read().await {
            self.tx.send_replace(st);
        }
    }

    pub async fn set_volume(&self, target: &str, volume: f32) -> Result<()> {
        let pct = (volume.min(1.0) * 100.0).round() as i32;
        let script = match target {
            "out:default" => format!("set volume output volume {pct}"),
            "in:default" => format!("set volume input volume {pct}"),
            t => {
                return Err(PlatformError::Other(format!(
                    "{t}: only the default devices are supported on macOS"
                )));
            }
        };
        osascript(&script).await?;
        self.refresh().await;
        Ok(())
    }

    pub async fn set_mute(&self, target: &str, mute: Option<bool>) -> Result<()> {
        let cur = crate::audio::find(&self.state.borrow(), target)
            .map(|s| s.mute)
            .unwrap_or(false);
        let m = mute.unwrap_or(!cur);
        let script = match target {
            "out:default" => format!("set volume output muted {m}"),
            // No input mute on macOS: drop the level to 0 (and back to 75).
            "in:default" => format!("set volume input volume {}", if m { 0 } else { 75 }),
            t => {
                return Err(PlatformError::Other(format!(
                    "{t}: only the default devices are supported on macOS"
                )));
            }
        };
        osascript(&script).await?;
        self.refresh().await;
        Ok(())
    }
}
