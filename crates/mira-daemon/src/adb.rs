//! Android USB transport: keeps `adb reverse tcp:PORT tcp:PORT` set up on
//! every authorized device, so the phone reaches the daemon at
//! 127.0.0.1:PORT over the cable. Re-plugging is picked up automatically:
//! `adb devices` runs when a USB device comes or goes (libusb hotplug),
//! for a little while after, and otherwise only every 45 s.

use std::collections::HashSet;
use std::time::Duration;
use tokio::process::Command;
use tracing::{info, warn};

pub async fn watch(port: u16) {
    let mut reversed: HashSet<String> = HashSet::new();
    let mut warned_missing = false;
    let mut warned_unauth: HashSet<String> = HashSet::new();
    let spec = format!("tcp:{port}");
    #[cfg(not(windows))]
    let mut plugged = crate::aoa::usb_changes();
    #[cfg(windows)]
    let mut plugged: Option<tokio::sync::watch::Receiver<u64>> = None;
    // Checks every 3 s until then: after start and after each plug event
    // (adb sees a phone a moment after USB does, and the user may still be
    // accepting the debugging prompt).
    let mut busy_until = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        // A device adb knows but can't use yet (unauthorized, offline, a
        // failed reverse) is worth asking about again soon.
        let mut pending = false;
        let mut failing = false;
        match Command::new("adb").arg("devices").output().await {
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout);
                let mut ready = HashSet::new();
                for line in text.lines().skip(1) {
                    let mut cols = line.split_whitespace();
                    let (Some(serial), Some(state)) = (cols.next(), cols.next()) else {
                        continue;
                    };
                    if state != "device" {
                        pending = true;
                    }
                    match state {
                        "device" => {
                            ready.insert(serial.to_string());
                        }
                        "unauthorized" if warned_unauth.insert(serial.to_string()) => {
                            warn!(
                                serial,
                                "device connected but USB debugging not authorized; accept the prompt on the phone"
                            );
                        }
                        _ => {}
                    }
                }
                for serial in ready.difference(&reversed).cloned().collect::<Vec<_>>() {
                    let res = Command::new("adb")
                        .args(["-s", &serial, "reverse", &spec, &spec])
                        .output()
                        .await;
                    match res {
                        Ok(o) if o.status.success() => {
                            info!(serial, port, "USB link ready (adb reverse)");
                            reversed.insert(serial);
                        }
                        Ok(o) => {
                            pending = true;
                            warn!(serial, err = %String::from_utf8_lossy(&o.stderr).trim(), "adb reverse failed")
                        }
                        Err(e) => {
                            pending = true;
                            warn!(serial, %e, "adb reverse failed")
                        }
                    }
                }
                for gone in reversed.difference(&ready).cloned().collect::<Vec<_>>() {
                    info!(serial = gone, "USB device detached");
                    reversed.remove(&gone);
                    warned_unauth.remove(&gone);
                }
            }
            _ if !warned_missing => {
                warn!("`adb` not found or failing; Android USB disabled (Wi-Fi still works)");
                warned_missing = true;
                failing = true;
            }
            _ => failing = true,
        }
        // Each check starts a process (USB normally goes through accessory
        // mode now), so without news from USB only every 45 s: that catches
        // `adb connect` devices and a restarted adb server.
        let Some(rx) = plugged.as_mut() else {
            // No hotplug here: poll (slowly while adb isn't there at all).
            tokio::time::sleep(Duration::from_secs(if failing { 30 } else { 3 })).await;
            continue;
        };
        let soon = !failing && (pending || tokio::time::Instant::now() < busy_until);
        let wait = Duration::from_secs(if soon { 3 } else { 45 });
        rx.borrow_and_update();
        match tokio::time::timeout(wait, rx.changed()).await {
            Ok(Ok(())) => {
                // Let the device settle before asking adb.
                tokio::time::sleep(Duration::from_millis(500)).await;
                busy_until = tokio::time::Instant::now() + Duration::from_secs(30);
            }
            Ok(Err(_)) => plugged = None,
            Err(_) => {}
        }
    }
}
