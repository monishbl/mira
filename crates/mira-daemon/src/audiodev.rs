//! The PC's speakers and microphones as a phone widget (feed
//! `audio:devices`), and switching between them.
//!
//! The feed lists the real outputs and inputs with friendly names and a
//! kind (headset, speakers, HDMI, Bluetooth, USB, webcam, phone…) the phone
//! picks an icon by. Mira's own virtual devices (the soundboard mix and
//! mic, the phone mic's input side, latency tests) and monitors are left
//! out; the phone mic itself ("Mira Phone Mic", while the phone streams
//! it) is listed as "Phone mic", since it is a real choice.
//!
//! Switching makes the device the default AND moves what plays (or
//! records) on the old default over: PipeWire moves streams that follow the
//! default by itself; the rest (pinned to a device) are moved after a short
//! settle, so nothing stays behind on the old one. Streams on other devices
//! (an app routed elsewhere on purpose) and Mira's own stay where they are.
//!
//! Feed items: `title` the friendly name, `sub` the device's own
//! description when different, `trailing` `dir=out|in;kind=<kind>;default=1`,
//! `tap` `out:<name>` / `in:<name>`. Taps `next:out` / `next:in` cycle.
//!
//! Bluetooth headsets: picking one's microphone switches the headset from
//! music quality (A2DP) to call quality (HFP/HSP) for everything it plays,
//! which is how Bluetooth works. Mira doesn't switch profiles itself; it
//! says so on the device (`sub`), and on an output already in call mode.
//!
//! Without PipeWire / PulseAudio (plain ALSA) the list comes from the
//! mixer state and switching says it can't.

use crate::hub::Hub;
use anyhow::{Result, anyhow, bail};
use mira_proto::{Feed, FeedItem, TileKind};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

pub const FEED: &str = "audio:devices";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Headset,
    Headphones,
    Speakers,
    Hdmi,
    Bluetooth,
    Usb,
    Mic,
    Webcam,
    Phone,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Headset => "headset",
            Kind::Headphones => "headphones",
            Kind::Speakers => "speakers",
            Kind::Hdmi => "hdmi",
            Kind::Bluetooth => "bluetooth",
            Kind::Usb => "usb",
            Kind::Mic => "mic",
            Kind::Webcam => "webcam",
            Kind::Phone => "phone",
        }
    }
}

/// One output or input as shown on the phone.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub out: bool,
    /// The system's name for it (`out:`/`in:` ids without the prefix).
    pub name: String,
    /// Friendly name.
    pub label: String,
    /// The system's own description.
    pub desc: String,
    pub kind: Kind,
    pub is_default: bool,
    /// PulseAudio object index (streams say which device by it); 0 where
    /// there's no such thing.
    pub index: u32,
    /// Something to know about it (a Bluetooth headset's call mode).
    pub note: String,
}

/// A Bluetooth device's profile from its properties or name: "music"
/// (A2DP) or "call" (HFP / HSP). None for anything else.
pub fn bt_mode(props: &Value, name: &str) -> Option<&'static str> {
    let s = |k: &str| props[k].as_str().unwrap_or_default().to_ascii_lowercase();
    // PipeWire: api.bluez5.profile; PulseAudio: bluetooth.protocol, and
    // the profile is in the name ("bluez_sink.XX.a2dp_sink").
    let prof = [s("api.bluez5.profile"), s("bluetooth.protocol"), s("device.profile.name"), name.to_ascii_lowercase()].into_iter().find(|p| !p.is_empty())?;
    if prof.contains("a2dp") {
        Some("music")
    } else if ["headset", "head_unit", "head-unit", "hfp", "hsp", "handsfree", "hands-free"].iter().any(|k| prof.contains(k)) {
        Some("call")
    } else {
        None
    }
}

/// The note for a Bluetooth device, if any.
pub fn bt_note(out: bool, mode: Option<&str>) -> String {
    match (out, mode) {
        (true, Some("call")) => "In call quality: its microphone is on".into(),
        (false, _) => "Using this mic switches the headset to call quality".into(),
        _ => String::new(),
    }
}

impl Device {
    pub fn id(&self) -> String {
        format!("{}:{}", if self.out { "out" } else { "in" }, self.name)
    }
}

/// What the system says about a device, for [`classify`].
#[derive(Default, Clone, Debug)]
pub struct Facts<'a> {
    pub out: bool,
    pub name: &'a str,
    pub desc: &'a str,
    /// PulseAudio `device.form_factor` (headset, headphone, speaker, webcam…).
    pub form_factor: &'a str,
    /// `device.bus` (usb, bluetooth, pci…).
    pub bus: &'a str,
    pub icon: &'a str,
    /// `device.class` ("monitor" for monitors).
    pub class: &'a str,
    /// The active port (analog-output-headphones…).
    pub port: &'a str,
}

/// Mira's phone mic (see `media.rs`).
const PHONE_MIC: &str = crate::media::MIC_NODE;

/// Should this device be left out of the list?
pub fn hidden(f: &Facts) -> bool {
    if f.name == PHONE_MIC {
        return false;
    }
    f.name.starts_with("mira_")
        || f.name.ends_with(".monitor")
        || f.class == "monitor"
        || f.desc.starts_with("Monitor of ")
        || f.desc == crate::sound::SB_MIC_LABEL
}

/// The device's kind and a friendly name for it.
pub fn classify(f: &Facts) -> (Kind, String) {
    if f.name == PHONE_MIC {
        return (Kind::Phone, "Phone mic".into());
    }
    let all = format!("{} {} {}", f.name, f.desc, f.icon).to_lowercase();
    let port = f.port.to_lowercase();
    let ff = f.form_factor.to_lowercase();
    let has = |w: &str| all.contains(w);
    let bt = f.bus == "bluetooth" || f.name.starts_with("bluez_") || has("bluetooth");
    let usb = f.bus == "usb" || f.name.contains(".usb-") || has(" usb");
    let hdmi = f.out && (has("hdmi") || has("displayport") || port.contains("hdmi"));
    let webcam = !f.out
        && (ff == "webcam" || ["webcam", "camera", "c920", "c922", "c930", "brio", "kiyo"].iter().any(|w| has(w)));
    let headset = matches!(ff.as_str(), "headset" | "hands-free" | "handset")
        || has("headset")
        || port.contains("headset");
    let headphones = ff == "headphone" || port.contains("headphone") || has("headphone");
    let speaker = ff == "speaker" || port.contains("speaker");
    let kind = if f.out {
        if hdmi {
            Kind::Hdmi
        } else if bt {
            Kind::Bluetooth
        } else if headset {
            Kind::Headset
        } else if headphones {
            Kind::Headphones
        } else if usb && !speaker {
            Kind::Usb
        } else {
            Kind::Speakers
        }
    } else if webcam {
        Kind::Webcam
    } else if bt {
        Kind::Bluetooth
    } else if headset {
        Kind::Headset
    } else if usb {
        Kind::Usb
    } else {
        Kind::Mic
    };
    (kind, friendly(f, kind, bt || usb))
}

fn friendly(f: &Facts, kind: Kind, external: bool) -> String {
    let port = f.port.to_lowercase();
    if kind == Kind::Hdmi {
        // "… Digital Stereo (HDMI 3)" → "HDMI 3"
        let lower = f.desc.to_lowercase();
        for tag in ["hdmi", "displayport", "dp"] {
            if let Some(i) = lower.rfind(&format!("({tag} "))
                && let Some(j) = lower[i..].find(')')
                && let Some(s) = f.desc.get(i + 1..i + j)
            {
                return s.to_string();
            }
        }
        return "HDMI / DisplayPort".into();
    }
    // Built-in sound: name it by what's plugged in, not by the chip.
    let built_in = !external
        && (f.name.starts_with("alsa_") && (f.name.contains(".pci-") || f.name.contains("platform-"))
            || f.desc.to_lowercase().starts_with("built-in"));
    if built_in {
        return if f.out {
            if port.contains("headphone") {
                "Headphones"
            } else if port.contains("lineout") || port.contains("line-out") {
                "Line out"
            } else {
                "Speakers"
            }
        } else if port.contains("headset") {
            "Headset mic"
        } else if port.contains("internal") {
            "Built-in mic"
        } else if port.contains("linein") || port.contains("line-in") {
            "Line in"
        } else {
            "Microphone"
        }
        .into();
    }
    let clean = tidy(f.desc);
    if clean.is_empty() { f.name.to_string() } else { clean }
}

/// "Blue Yeti Analog Stereo" → "Blue Yeti".
pub fn tidy(desc: &str) -> String {
    let mut s = desc.trim().to_string();
    // A trailing "(…)" that only names a profile.
    for tail in [" (IEC958)", " (S/PDIF)"] {
        if let Some(x) = s.strip_suffix(tail) {
            s = x.to_string();
        }
    }
    loop {
        let before = s.len();
        for tail in [
            " Analog Stereo", " Digital Stereo", " Analog Mono", " Mono", " Stereo", " Multichannel", " Analog Surround 5.1",
            " Analog Surround 7.1", " Analog Surround 4.0", " Pro", " Analog", " Digital", " Audio",
        ] {
            if let Some(x) = s.strip_suffix(tail)
                && !x.trim().is_empty()
            {
                s = x.trim_end().to_string();
            }
        }
        if s.len() == before {
            break;
        }
    }
    s
}

/// Devices from `pactl -f json`-shaped sinks/sources and the defaults.
pub fn from_pulse(sinks: &[Value], sources: &[Value], def_sink: &str, def_source: &str) -> Vec<Device> {
    let mut v = Vec::new();
    for (out, list, def) in [(true, sinks, def_sink), (false, sources, def_source)] {
        for d in list {
            let p = &d["properties"];
            let s = |k: &str| p[k].as_str().unwrap_or_default();
            let name = d["name"].as_str().unwrap_or_default();
            let desc = d["description"].as_str().unwrap_or(name);
            let f = Facts {
                out,
                name,
                desc,
                form_factor: s("device.form_factor"),
                bus: s("device.bus"),
                icon: s("device.icon_name"),
                class: s("device.class"),
                port: d["active_port"].as_str().unwrap_or_default(),
            };
            if name.is_empty() || hidden(&f) {
                continue;
            }
            let (kind, label) = classify(&f);
            let note = if kind == Kind::Bluetooth { bt_note(out, bt_mode(p, name)) } else { String::new() };
            v.push(Device {
                out,
                name: name.into(),
                label,
                desc: desc.into(),
                kind,
                is_default: name == def,
                index: d["index"].as_u64().unwrap_or(0) as u32,
                note,
            });
        }
    }
    disambiguate(&mut v);
    v
}

/// Devices from the mixer state alone (Windows, macOS): names from labels.
pub fn from_state(st: &mira_proto::AudioState) -> Vec<Device> {
    let mut v = Vec::new();
    for (out, list) in [(true, &st.outputs), (false, &st.inputs)] {
        for d in list {
            let name = d.id.split_once(':').map_or(d.id.as_str(), |(_, n)| n);
            let f = Facts { out, name, desc: &d.label, ..Default::default() };
            if hidden(&f) {
                continue;
            }
            let (kind, _) = classify(&f);
            v.push(Device {
                out,
                name: name.into(),
                label: d.label.clone(),
                desc: d.label.clone(),
                kind,
                is_default: d.is_default,
                index: 0,
                note: String::new(),
            });
        }
    }
    v
}

/// Two "Speakers"? Add their own descriptions; still alike: number them.
fn disambiguate(v: &mut [Device]) {
    let key = |v: &[Device]| v.iter().map(|d| (d.out, d.label.clone())).collect::<Vec<_>>();
    let k = key(v);
    for (i, d) in v.iter_mut().enumerate() {
        let t = tidy(&d.desc);
        if k.iter().filter(|x| **x == k[i]).count() > 1 && !t.is_empty() && t != d.label {
            d.label = format!("{} · {t}", d.label);
        }
    }
    let k = key(v);
    for (i, d) in v.iter_mut().enumerate() {
        let before = k[..i].iter().filter(|x| **x == k[i]).count();
        if before > 0 {
            d.label = format!("{} {}", d.label, before + 1);
        }
    }
}

pub fn feed(devices: &[Device]) -> Feed {
    Feed {
        title: "Audio devices".into(),
        status: String::new(),
        items: devices
            .iter()
            .map(|d| FeedItem {
                title: d.label.clone(),
                sub: if !d.note.is_empty() {
                    d.note.clone()
                } else if tidy(&d.desc) != d.label && !d.label.contains(" · ") {
                    d.desc.clone()
                } else {
                    String::new()
                },
                trailing: format!(
                    "dir={};kind={}{}",
                    if d.out { "out" } else { "in" },
                    d.kind.as_str(),
                    if d.is_default { ";default=1" } else { "" }
                ),
                accent: if d.is_default { "blue".into() } else { String::new() },
                tap: Some(d.id()),
                image: None,
            })
            .collect(),
    }
}

// ---- switching ------------------------------------------------------------------------

/// A playing (or recording) stream.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub index: u32,
    /// The device's index it's on.
    pub device: u32,
    /// Mira's own (soundboard clips, loopbacks, the phone mic): never moved.
    pub own: bool,
}

/// Is this stream (a `pactl -f json` sink input / source output) Mira's
/// own or a loopback?
pub fn own_stream(v: &Value) -> bool {
    let p = &v["properties"];
    let s = |k: &str| p[k].as_str().unwrap_or_default().to_lowercase();
    let app = s("application.name");
    app == "mira soundboard"
        || app == "mira"
        || app.contains("loopback")
        || s("node.name").starts_with("mira_")
        || s("media.name").contains("loopback")
        || s("node.name").contains("loopback")
}

pub fn streams_from_pulse(list: &[Value], out: bool) -> Vec<Stream> {
    let key = if out { "sink" } else { "source" };
    list.iter()
        .filter_map(|v| {
            Some(Stream {
                index: v["index"].as_u64()? as u32,
                device: v[key].as_u64()? as u32,
                own: own_stream(v),
            })
        })
        .collect()
}

/// Which streams follow a switch away from device `old`: the ones still on
/// it, except Mira's own.
pub fn to_move(streams: &[Stream], old: u32) -> Vec<u32> {
    streams.iter().filter(|s| s.device == old && !s.own).map(|s| s.index).collect()
}

/// What switching needs from the system (a fake in the tests).
#[allow(async_fn_in_trait)]
pub trait Backend {
    async fn devices(&self) -> Result<Vec<Device>>;
    async fn set_default(&self, dev: &Device) -> Result<()>;
    /// Streams on outputs (`out`) or inputs; empty where they can't be
    /// listed or moved (the system moves them itself there).
    async fn streams(&self, out: bool) -> Result<Vec<Stream>>;
    async fn move_stream(&self, out: bool, index: u32, to: &str) -> Result<()>;
    /// How long PipeWire gets to move the streams that follow the default.
    fn settle(&self) -> Duration;
}

#[derive(Debug, PartialEq)]
pub struct Switched {
    pub label: String,
    pub moved: usize,
    /// Already the default: nothing done.
    pub unchanged: bool,
}

/// Finds `target` among `devices`: `out:<name>` / `in:<name>` exactly, else
/// a case-insensitive part of its name, description or kind
/// (`out:headset`, `in:yeti`), or `out:next` / `in:next` (the one after
/// the default, round).
pub fn resolve<'a>(devices: &'a [Device], target: &str) -> Result<&'a Device> {
    let (out, want) = match target.trim().split_once(':') {
        Some(("out", w)) => (true, w.trim()),
        Some(("in", w)) => (false, w.trim()),
        Some(("next", "out")) => (true, "next"),
        Some(("next", "in")) => (false, "next"),
        _ => bail!("not an audio device: `{target}` (use out:<name> or in:<name>)"),
    };
    let list: Vec<&Device> = devices.iter().filter(|d| d.out == out).collect();
    let what = if out { "output" } else { "input" };
    if list.is_empty() {
        bail!("no audio {what}s on this PC");
    }
    if want == "next" {
        let cur = list.iter().position(|d| d.is_default);
        return Ok(list[cur.map_or(0, |i| (i + 1) % list.len())]);
    }
    if let Some(d) = list.iter().find(|d| d.name == want) {
        return Ok(d);
    }
    let w = want.to_lowercase();
    // Exact label, then kind ("phone" isn't "Microphone"), then any part.
    list.iter()
        .find(|d| d.label.to_lowercase() == w)
        .or_else(|| list.iter().find(|d| d.kind.as_str() == w))
        .or_else(|| {
            list.iter().find(|d| {
                !w.is_empty()
                    && (d.label.to_lowercase().contains(&w)
                        || d.desc.to_lowercase().contains(&w)
                        || d.name.to_lowercase().contains(&w))
            })
        })
        .copied()
        .ok_or_else(|| anyhow!("no audio {what} like `{want}`"))
}

/// Makes `target` the default and moves what plays / records on the old
/// default over to it.
pub async fn switch<B: Backend>(b: &B, target: &str) -> Result<Switched> {
    let devices = b.devices().await?;
    let new = resolve(&devices, target)?.clone();
    let old = devices.iter().find(|d| d.out == new.out && d.is_default).cloned();
    if old.as_ref().is_some_and(|o| o.name == new.name) {
        return Ok(Switched { label: new.label, moved: 0, unchanged: true });
    }
    b.set_default(&new).await?;
    let mut moved = 0;
    if let Some(old) = old {
        let settle = b.settle();
        if !settle.is_zero() {
            tokio::time::sleep(settle).await;
        }
        let streams = b.streams(new.out).await.unwrap_or_default();
        for idx in to_move(&streams, old.index) {
            match b.move_stream(new.out, idx, &new.name).await {
                Ok(()) => moved += 1,
                // Some streams refuse to move (dont-move flag); leave them.
                Err(e) => tracing::debug!(idx, "stream not moved: {e:#}"),
            }
        }
    }
    tracing::info!(device = %new.name, moved, "audio device switched");
    Ok(Switched { label: new.label, moved, unchanged: false })
}

/// The real system, through the hub's audio.
pub struct Real<'a>(pub &'a Hub);

impl Backend for Real<'_> {
    async fn devices(&self) -> Result<Vec<Device>> {
        if self.0.audio.is_none() {
            bail!("no audio control on this PC");
        }
        // PipeWire / PulseAudio: their own descriptions and properties.
        // Plain ALSA (and other systems): the mixer state.
        if cfg!(target_os = "linux") && self.0.audio.as_ref().is_some_and(|a| a.has_pulse()) {
            use mira_platform::audio::pulse;
            let e = |e: mira_platform::PlatformError| anyhow!("{e}");
            let sinks = pulse::sinks().await.map_err(e)?;
            let sources = pulse::sources().await.map_err(e)?;
            let (ds, dsrc) = pulse::defaults().await.map_err(e)?;
            return Ok(from_pulse(&sinks, &sources, &ds, &dsrc));
        }
        Ok(from_state(&self.0.audio_state()))
    }

    async fn set_default(&self, dev: &Device) -> Result<()> {
        let a = self.0.audio.as_ref().ok_or_else(|| anyhow!("no audio control on this PC"))?;
        a.set_default(&dev.id()).await.map_err(|e| anyhow!("Couldn't switch to {}: {e}", dev.label))
    }

    async fn streams(&self, out: bool) -> Result<Vec<Stream>> {
        use mira_platform::audio::pulse;
        let list = if out { pulse::sink_inputs().await } else { pulse::source_outputs().await };
        Ok(streams_from_pulse(&list.map_err(|e| anyhow!("{e}"))?, out))
    }

    async fn move_stream(&self, out: bool, index: u32, to: &str) -> Result<()> {
        use mira_platform::audio::pulse;
        let r = if out { pulse::move_stream(index, to).await } else { pulse::move_recording(index, to).await };
        r.map_err(|e| anyhow!("{e}"))
    }

    fn settle(&self) -> Duration {
        Duration::from_millis(300)
    }
}

/// Switches, for taps and the `audio_device` action. Errors read well in a
/// toast.
pub async fn switch_to(hub: &Hub, target: &str) -> Result<Switched> {
    switch(&Real(hub), target).await
}

/// Is the device list on show anywhere (a tile, or inside a Smart Stack)?
fn placed(cfg: &crate::config::Config) -> bool {
    fn is(k: &TileKind) -> bool {
        match k {
            TileKind::Feed { feed } => feed == FEED,
            TileKind::Stack { items } => items.iter().any(is),
            _ => false,
        }
    }
    cfg.tiles().any(|t| is(&t.kind))
}

/// Keeps the feed fresh while a device widget is placed, and takes its taps.
pub fn spawn(hub: Arc<Hub>) {
    let h = hub.clone();
    hub.on_feed_tap(
        FEED,
        Arc::new(move |tap: String| {
            let hub = h.clone();
            // In the background: moving streams waits a moment for PipeWire,
            // and the phone's other messages shouldn't.
            tokio::spawn(async move {
                if let Err(e) = switch_to(&hub, &tap).await {
                    hub.toast(format!("{e:#}"));
                }
            });
            Box::pin(async { Ok(()) })
        }),
    );
    let Some(mut audio_rx) = hub.audio.as_ref().map(|a| a.state()) else { return };
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        loop {
            if !placed(&cfg_rx.borrow_and_update()) {
                if cfg_rx.changed().await.is_err() {
                    return;
                }
                continue;
            }
            audio_rx.borrow_and_update();
            match Real(&hub).devices().await {
                Ok(d) => hub.set_feed(FEED, feed(&d)),
                Err(e) => hub.set_feed(FEED, Feed { title: "Audio devices".into(), status: format!("{e:#}"), items: vec![] }),
            }
            tokio::select! {
                r = cfg_rx.changed() => if r.is_err() { return },
                r = audio_rx.changed() => {
                    if r.is_err() { return }
                    // One change comes as a burst (a slider drag, a device
                    // appearing): let it land.
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    fn f<'a>(out: bool, name: &'a str, desc: &'a str) -> Facts<'a> {
        Facts { out, name, desc, ..Default::default() }
    }

    #[test]
    fn kinds_and_names() {
        let c = |x: Facts| classify(&x);
        assert_eq!(
            c(Facts { port: "analog-output-headphones", ..f(true, "alsa_output.pci-0000_00_1f.3.analog-stereo", "Built-in Audio Analog Stereo") }),
            (Kind::Headphones, "Headphones".into())
        );
        assert_eq!(
            c(Facts { port: "analog-output-speaker", ..f(true, "alsa_output.pci-0000_00_1f.3.analog-stereo", "Built-in Audio Analog Stereo") }),
            (Kind::Speakers, "Speakers".into())
        );
        assert_eq!(
            c(f(true, "alsa_output.pci-0000_0b_00.1.hdmi-stereo-extra2", "Navi 21/23 HDMI/DP Audio Controller Digital Stereo (HDMI 3)")),
            (Kind::Hdmi, "HDMI 3".into())
        );
        assert_eq!(
            c(Facts { bus: "bluetooth", form_factor: "headset", ..f(true, "bluez_output.AC_80_0A_11_22_33.1", "WH-1000XM4") }),
            (Kind::Bluetooth, "WH-1000XM4".into())
        );
        assert_eq!(
            c(Facts { bus: "usb", ..f(false, "alsa_input.usb-Blue_Microphones_Yeti_Stereo_Microphone_REV8-00.analog-stereo", "Yeti Stereo Microphone Analog Stereo") }),
            (Kind::Usb, "Yeti Stereo Microphone".into())
        );
        assert_eq!(
            c(Facts { bus: "usb", ..f(false, "alsa_input.usb-046d_HD_Pro_Webcam_C920_ABC-02.analog-stereo", "HD Pro Webcam C920 Analog Stereo") }),
            (Kind::Webcam, "HD Pro Webcam C920".into())
        );
        assert_eq!(
            c(Facts { bus: "usb", form_factor: "headset", ..f(true, "alsa_output.usb-SteelSeries_Arctis_7-00.analog-stereo", "Arctis 7 Analog Stereo") }),
            (Kind::Headset, "Arctis 7".into())
        );
        assert_eq!(
            c(Facts { port: "analog-input-headset-mic", ..f(false, "alsa_input.pci-0000_00_1f.3.analog-stereo", "Built-in Audio Analog Stereo") }),
            (Kind::Headset, "Headset mic".into())
        );
        assert_eq!(c(f(false, "alsa_input.pci-0000_00_1f.3.analog-stereo", "Built-in Audio Analog Stereo")), (Kind::Mic, "Microphone".into()));
        assert_eq!(c(f(false, PHONE_MIC, "Mira Phone Mic")), (Kind::Phone, "Phone mic".into()));
        // Windows labels.
        assert_eq!(c(f(true, "{0.0.0}.{abc}", "Headphones (WH-1000XM4 Stereo)")).0, Kind::Headphones);
        assert_eq!(c(f(true, "{0.0.0}.{def}", "LG HDR 4K (NVIDIA High Definition Audio)")).0, Kind::Speakers);
        assert_eq!(c(f(true, "{0.0.0}.{x}", "DELL U2720Q (HDMI)")).0, Kind::Hdmi);
    }

    #[test]
    fn hides_mira_devices_and_monitors() {
        assert!(hidden(&f(true, "mira_soundboard", "Mira Soundboard (mix)")));
        assert!(hidden(&f(true, "mira_phone_mic_sink", "Mira Phone Mic (input)")));
        assert!(hidden(&f(false, "mira_soundboard_mic", "Mira Mic (soundboard)")));
        assert!(hidden(&f(false, "alsa_output.pci.analog-stereo.monitor", "Monitor of Built-in Audio")));
        assert!(hidden(&Facts { class: "monitor", ..f(false, "x", "y") }));
        assert!(!hidden(&f(false, PHONE_MIC, "Mira Phone Mic")));
        assert!(!hidden(&f(true, "alsa_output.pci.analog-stereo", "Built-in Audio Analog Stereo")));
    }

    #[test]
    fn tidies_descriptions() {
        assert_eq!(tidy("Blue Yeti Analog Stereo"), "Blue Yeti");
        assert_eq!(tidy("USB Audio Device Digital Stereo (IEC958)"), "USB Audio Device");
        assert_eq!(tidy("Analog Stereo"), "Analog");
        assert_eq!(tidy("WH-1000XM4"), "WH-1000XM4");
    }

    fn sink(index: u64, name: &str, desc: &str, props: Value) -> Value {
        json!({ "index": index, "name": name, "description": desc, "properties": props })
    }

    fn sample() -> Vec<Device> {
        let sinks = vec![
            sink(40, "alsa_output.pci-0000_00_1f.3.analog-stereo", "Built-in Audio Analog Stereo", json!({ "device.bus": "pci" })),
            sink(41, "bluez_output.AC_80.1", "WH-1000XM4", json!({ "device.bus": "bluetooth" })),
            sink(42, "mira_soundboard", "Mira Soundboard (mix)", json!({})),
            sink(43, "alsa_output.pci-0000_0b_00.1.hdmi-stereo", "HDA Digital Stereo (HDMI 2)", json!({})),
        ];
        let sources = vec![
            sink(50, "alsa_input.pci-0000_00_1f.3.analog-stereo", "Built-in Audio Analog Stereo", json!({})),
            sink(51, "alsa_output.pci-0000_00_1f.3.analog-stereo.monitor", "Monitor of Built-in Audio", json!({ "device.class": "monitor" })),
            sink(52, "mira_soundboard_mic", "Mira Mic (soundboard)", json!({})),
            sink(53, "mira_phone_mic", "Mira Phone Mic", json!({})),
        ];
        from_pulse(&sinks, &sources, "alsa_output.pci-0000_00_1f.3.analog-stereo", "alsa_input.pci-0000_00_1f.3.analog-stereo")
    }

    #[test]
    fn lists_real_devices_and_the_phone_mic() {
        let d = sample();
        let names: Vec<(&str, bool)> = d.iter().map(|d| (d.label.as_str(), d.is_default)).collect();
        assert_eq!(names, [("Speakers", true), ("WH-1000XM4", false), ("HDMI 2", false), ("Microphone", true), ("Phone mic", false)]);
        let fd = feed(&d);
        assert_eq!(fd.items[0].tap.as_deref(), Some("out:alsa_output.pci-0000_00_1f.3.analog-stereo"));
        assert_eq!(fd.items[0].trailing, "dir=out;kind=speakers;default=1");
        assert_eq!(fd.items[0].sub, "Built-in Audio Analog Stereo");
        assert_eq!(fd.items[4].trailing, "dir=in;kind=phone");
        assert_eq!(fd.items[1].sub, "");
    }

    #[test]
    fn bluetooth_profiles_are_told_not_forced() {
        // PipeWire names the profile in a property.
        assert_eq!(bt_mode(&json!({ "api.bluez5.profile": "a2dp-sink" }), "bluez_output.AC_80.1"), Some("music"));
        assert_eq!(bt_mode(&json!({ "api.bluez5.profile": "headset-head-unit" }), "bluez_output.AC_80.1"), Some("call"));
        // PulseAudio: in the name.
        assert_eq!(bt_mode(&json!({}), "bluez_sink.AC_80.headset_head_unit"), Some("call"));
        assert_eq!(bt_mode(&json!({ "bluetooth.protocol": "a2dp_sink" }), "x"), Some("music"));
        let sinks = vec![sink(1, "bluez_output.AC_80.1", "WH-1000XM4", json!({ "device.bus": "bluetooth", "api.bluez5.profile": "headset-head-unit" }))];
        let sources = vec![sink(2, "bluez_input.AC_80.0", "WH-1000XM4", json!({ "device.bus": "bluetooth" }))];
        let d = from_pulse(&sinks, &sources, "", "");
        assert_eq!(d[0].note, "In call quality: its microphone is on");
        assert_eq!(d[1].note, "Using this mic switches the headset to call quality");
        assert_eq!(feed(&d).items[1].sub, d[1].note);
        // Music quality: nothing to say.
        let sinks = vec![sink(1, "bluez_output.AC_80.1", "WH-1000XM4", json!({ "device.bus": "bluetooth", "api.bluez5.profile": "a2dp-sink" }))];
        assert_eq!(from_pulse(&sinks, &[], "", "")[0].note, "");
    }

    #[test]
    fn same_names_are_told_apart() {
        let sinks = vec![
            sink(1, "alsa_output.usb-A-00.analog-stereo", "USB Audio Analog Stereo", json!({ "device.bus": "usb" })),
            sink(2, "alsa_output.usb-B-00.analog-stereo", "USB Audio Analog Stereo", json!({ "device.bus": "usb" })),
        ];
        let d = from_pulse(&sinks, &[], "", "");
        // Same description too: numbered.
        assert_eq!([d[0].label.as_str(), d[1].label.as_str()], ["USB", "USB 2"]);
        assert_ne!(d[0].id(), d[1].id());
        let sinks = vec![
            sink(1, "alsa_output.pci-0000_00_1f.3.analog-stereo", "Built-in Audio Analog Stereo", json!({})),
            sink(2, "alsa_output.pci-0000_0c_00.4.analog-stereo", "Starship/Matisse HD Audio Controller Analog Stereo", json!({})),
        ];
        let d = from_pulse(&sinks, &[], "", "");
        assert_eq!([d[0].label.as_str(), d[1].label.as_str()], ["Speakers · Built-in", "Speakers · Starship/Matisse HD Audio Controller"]);
    }

    #[test]
    fn finds_targets() {
        let d = sample();
        assert_eq!(resolve(&d, "out:bluez_output.AC_80.1").unwrap().label, "WH-1000XM4");
        assert_eq!(resolve(&d, "out:hdmi").unwrap().label, "HDMI 2");
        assert_eq!(resolve(&d, "out:wh-1000").unwrap().label, "WH-1000XM4");
        assert_eq!(resolve(&d, "in:phone").unwrap().label, "Phone mic");
        assert_eq!(resolve(&d, "out:next").unwrap().label, "WH-1000XM4");
        assert_eq!(resolve(&d, "next:in").unwrap().label, "Phone mic");
        assert!(resolve(&d, "out:nothing-like-this").is_err());
        assert!(resolve(&d, "app:spotify").is_err());
        // The soundboard mix isn't a choice.
        assert!(resolve(&d, "out:mira_soundboard").is_err());
    }

    #[test]
    fn moves_only_what_was_on_the_old_default() {
        let s = vec![
            Stream { index: 1, device: 40, own: false },
            Stream { index: 2, device: 41, own: false }, // routed elsewhere on purpose
            Stream { index: 3, device: 40, own: true },  // a soundboard clip
            Stream { index: 4, device: 40, own: false },
        ];
        assert_eq!(to_move(&s, 40), [1, 4]);
        let own = json!({ "index": 9, "sink": 40, "properties": { "application.name": "Mira Soundboard" } });
        let lb = json!({ "index": 10, "source": 50, "properties": { "media.name": "loopback-123", "node.name": "input.loopback" } });
        let app = json!({ "index": 11, "sink": 40, "properties": { "application.name": "Firefox" } });
        assert!(own_stream(&own) && own_stream(&lb) && !own_stream(&app));
        assert_eq!(streams_from_pulse(&[lb], false), [Stream { index: 10, device: 50, own: true }]);
    }

    /// Records what switching asked of the system.
    #[derive(Default)]
    struct Fake {
        devices: Vec<Device>,
        streams: Vec<Stream>,
        calls: Mutex<Vec<String>>,
    }

    impl Backend for Fake {
        async fn devices(&self) -> Result<Vec<Device>> {
            Ok(self.devices.clone())
        }
        async fn set_default(&self, dev: &Device) -> Result<()> {
            self.calls.lock().unwrap().push(format!("default {}", dev.id()));
            Ok(())
        }
        async fn streams(&self, out: bool) -> Result<Vec<Stream>> {
            Ok(if out { self.streams.clone() } else { vec![] })
        }
        async fn move_stream(&self, out: bool, index: u32, to: &str) -> Result<()> {
            if index == 99 {
                bail!("dont-move");
            }
            self.calls.lock().unwrap().push(format!("move {} {index} {to}", if out { "out" } else { "in" }));
            Ok(())
        }
        fn settle(&self) -> Duration {
            Duration::ZERO
        }
    }

    #[tokio::test]
    async fn switching_sets_the_default_and_moves_streams() {
        let fake = Fake {
            devices: sample(),
            streams: vec![
                Stream { index: 1, device: 40, own: false },
                Stream { index: 2, device: 43, own: false },
                Stream { index: 99, device: 40, own: false },
            ],
            ..Default::default()
        };
        let r = switch(&fake, "out:wh-1000xm4").await.unwrap();
        assert_eq!(r, Switched { label: "WH-1000XM4".into(), moved: 1, unchanged: false });
        assert_eq!(*fake.calls.lock().unwrap(), ["default out:bluez_output.AC_80.1", "move out 1 bluez_output.AC_80.1"]);
    }

    #[tokio::test]
    async fn switching_to_the_default_does_nothing() {
        let fake = Fake { devices: sample(), ..Default::default() };
        let r = switch(&fake, "in:alsa_input.pci-0000_00_1f.3.analog-stereo").await.unwrap();
        assert!(r.unchanged);
        assert!(fake.calls.lock().unwrap().is_empty());
        assert!(switch(&fake, "out:nope").await.is_err());
        assert!(fake.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn switching_inputs() {
        let fake = Fake { devices: sample(), ..Default::default() };
        let r = switch(&fake, "next:in").await.unwrap();
        assert_eq!(r.label, "Phone mic");
        assert_eq!(*fake.calls.lock().unwrap(), ["default in:mira_phone_mic"]);
    }
}
