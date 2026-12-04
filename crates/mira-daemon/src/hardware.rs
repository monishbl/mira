//! "This PC": what hardware Mira found and which features work with it,
//! for the admin panel (`GET /api/hardware`), plus the performance
//! settings (`PUT /api/performance`: lite mode, plugins).

use crate::AppState;
use crate::catalog::Can;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use mira_platform::power;
use serde::Serialize;
use serde_json::json;
use std::sync::Arc;

type St = State<Arc<AppState>>;

pub fn router() -> Router<Arc<AppState>> {
    Router::new().route("/api/hardware", get(report)).route("/api/performance", put(set_performance))
}

/// Adds UPower's UPSes to the sysfs power sources (a UPS the kernel lists
/// too is kept once).
pub fn merge_ups(power: &mut Vec<mira_proto::PowerSource>, ups: &[mira_proto::PowerSource]) {
    if power.iter().any(|p| p.kind == "ups") {
        return;
    }
    power.extend(ups.iter().cloned());
}

/// Keeps UPower's UPS list fresh: at start and on UPower's change signals
/// (nothing runs without UPower).
pub fn spawn(hub: Arc<crate::hub::Hub>) {
    if !mira_platform::peripherals::available() {
        return;
    }
    tokio::spawn(async move {
        let mut changes = mira_platform::peripherals::changes().await;
        loop {
            let list = mira_platform::peripherals::ups().await;
            if hub.ups.send_if_modified(|old| std::mem::replace(old, list.clone()) != list) {
                hub.hardware.send_modify(|h| {
                    h.power.retain(|p| !p.id.starts_with("upower:"));
                    merge_ups(&mut h.power, &list);
                });
            }
            match changes.as_mut() {
                Some(rx) => {
                    if rx.recv().await.is_none() {
                        return;
                    }
                    // Battery updates come in bursts; a UPS changes slowly.
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    while rx.try_recv().is_ok() {}
                }
                None => tokio::time::sleep(std::time::Duration::from_secs(120)).await,
            }
        }
    });
}

/// One feature and whether it works here.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Feature {
    pub group: &'static str,
    pub name: &'static str,
    pub ok: bool,
    /// What it runs on, or why not.
    pub detail: String,
}

fn f(group: &'static str, name: &'static str, ok: bool, detail: impl Into<String>) -> Feature {
    Feature { group, name, ok, detail: detail.into() }
}

/// What the feature list is made from (gathered separately so it can be
/// tested without a PC).
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub can: Can,
    pub audio_backend: String,
    pub jack: Option<String>,
    pub screens: Vec<crate::desktop::Screen>,
    pub ddc: power::DdcSetup,
    pub profiles_daemon: Option<String>,
    pub plugins_built: bool,
    pub plugins_on: bool,
    pub gpus: Vec<mira_proto::Gpu>,
    /// `std::env::consts::OS`: the advice differs per OS ("" reads as Linux).
    pub os: &'static str,
    /// Windows: the power mode is readable (Settings → Power mode).
    pub power_modes: bool,
    /// Windows: virtual audio cables found ("VB-CABLE"…).
    pub cables: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Os {
    Linux,
    Windows,
    Mac,
}

pub fn features(x: &Facts) -> Vec<Feature> {
    let os = match x.os {
        "windows" => Os::Windows,
        "macos" => Os::Mac,
        _ => Os::Linux,
    };
    let c = &x.can;
    let s = &c.sensors;
    let mut v = Vec::new();
    v.push(f("System", "CPU, memory, network, disks", true, "always"));
    let cpu_t = s.temps.iter().any(|t| t.group == "cpu" || t.group == "core");
    let cpu_t_detail = match (os, cpu_t) {
        (Os::Linux, true) => "hwmon / thermal zone",
        (Os::Linux, false) => "no CPU sensor found (load coretemp / k10temp?)",
        (Os::Windows, true) => "ACPI thermal zone (WMI)",
        // sysinfo reads MSAcpi_ThermalZoneTemperature, which needs admin
        // rights and which many boards (and VMs) don't fill in.
        (Os::Windows, false) => "Windows shares no CPU sensor with apps here (only ACPI thermal zones, when the board has them and Mira runs as administrator)",
        (Os::Mac, true) => "SMC sensors",
        (Os::Mac, false) => "macOS reported no CPU sensor",
    };
    v.push(f("System", "CPU temperature", cpu_t, cpu_t_detail));
    let fans_detail = if !s.fans.is_empty() {
        format!("{} found", s.fans.len())
    } else {
        match os {
            Os::Linux => "no fan sensor (desktop boards: load the nct67xx / it87 driver)",
            Os::Windows => "not readable on Windows (no public fan API)",
            Os::Mac => "not readable on macOS yet",
        }
        .to_string()
    };
    v.push(f("System", "Fans", !s.fans.is_empty(), fans_detail));
    let gpu_detail = if x.gpus.is_empty() {
        "no GPU found".to_string()
    } else {
        x.gpus
            .iter()
            .map(|g| format!("{}{}", g.info.name, if g.asleep { " (asleep)" } else { "" }))
            .collect::<Vec<_>>()
            .join(", ")
    };
    v.push(f("System", "GPU", !x.gpus.is_empty(), gpu_detail));
    v.push(f(
        "System",
        "Battery",
        s.battery.is_some() || c.power > 0,
        if s.battery.is_some() || c.power > 0 { format!("{} power source(s)", c.power.max(1)) } else { "none (a desktop)".into() },
    ));
    let lit: Vec<&crate::desktop::Screen> = x.screens.iter().filter(|s| s.target.is_some()).collect();
    let bl = lit.iter().any(|s| s.how == "backlight");
    let ddc_n = lit.iter().filter(|s| s.how == "ddc").count();
    let bl_detail = match (os, bl) {
        (Os::Linux, true) => "backlight via logind",
        (Os::Linux, false) => "no backlight",
        (Os::Windows, true) => "WMI (WmiMonitorBrightness)",
        (Os::Windows, false) => "no laptop panel with WMI brightness",
        (Os::Mac, true) => "DisplayServices",
        (Os::Mac, false) => "no built-in display",
    };
    v.push(f("Displays", "Built-in display brightness", bl, bl_detail));
    let ddc_why = if !x.ddc.ddcutil && os == Os::Mac {
        "install m1ddc (brew install m1ddc)".to_string()
    } else if !x.ddc.ddcutil {
        "install ddcutil".to_string()
    } else if !x.ddc.i2c_dev {
        "load the i2c-dev module".to_string()
    } else if !x.ddc.i2c_access {
        "add yourself to the i2c group".to_string()
    } else if ddc_n > 0 {
        format!("{ddc_n} monitor(s) over DDC/CI")
    } else {
        "no monitor answers DDC/CI".to_string()
    };
    v.push(f("Displays", "Monitor brightness (DDC/CI)", ddc_n > 0, ddc_why));
    let pulse = matches!(x.audio_backend.as_str(), "pipewire" | "pulseaudio");
    let no_audio = match os {
        Os::Linux => "no sound server or mixer",
        Os::Windows => "no audio device (WASAPI)",
        Os::Mac => "no audio device (Core Audio)",
    };
    v.push(f("Audio", "Volume and mute", c.audio, if c.audio { x.audio_backend.as_str() } else { no_audio }));
    let per_app = pulse || os == Os::Windows;
    let per_app_why = match os {
        Os::Mac => "not on macOS (Core Audio has no per-app volume)",
        _ => "needs PipeWire or PulseAudio",
    };
    v.push(f("Audio", "Per-app mixer", c.audio && per_app, if !c.audio { no_audio } else if per_app { x.audio_backend.as_str() } else { per_app_why }));
    // Default devices: PipeWire / PulseAudio, Windows and Core Audio.
    let switch = pulse || os != Os::Linux;
    v.push(f("Audio", "Switch speakers / mics", c.audio && switch, if !c.audio { no_audio } else if switch { "" } else { "needs PipeWire or PulseAudio" }));
    let (routing, routing_detail) = match os {
        Os::Linux => (c.audio && pulse, if pulse { String::new() } else { "needs PipeWire or PulseAudio".into() }),
        // App routing works as is; the phone mic and the soundboard play
        // into a virtual cable's speaker side.
        Os::Windows => (
            c.audio,
            match x.cables.first() {
                Some(cable) => format!("phone mic and soundboard through {cable}"),
                None => "app routing works; the phone mic and soundboard need a virtual cable (VB-CABLE, free)".into(),
            },
        ),
        Os::Mac => (false, "phone mic through BlackHole; no soundboard or app routing on macOS".into()),
    };
    v.push(f("Audio", "Soundboard, app routing, phone mic", routing, routing_detail));
    if let Some(j) = &x.jack {
        let detail = if j == "jackd" { "a JACK server runs: Mira controls the ALSA / Pulse side only" } else { "PipeWire's JACK: covered" };
        v.push(f("Audio", "JACK", j != "jackd", detail));
    }
    let media_why = match os {
        Os::Linux => "no media session (MPRIS)",
        Os::Windows => "Windows media sessions (GSMTC) unavailable",
        Os::Mac => "no media session",
    };
    v.push(f("Media", "Now playing", c.media, if c.media { "" } else { media_why }));
    // The live FFT taps PipeWire / PulseAudio (see catalog::Can::tile).
    let viz_why = match os {
        _ if c.lite => "off in lite mode",
        Os::Linux if !pulse => "needs PipeWire or PulseAudio",
        Os::Linux => "",
        Os::Windows => "not on Windows yet",
        Os::Mac => "not on macOS yet",
    };
    v.push(f("Media", "Visualizer", c.media && pulse && os == Os::Linux && !c.lite, viz_why));
    v.push(f("Media", "Lyrics", c.media && !c.lite, if c.lite { "off in lite mode" } else { "" }));
    let (profiles, profiles_detail) = match os {
        Os::Linux => (x.profiles_daemon.is_some(), x.profiles_daemon.clone().unwrap_or_else(|| "install power-profiles-daemon or tuned-ppd".into())),
        Os::Windows if x.power_modes => (true, "Windows power mode".into()),
        Os::Windows => (false, "power mode not readable".into()),
        Os::Mac => (false, "not on macOS".into()),
    };
    v.push(f("Power", "Power profiles", profiles, profiles_detail));
    let periph_why = match os {
        Os::Linux => "needs UPower",
        _ => "Linux only (UPower / OpenRazer)",
    };
    v.push(f("Power", "Peripheral batteries", c.peripherals, if c.peripherals { "UPower" } else { periph_why }));
    v.push(f(
        "Extras",
        "Plugins (WASM)",
        x.plugins_built && x.plugins_on,
        if !x.plugins_built {
            "not in this build"
        } else if !x.plugins_on {
            "off (Performance)"
        } else {
            "wasmtime"
        },
    ));
    v
}

async fn report(State(st): St) -> Json<serde_json::Value> {
    let hub = &st.hub;
    hub.stats_admin.store(crate::unix_now(), std::sync::atomic::Ordering::Relaxed);
    let can = Can::of(hub);
    let hw = hub.hardware.borrow().clone();
    let (cpu, cores, threads, mem) = hub.machine.borrow().clone();
    let desk = hub.desktop.state.borrow().clone();
    let audio_backend = hub.audio.as_ref().map_or("none", |a| a.backend()).to_string();
    let (profiles_daemon, jack, pi, board) = tokio::join!(power::power_profiles_daemon(), async { tokio::task::spawn_blocking(mira_platform::audio::jack).await.ok().flatten() }, async {
        tokio::task::spawn_blocking(mira_platform::sensors::pi_throttle).await.ok().flatten()
    }, async { tokio::task::spawn_blocking(mira_platform::sensors::board_model).await.ok().flatten() });
    let facts = Facts {
        can: can.clone(),
        audio_backend: audio_backend.clone(),
        jack: jack.map(str::to_string),
        screens: desk.screens.clone(),
        ddc: power::ddc_setup(),
        profiles_daemon: profiles_daemon.clone(),
        plugins_built: cfg!(feature = "plugins"),
        plugins_on: crate::perf::plugins_on(),
        gpus: hw.gpus.clone(),
        os: std::env::consts::OS,
        power_modes: desk.power.is_some(),
        cables: if cfg!(windows) {
            let list = tokio::task::spawn_blocking(mira_platform::pcm::virtual_cables).await.unwrap_or_default();
            list.into_iter().map(|c| c.product).collect()
        } else {
            Vec::new()
        },
    };
    let perf = hub.config.borrow().performance.clone();
    let (auto_cpus, auto_mem) = crate::perf::machine();
    let audio = hub.audio_state();
    Json(json!({
        "machine": {
            "cpu": cpu, "cores": cores, "threads": threads, "memory": mem,
            "arch": std::env::consts::ARCH, "os": std::env::consts::OS, "board": board,
        },
        "performance": {
            "lite": perf.lite, "plugins": perf.plugins,
            "lite_now": crate::perf::lite(), "plugins_now": crate::perf::plugins_on(),
            "auto_lite": crate::perf::small(auto_cpus, auto_mem),
            "plugins_built": cfg!(feature = "plugins"),
            "workers": tokio::runtime::Handle::current().metrics().num_workers(),
        },
        "gpus": hw.gpus,
        "power": hw.power,
        "sensors": hub.sensors.borrow().clone(),
        "screens": desk.screens,
        "audio": {
            "backend": audio_backend, "jack": jack,
            "outputs": audio.outputs.iter().map(|o| &o.label).collect::<Vec<_>>(),
            "inputs": audio.inputs.iter().map(|o| &o.label).collect::<Vec<_>>(),
        },
        "power_profiles": { "daemon": profiles_daemon, "active": desk.power.as_ref().map(|p| p.active.clone()), "available": desk.power.as_ref().map(|p| p.available.clone()) },
        "pi": pi.map(|t| json!({ "under_voltage_now": t.under_voltage_now, "throttled_now": t.throttled_now, "under_voltage_since_boot": t.under_voltage_since_boot, "throttled_since_boot": t.throttled_since_boot })),
        "features": features(&facts),
    }))
}

#[derive(serde::Deserialize)]
struct PerfReq {
    lite: Option<bool>,
    plugins: Option<bool>,
}

async fn set_performance(State(st): St, Json(r): Json<PerfReq>) -> Response {
    let res = st.hub.update_config(|c| {
        let new = crate::perf::PerfCfg { lite: r.lite, plugins: r.plugins };
        let changed = c.performance != new;
        c.performance = new;
        changed
    });
    match res {
        Ok(()) => Json(json!({ "ok": true, "restart_for_workers": true })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": format!("{e:#}") }))).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::Screen;

    fn find<'a>(v: &'a [Feature], name: &str) -> &'a Feature {
        v.iter().find(|f| f.name == name).unwrap()
    }

    #[test]
    fn a_raspberry_pi_on_plain_alsa() {
        let x = Facts {
            can: Can { audio: true, pulse: false, media: false, lite: true, ..Default::default() },
            audio_backend: "alsa".into(),
            plugins_built: true,
            plugins_on: false,
            ..Default::default()
        };
        let v = features(&x);
        assert!(find(&v, "Volume and mute").ok);
        assert!(!find(&v, "Per-app mixer").ok);
        assert_eq!(find(&v, "Per-app mixer").detail, "needs PipeWire or PulseAudio");
        assert!(!find(&v, "Battery").ok);
        assert!(!find(&v, "Plugins (WASM)").ok);
        assert_eq!(find(&v, "Plugins (WASM)").detail, "off (Performance)");
        assert_eq!(find(&v, "Lyrics").detail, "off in lite mode");
        assert_eq!(find(&v, "Monitor brightness (DDC/CI)").detail, "install ddcutil");
    }

    #[test]
    fn a_laptop_with_a_monitor() {
        let screens = vec![
            Screen { name: "Built-in display".into(), target: Some("backlight:intel_backlight".into()), how: "backlight", ..Default::default() },
            Screen { name: "DELL U2720Q".into(), target: Some("ddc:1".into()), how: "ddc", ..Default::default() },
            Screen { name: "LG".into(), target: None, how: "none", why: "No DDC/CI".into(), ..Default::default() },
        ];
        let x = Facts {
            can: Can { audio: true, pulse: true, media: true, power: 1, peripherals: true, ..Default::default() },
            audio_backend: "pipewire".into(),
            jack: Some("pipewire-jack".into()),
            screens,
            ddc: power::DdcSetup { ddcutil: true, i2c_dev: true, i2c_access: true },
            profiles_daemon: Some("tuned-ppd".into()),
            ..Default::default()
        };
        let v = features(&x);
        assert!(find(&v, "Built-in display brightness").ok);
        let ddc = find(&v, "Monitor brightness (DDC/CI)");
        assert!(ddc.ok);
        assert_eq!(ddc.detail, "1 monitor(s) over DDC/CI");
        assert!(find(&v, "JACK").ok);
        assert_eq!(find(&v, "Power profiles").detail, "tuned-ppd");
        assert!(find(&v, "Battery").ok);
        assert!(find(&v, "Soundboard, app routing, phone mic").ok);
    }

    /// No Linux advice (kernel modules, ddcutil, power-profiles-daemon,
    /// PipeWire) on Windows or macOS.
    #[test]
    fn advice_fits_the_os() {
        let linuxy = ["coretemp", "nct67", "ddcutil", "i2c", "logind", "power-profiles-daemon", "PipeWire", "UPower\"", "MPRIS"];
        for os in ["windows", "macos"] {
            let x = Facts {
                can: Can { audio: true, media: false, ..Default::default() },
                audio_backend: if os == "windows" { "wasapi" } else { "coreaudio" }.into(),
                // Windows: built in (dxva2); this Mac: no m1ddc.
                ddc: if os == "windows" { power::DdcSetup { ddcutil: true, i2c_dev: true, i2c_access: true } } else { Default::default() },
                os,
                ..Default::default()
            };
            for f in features(&x) {
                for w in linuxy {
                    assert!(!f.detail.contains(w), "{os}: {} says {:?}", f.name, f.detail);
                }
            }
        }
        let win = Facts {
            can: Can { audio: true, ..Default::default() },
            audio_backend: "wasapi".into(),
            os: "windows",
            power_modes: true,
            ..Default::default()
        };
        let v = features(&win);
        assert!(find(&v, "Power profiles").ok);
        assert!(find(&v, "Per-app mixer").ok && find(&v, "Switch speakers / mics").ok);
        assert!(find(&v, "Soundboard, app routing, phone mic").detail.contains("VB-CABLE"));
        let v = features(&Facts { cables: vec!["VB-CABLE".into()], ..win });
        assert_eq!(find(&v, "Soundboard, app routing, phone mic").detail, "phone mic and soundboard through VB-CABLE");
        let mac = Facts { can: Can { audio: true, ..Default::default() }, audio_backend: "coreaudio".into(), os: "macos", ..Default::default() };
        let v = features(&mac);
        assert_eq!(find(&v, "Monitor brightness (DDC/CI)").detail, "install m1ddc (brew install m1ddc)");
        assert!(find(&v, "Switch speakers / mics").ok && !find(&v, "Per-app mixer").ok);
    }
}
