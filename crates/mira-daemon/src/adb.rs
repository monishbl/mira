//! Android USB transport: keeps `adb reverse tcp:PORT tcp:PORT` set up on
//! every authorized device, so the phone reaches the daemon at
//! 127.0.0.1:PORT over the cable. Re-plugging is picked up automatically.

use std::collections::HashSet;
use std::time::Duration;
use tokio::process::Command;
use tracing::{info, warn};

pub async fn watch(port: u16) {
    let mut reversed: HashSet<String> = HashSet::new();
    let mut warned_missing = false;
    let mut warned_unauth: HashSet<String> = HashSet::new();
    let spec = format!("tcp:{port}");
    loop {
        match Command::new("adb").arg("devices").output().await {
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout);
                let mut ready = HashSet::new();
                for line in text.lines().skip(1) {
                    let mut cols = line.split_whitespace();
                    let (Some(serial), Some(state)) = (cols.next(), cols.next()) else {
                        continue;
                    };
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
                            warn!(serial, err = %String::from_utf8_lossy(&o.stderr).trim(), "adb reverse failed")
                        }
                        Err(e) => warn!(serial, %e, "adb reverse failed"),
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
            }
            _ => {}
        }
        // Every 3 s: it starts a process (USB normally goes through accessory mode now).
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}
