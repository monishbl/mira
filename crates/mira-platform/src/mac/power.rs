//! Brightness, keeping awake, lock and sleep on macOS.
//!
//! - **Built-in display brightness**: the private DisplayServices framework
//!   (what the brightness keys use), loaded at run time; CoreDisplay's
//!   older call as a fallback. Neither there: no brightness tile.
//! - **External monitors**: DDC/CI through `m1ddc` (Apple Silicon, from
//!   Homebrew) when it's installed; nothing otherwise.
//! - **Keep awake**: a `caffeinate -dis -w <mirad's pid>` child, killed when
//!   the hold drops (and gone with mirad if it dies).
//! - **Lock**: login.framework's `SACLockScreenImmediate`, else the
//!   ⌃⌘Q shortcut through System Events.

use crate::power::{Backlight, DdcDisplay, DdcSetup};
use crate::{PlatformError, Result};
use core_graphics::display::CGDisplay;
use std::ffi::c_void;
use std::time::Duration;

type GetBrightness = unsafe extern "C" fn(u32, *mut f32) -> i32;
type SetBrightness = unsafe extern "C" fn(u32, f32) -> i32;
type CdGet = unsafe extern "C" fn(u32) -> f64;
type CdSet = unsafe extern "C" fn(u32, f64);

const DS: &std::ffi::CStr = c"/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices";
const CD: &std::ffi::CStr = c"/System/Library/Frameworks/CoreDisplay.framework/CoreDisplay";

fn sym<T: Copy>(lib: &std::ffi::CStr, name: &std::ffi::CStr) -> Option<T> {
    let p = super::private_symbol(lib, name)?;
    debug_assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<*mut c_void>());
    // SAFETY: T is the C function pointer type of that symbol.
    Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&p) })
}

fn get_brightness(id: u32) -> Option<f32> {
    if let Some(f) = sym::<GetBrightness>(DS, c"DisplayServicesGetBrightness") {
        let mut v = 0f32;
        // SAFETY: out-pointer to a local.
        if unsafe { f(id, &mut v) } == 0 {
            return Some(v);
        }
    }
    let f = sym::<CdGet>(CD, c"CoreDisplay_Display_GetUserBrightness")?;
    // SAFETY: plain call with a display id.
    let v = unsafe { f(id) };
    (0.0..=1.0).contains(&v).then_some(v as f32)
}

fn set_brightness(id: u32, v: f32) -> Result<()> {
    if let Some(f) = sym::<SetBrightness>(DS, c"DisplayServicesSetBrightness") {
        // SAFETY: plain call.
        if unsafe { f(id, v) } == 0 {
            return Ok(());
        }
    }
    if let Some(f) = sym::<CdSet>(CD, c"CoreDisplay_Display_SetUserBrightness") {
        // SAFETY: plain call.
        unsafe { f(id, v as f64) };
        return Ok(());
    }
    Err(PlatformError::Unsupported("brightness on this Mac"))
}

const MAX: u32 = 1000;

/// Built-in panels whose brightness can be read.
pub fn backlights() -> Vec<Backlight> {
    CGDisplay::active_displays()
        .unwrap_or_default()
        .into_iter()
        .filter(|&id| CGDisplay::new(id).is_builtin())
        .filter_map(|id| {
            let v = get_brightness(id)?;
            Some(Backlight { name: format!("display-{id}"), value: (v.clamp(0.0, 1.0) * MAX as f32).round() as u32, max: MAX, kind: "raw".into() })
        })
        .collect()
}

pub async fn set_backlight(name: &str, value: u32) -> Result<()> {
    let id: u32 = name
        .strip_prefix("display-")
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| PlatformError::Other(format!("no display `{name}`")))?;
    set_brightness(id, value.min(MAX) as f32 / MAX as f32)
}

/// Brightness keys and Control Center change it behind Mira's back: look
/// every 3 s (an in-process call) and wake on a change.
pub fn backlight_watch() -> Option<tokio::sync::mpsc::Receiver<()>> {
    if backlights().is_empty() {
        return None;
    }
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    std::thread::Builder::new()
        .name("mira-brightness".into())
        .spawn(move || {
            let mut last = backlights();
            while !tx.is_closed() {
                std::thread::sleep(Duration::from_secs(3));
                let now = backlights();
                if now != last {
                    last = now;
                    let _ = tx.try_send(());
                }
            }
        })
        .ok()?;
    Some(rx)
}

fn m1ddc() -> Option<std::path::PathBuf> {
    super::find_tool("m1ddc")
}

pub fn ddc_setup() -> DdcSetup {
    let ok = m1ddc().is_some();
    // No i2c devices to set up on a Mac: m1ddc is all it takes.
    DdcSetup { ddcutil: ok, i2c_dev: ok, i2c_access: ok }
}

async fn run_m1ddc(args: &[&str]) -> Result<String> {
    let tool = m1ddc().ok_or(PlatformError::Unsupported("external monitors without m1ddc (brew install m1ddc)"))?;
    let out = tokio::process::Command::new(tool).args(args).kill_on_drop(true).output().await?;
    if !out.status.success() {
        return Err(PlatformError::Other(format!("m1ddc: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `m1ddc display list`: "[1] DELL U2723QE (UUID)".
pub fn parse_list(out: &str) -> Vec<DdcDisplay> {
    out.lines()
        .filter_map(|l| {
            let l = l.trim().strip_prefix('[')?;
            let (n, rest) = l.split_once(']')?;
            let model = rest.trim();
            let model = model.rsplit_once(" (").map(|(m, _)| m).unwrap_or(model).trim();
            Some(DdcDisplay { display: n.trim().parse().ok()?, model: if model.is_empty() { format!("Display {n}") } else { model.to_string() }, bus: None, connector: String::new() })
        })
        .collect()
}

pub async fn ddc_detect() -> Result<Vec<DdcDisplay>> {
    Ok(parse_list(&run_m1ddc(&["display", "list"]).await?))
}

pub async fn ddc_get(display: u32) -> Result<(u32, u32)> {
    let n = display.to_string();
    let v = run_m1ddc(&["display", &n, "get", "luminance"]).await?;
    let v: u32 = v.trim().parse().map_err(|_| PlatformError::Other(format!("m1ddc said `{v}`")))?;
    Ok((v, 100))
}

pub async fn ddc_set(display: u32, value: u32) -> Result<()> {
    let (n, v) = (display.to_string(), value.min(100).to_string());
    run_m1ddc(&["display", &n, "set", "luminance", &v]).await.map(|_| ())
}

/// Held while it lives; dropping it lets go.
pub struct Held(std::process::Child);

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub async fn keep_awake(_reason: &str) -> Result<Held> {
    // -d displays, -i idle sleep, -s system sleep (on power); -w: ends with mirad.
    let child = std::process::Command::new("caffeinate")
        .args(["-dis", "-w", &std::process::id().to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    Ok(Held(child))
}

pub async fn lock_screen() -> Result<()> {
    type Lock = unsafe extern "C" fn() -> i32;
    if let Some(f) = sym::<Lock>(c"/System/Library/PrivateFrameworks/login.framework/Versions/Current/login", c"SACLockScreenImmediate") {
        // SAFETY: no arguments.
        unsafe { f() };
        return Ok(());
    }
    super::osascript(r#"tell application "System Events" to keystroke "q" using {control down, command down}"#).await.map(|_| ())
}

pub async fn suspend() -> Result<()> {
    let st = tokio::process::Command::new("pmset").arg("sleepnow").status().await?;
    if st.success() { Ok(()) } else { Err(PlatformError::Other("pmset sleepnow failed".into())) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn m1ddc_list() {
        let l = super::parse_list("[1] DELL U2723QE (6B4C1A2E-0000)\n[2] LG HDR 4K (AB-CD)\n");
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].display, 1);
        assert_eq!(l[0].model, "DELL U2723QE");
    }
}
