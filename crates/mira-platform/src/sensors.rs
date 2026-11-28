//! Hardware sensors: temperatures, fans, GPU and battery. Linux reads
//! hwmon / DRM / power_supply directly (and `nvidia-smi` when it's there);
//! other systems get what `sysinfo` reports.

use mira_proto::{Reading, Sensors};
#[cfg(target_os = "linux")]
use mira_proto::{Battery, GpuInfo};
use sysinfo::Components;

/// Reads every sensor this PC reports. Cheap (a few small files); call
/// every couple of seconds while someone's looking.
pub fn read(components: &Components, cpu_mhz: Option<f32>) -> Sensors {
    #[cfg(target_os = "linux")]
    {
        let _ = components;
        let mut s = linux::read();
        s.cpu_mhz = cpu_mhz;
        s
    }
    #[cfg(not(target_os = "linux"))]
    {
        Sensors {
            temps: components
                .iter()
                .filter_map(|c| {
                    let v = c.temperature()?;
                    let label = c.label().to_string();
                    Some(Reading { id: label.clone(), group: group_of(&label.to_ascii_lowercase(), ""), label, value: v })
                })
                .collect(),
            cpu_mhz,
            ..Default::default()
        }
    }
}

/// Which group a sensor belongs to, from its chip name and label.
pub fn group_of(label: &str, chip: &str) -> String {
    let (l, c) = (label.to_ascii_lowercase(), chip.to_ascii_lowercase());
    let g = if l.starts_with("core") {
        "core"
    } else if ["coretemp", "k10temp", "zenpower", "cpu_thermal"].contains(&c.as_str())
        || l.contains("package")
        || l.contains("tctl")
        || l.contains("tdie")
        || l == "cpu"
    {
        "cpu"
    } else if ["amdgpu", "nouveau", "radeon", "i915", "xe"].contains(&c.as_str()) || l.contains("gpu") {
        "gpu"
    } else if c == "nvme" || c == "drivetemp" || l.contains("composite") || l.contains("ssd") {
        "disk"
    } else if c.contains("wifi") || c.starts_with("iwl") || c.starts_with("bat") || c.starts_with("ucsi") {
        "other"
    } else {
        "board"
    };
    g.to_string()
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn num(p: &Path) -> Option<f64> {
        fs::read_to_string(p).ok()?.trim().parse().ok()
    }
    fn text(p: &Path) -> Option<String> {
        Some(fs::read_to_string(p).ok()?.trim().to_string())
    }

    pub fn read() -> Sensors {
        let mut s = Sensors::default();
        if let Ok(dir) = fs::read_dir("/sys/class/hwmon") {
            let mut hw: Vec<_> = dir.flatten().map(|e| e.path()).collect();
            hw.sort();
            for h in hw {
                let chip = text(&h.join("name")).unwrap_or_default();
                // Battery and USB-C supplies are reported below / not useful.
                if chip.starts_with("BAT") || chip == "AC" || chip.starts_with("ucsi") {
                    continue;
                }
                let Ok(files) = fs::read_dir(&h) else { continue };
                let mut names: Vec<String> = files.flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
                names.sort_by_key(|n| (n.len(), n.clone()));
                for n in names {
                    let Some(base) = n.strip_suffix("_input") else { continue };
                    let is_temp = base.starts_with("temp");
                    let is_fan = base.starts_with("fan");
                    if !is_temp && !is_fan {
                        continue;
                    }
                    let Some(v) = num(&h.join(&n)) else { continue };
                    let named = text(&h.join(format!("{base}_label")));
                    let unnamed = named.is_none();
                    let label = named.unwrap_or_else(|| pretty(&chip, base));
                    let id = format!("{chip}/{base}");
                    if is_temp {
                        let c = (v / 1000.0) as f32;
                        if !(1.0..150.0).contains(&c) {
                            continue; // unplugged probe
                        }
                        s.temps.push(Reading { group: group_of(&label, &chip), id, label: if unnamed { format!("~{label}") } else { label }, value: c });
                    } else {
                        s.fans.push(Reading { group: "fan".into(), id, label: if unnamed { format!("~{label}") } else { label }, value: v as f32 });
                    }
                }
            }
        }
        // Some laptops report the same sensors twice (dell_smm mirrors
        // dell_ddv without names): drop unnamed copies of named readings.
        for list in [&mut s.temps, &mut s.fans] {
            let named: Vec<f32> = list.iter().filter(|r| !r.label.starts_with('~')).map(|r| r.value).collect();
            list.retain(|r| !r.label.starts_with('~') || !named.iter().any(|v| (v - r.value).abs() < 0.01));
            for r in list.iter_mut() {
                if let Some(l) = r.label.strip_prefix('~') {
                    r.label = l.to_string();
                }
            }
        }
        s.gpu = gpu();
        s.battery = battery();
        if let Some(g) = &mut s.gpu {
            if g.temp_c.is_none() {
                g.temp_c = s.temps.iter().filter(|t| t.group == "gpu").map(|t| t.value).reduce(f32::max);
            }
        }
        s
    }

    /// A readable name for an unlabelled sensor.
    fn pretty(chip: &str, base: &str) -> String {
        let n = base.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        let kind = if base.starts_with("fan") { "Fan" } else { "Sensor" };
        match chip {
            c if c.starts_with("iwlwifi") => "Wi‑Fi".into(),
            "acpitz" => format!("ACPI {n}"),
            _ => format!("{} {kind} {n}", chip.replace('_', " ")),
        }
    }

    fn gpu() -> Option<GpuInfo> {
        // NVIDIA (proprietary driver): nvidia-smi has everything.
        if let Some(g) = nvidia() {
            return Some(g);
        }
        let dir = fs::read_dir("/sys/class/drm").ok()?;
        let mut cards: Vec<_> = dir
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("card") && !n.to_string_lossy().contains('-')))
            .collect();
        cards.sort();
        for card in cards {
            let dev = card.join("device");
            match text(&dev.join("vendor")).as_deref() {
                Some("0x1002") => {
                    let hw = fs::read_dir(dev.join("hwmon")).ok().and_then(|mut d| d.next()).and_then(|e| e.ok()).map(|e| e.path());
                    return Some(GpuInfo {
                        name: "AMD GPU".into(),
                        load_pct: num(&dev.join("gpu_busy_percent")).map(|v| v as f32),
                        vram_used: num(&dev.join("mem_info_vram_used")).map(|v| v as u64),
                        vram_total: num(&dev.join("mem_info_vram_total")).map(|v| v as u64),
                        temp_c: hw.as_ref().and_then(|h| num(&h.join("temp1_input"))).map(|v| (v / 1000.0) as f32),
                        power_w: hw.as_ref().and_then(|h| num(&h.join("power1_average")).or_else(|| num(&h.join("power1_input")))).map(|v| (v / 1e6) as f32),
                        mhz: None,
                    });
                }
                Some("0x8086") => {
                    let mhz = num(&card.join("gt_act_freq_mhz")).or_else(|| num(&card.join("gt/gt0/rps_act_freq_mhz")));
                    return Some(GpuInfo { name: "Intel GPU".into(), mhz: mhz.map(|v| v as f32), ..Default::default() });
                }
                _ => {}
            }
        }
        None
    }

    fn nvidia() -> Option<GpuInfo> {
        let out = std::process::Command::new("nvidia-smi")
            .args(["--query-gpu=name,utilization.gpu,temperature.gpu,memory.used,memory.total,power.draw,clocks.gr", "--format=csv,noheader,nounits"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let line = String::from_utf8_lossy(&out.stdout).lines().next()?.to_string();
        let f: Vec<&str> = line.split(',').map(str::trim).collect();
        let n = |i: usize| f.get(i).and_then(|v| v.parse::<f64>().ok());
        Some(GpuInfo {
            name: f.first()?.to_string(),
            load_pct: n(1).map(|v| v as f32),
            temp_c: n(2).map(|v| v as f32),
            vram_used: n(3).map(|v| (v * 1048576.0) as u64),
            vram_total: n(4).map(|v| (v * 1048576.0) as u64),
            power_w: n(5).map(|v| v as f32),
            mhz: n(6).map(|v| v as f32),
        })
    }

    fn battery() -> Option<Battery> {
        let dir = fs::read_dir("/sys/class/power_supply").ok()?;
        for e in dir.flatten() {
            let p = e.path();
            if text(&p.join("type")).as_deref() != Some("Battery") || text(&p.join("scope")).as_deref() == Some("Device") {
                continue;
            }
            let pct = num(&p.join("capacity"))? as f32;
            let status = text(&p.join("status")).unwrap_or_default();
            let power = num(&p.join("power_now"))
                .or_else(|| Some(num(&p.join("current_now"))? * num(&p.join("voltage_now"))? / 1e6))
                .map(|uw| (uw / 1e6) as f32)
                .filter(|w| *w > 0.0);
            return Some(Battery { pct, charging: status == "Charging" || status == "Full", power_w: power });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::group_of;

    #[test]
    fn groups() {
        assert_eq!(group_of("Package id 0", "coretemp"), "cpu");
        assert_eq!(group_of("Core 4", "coretemp"), "core");
        assert_eq!(group_of("Composite", "nvme"), "disk");
        assert_eq!(group_of("edge", "amdgpu"), "gpu");
        assert_eq!(group_of("Ambient", "dell_ddv"), "board");
    }
}

#[cfg(test)]
mod live {
    /// `cargo test -p mira-platform print_sensors -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn print_sensors() {
        let mut s = crate::stats::Sampler::new().unwrap();
        println!("{:#?}", s.sensors());
    }
}
