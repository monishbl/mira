//! Hardware sensors: temperatures, fans and the PC's own batteries / UPS.
//! Linux reads hwmon, thermal zones (ARM SoCs, where hwmon has no CPU
//! sensor) and power_supply directly; other systems get what `sysinfo`
//! reports, and Windows its battery from `GetSystemPowerStatus`. GPUs are
//! in [crate::gpu].

use mira_proto::{Battery, PowerSource, Reading, Sensors};
#[cfg(not(target_os = "linux"))]
use sysinfo::Components;

/// Every sensor sysinfo reports (Linux reads hwmon itself: see
/// [linux::Cache]).
#[cfg(not(target_os = "linux"))]
pub fn read(components: &Components, cpu_mhz: Option<f32>) -> Sensors {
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

/// Which group a sensor belongs to, from its chip name and label.
pub fn group_of(label: &str, chip: &str) -> String {
    let (l, c) = (label.to_ascii_lowercase(), chip.to_ascii_lowercase());
    let g = if l.starts_with("core") {
        "core"
    } else if ["coretemp", "k10temp", "zenpower", "cpu_thermal", "cpu-thermal", "soc_thermal", "cpu0_thermal", "x86_pkg_temp"].contains(&c.as_str())
        || l.contains("package")
        || l.contains("tctl")
        || l.contains("tdie")
        || l == "cpu"
    {
        "cpu"
    } else if ["amdgpu", "nouveau", "radeon", "i915", "xe", "gpu_thermal", "gpu-thermal"].contains(&c.as_str()) || l.contains("gpu") {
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

/// The PC's batteries as one (what `Sensors::battery` shows): levels
/// weighted by capacity, draws added up. UPSes aren't counted.
pub fn combined_battery(list: &[PowerSource], capacities: &[f64]) -> Option<Battery> {
    let bats: Vec<(usize, &PowerSource)> = list.iter().enumerate().filter(|(_, p)| p.kind == "battery").collect();
    if bats.is_empty() {
        return None;
    }
    let weight = |i: usize| capacities.get(i).copied().filter(|c| *c > 0.0).unwrap_or(1.0);
    let total: f64 = bats.iter().map(|(i, _)| weight(*i)).sum();
    let pct = bats.iter().map(|(i, p)| p.pct as f64 * weight(*i)).sum::<f64>() / total;
    let draws: Vec<f32> = bats.iter().filter_map(|(_, p)| p.power_w).collect();
    Some(Battery {
        pct: pct as f32,
        charging: bats.iter().any(|(_, p)| p.charging) || bats.iter().all(|(_, p)| p.plugged),
        power_w: (!draws.is_empty()).then(|| draws.iter().sum()),
    })
}

/// Raspberry Pi firmware state (`vcgencmd get_throttled`): what the
/// "This PC" page warns about.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PiThrottle {
    pub under_voltage_now: bool,
    pub throttled_now: bool,
    pub under_voltage_since_boot: bool,
    pub throttled_since_boot: bool,
}

/// "throttled=0x50005" → flags.
pub fn parse_throttled(out: &str) -> Option<PiThrottle> {
    let hex = out.trim().strip_prefix("throttled=")?.trim_start_matches("0x");
    let v = u32::from_str_radix(hex, 16).ok()?;
    Some(PiThrottle {
        under_voltage_now: v & 0x1 != 0,
        throttled_now: v & 0x4 != 0 || v & 0x2 != 0,
        under_voltage_since_boot: v & 0x10000 != 0,
        throttled_since_boot: v & 0x40000 != 0 || v & 0x20000 != 0,
    })
}

/// The board's model (device tree), e.g. "Raspberry Pi 4 Model B Rev 1.4".
pub fn board_model() -> Option<String> {
    let s = std::fs::read_to_string("/proc/device-tree/model").or_else(|_| std::fs::read_to_string("/sys/firmware/devicetree/base/model")).ok()?;
    let s = s.trim_end_matches('\0').trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// A Raspberry Pi's throttling flags, if this is one with `vcgencmd`.
pub fn pi_throttle() -> Option<PiThrottle> {
    if !board_model()?.contains("Raspberry Pi") {
        return None;
    }
    let o = std::process::Command::new("vcgencmd").arg("get_throttled").stdin(std::process::Stdio::null()).output().ok()?;
    parse_throttled(&String::from_utf8_lossy(&o.stdout))
}

#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    fn num(p: &Path) -> Option<f64> {
        fs::read_to_string(p).ok()?.trim().parse().ok()
    }
    fn text(p: &Path) -> Option<String> {
        Some(fs::read_to_string(p).ok()?.trim().to_string())
    }

    /// A read slower than this is a firmware call (Dell's dell_smm/dell_ddv
    /// take 3–120 ms each, against ~20 µs for coretemp): such inputs are
    /// read far less often.
    const SLOW_READ: Duration = Duration::from_millis(2);
    /// How stale a slow input may get. Their values (board, ambient, the
    /// laptop's own fan) move slowly, and reading them all costs ~50 ms of
    /// CPU, which every 2 s was most of what watching stats cost.
    const SLOW_EVERY: Duration = Duration::from_secs(30);
    /// Re-list hwmon (a USB drive's sensor, a driver loaded later).
    const REDISCOVER: Duration = Duration::from_secs(300);

    /// GPU drivers whose hwmon files wake a runtime-suspended card.
    const GPU_CHIPS: &[&str] = &["amdgpu", "radeon", "nouveau", "xe", "i915"];

    /// One temp*/fan* input, found once with its label.
    struct Input {
        path: PathBuf,
        chip: String,
        id: String,
        /// Its `_label`, or a made-up one ([unnamed]).
        label: String,
        unnamed: bool,
        temp: bool,
        group: String,
        slow: bool,
        value: Option<f64>,
        read_at: Option<Instant>,
        /// A GPU's `power/runtime_status`: not read while it says
        /// "suspended" (reading would wake the card).
        pm: Option<PathBuf>,
    }

    impl Input {
        fn refresh(&mut self, now: Instant) {
            if let Some(pm) = &self.pm
                && text(pm).as_deref() == Some("suspended")
            {
                self.value = None;
                self.read_at = None;
                return;
            }
            let due = match self.read_at {
                None => true,
                Some(t) => !self.slow || now.duration_since(t) >= SLOW_EVERY,
            };
            if !due {
                return;
            }
            let t = Instant::now();
            self.value = num(&self.path);
            // Measured on every read: a chip can turn slow later (suspend,
            // a firmware update), never the other way round in practice.
            self.slow |= t.elapsed() > SLOW_READ;
            self.read_at = Some(now);
        }
    }

    /// Where the readings live, found once (listing /sys/class/hwmon and
    /// reading every label on each refresh was most of the cost), plus the
    /// last value of each slow input.
    pub struct Cache {
        root: PathBuf,
        inputs: Vec<Input>,
        found_at: Option<Instant>,
        supplies: Vec<PathBuf>,
        /// What the last read found: every battery / UPS, and each one's
        /// full capacity (for the combined level).
        pub power: Vec<PowerSource>,
        capacities: Vec<f64>,
    }

    impl Default for Cache {
        fn default() -> Self {
            Self::at(PathBuf::from("/sys"))
        }
    }

    impl Cache {
        pub fn at(root: PathBuf) -> Self {
            Self { root, inputs: Vec::new(), found_at: None, supplies: Vec::new(), power: Vec::new(), capacities: Vec::new() }
        }

        fn discover(&mut self, now: Instant) {
            // Keep what's known about slow inputs across re-listing, so a
            // rediscovery doesn't read them all again.
            let old: std::collections::HashMap<PathBuf, (bool, Option<f64>, Option<Instant>)> =
                self.inputs.drain(..).map(|i| (i.path, (i.slow, i.value, i.read_at))).collect();
            if let Ok(dir) = fs::read_dir(self.root.join("class/hwmon")) {
                let mut hw: Vec<_> = dir.flatten().map(|e| e.path()).collect();
                hw.sort();
                for h in hw {
                    let chip = text(&h.join("name")).unwrap_or_default();
                    // Battery and USB-C supplies are reported below / not useful.
                    if chip.starts_with("BAT") || chip == "AC" || chip.starts_with("ucsi") {
                        continue;
                    }
                    let pm = GPU_CHIPS.contains(&chip.as_str()).then(|| h.join("device/power/runtime_status"));
                    let Ok(files) = fs::read_dir(&h) else { continue };
                    let mut names: Vec<String> = files.flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
                    names.sort_by_key(|n| (n.len(), n.clone()));
                    for n in names {
                        let Some(base) = n.strip_suffix("_input") else { continue };
                        let temp = base.starts_with("temp");
                        if !temp && !base.starts_with("fan") {
                            continue;
                        }
                        let named = text(&h.join(format!("{base}_label")));
                        let unnamed = named.is_none();
                        let label = named.unwrap_or_else(|| pretty(&chip, base));
                        let path = h.join(&n);
                        let (slow, value, read_at) = old.get(&path).cloned().unwrap_or((false, None, None));
                        self.inputs.push(Input {
                            group: if temp { group_of(&label, &chip) } else { "fan".into() },
                            id: format!("{chip}/{base}"),
                            chip: chip.clone(),
                            label,
                            unnamed,
                            temp,
                            path,
                            slow,
                            value,
                            read_at,
                            pm: pm.clone(),
                        });
                    }
                }
            }
            // ARM boards often have thermal zones and no hwmon CPU sensor:
            // add the zones then (on x86 they mostly mirror hwmon, with
            // ACPI names nobody knows).
            let hwmon_cpu = self.inputs.iter().any(|i| i.temp && matches!(i.group.as_str(), "cpu" | "core"));
            if !hwmon_cpu && let Ok(dir) = fs::read_dir(self.root.join("class/thermal")) {
                let mut zones: Vec<_> = dir.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("thermal_zone"))).collect();
                zones.sort_by_key(|p| p.file_name().unwrap_or_default().to_string_lossy().trim_start_matches("thermal_zone").parse::<u32>().unwrap_or(0));
                for z in zones {
                    let Some(kind) = text(&z.join("type")) else { continue };
                    let chip = kind.replace('-', "_");
                    if self.inputs.iter().any(|i| i.chip == chip) {
                        continue; // hwmon has it already (Raspberry Pi's cpu_thermal)
                    }
                    let path = z.join("temp");
                    let (slow, value, read_at) = old.get(&path).cloned().unwrap_or((false, None, None));
                    self.inputs.push(Input {
                        group: group_of(&kind, &kind),
                        id: format!("thermal/{kind}"),
                        label: zone_label(&kind),
                        chip,
                        unnamed: false,
                        temp: true,
                        path,
                        slow,
                        value,
                        read_at,
                        pm: None,
                    });
                }
            }
            self.supplies = find_supplies(&self.root);
            self.found_at = Some(now);
        }

        fn refresh(&mut self) {
            let now = Instant::now();
            if self.found_at.is_none_or(|t| now.duration_since(t) >= REDISCOVER) {
                self.discover(now);
            }
            for i in &mut self.inputs {
                i.refresh(now);
            }
        }

        /// The hottest CPU package reading, as sysinfo's component list
        /// gave it ("<chip> <label>" naming package/tctl/tdie/cpu), from
        /// the inputs read on the last refresh.
        pub fn cpu_temp(&mut self) -> Option<f32> {
            self.refresh();
            self.inputs
                .iter()
                .filter(|i| i.temp)
                .filter(|i| {
                    let l = format!("{} {}", i.chip, i.label).to_ascii_lowercase();
                    l.contains("package") || l.contains("tctl") || l.contains("tdie") || l.contains("cpu") || i.group == "cpu"
                })
                .filter_map(|i| i.value.map(|v| (v / 1000.0) as f32))
                .reduce(f32::max)
        }

        pub fn read(&mut self) -> Sensors {
            self.refresh();
            let mut s = Sensors::default();
            for i in &self.inputs {
                let Some(v) = i.value else { continue };
                let label = if i.unnamed { format!("~{}", i.label) } else { i.label.clone() };
                if i.temp {
                    let c = (v / 1000.0) as f32;
                    if !(1.0..150.0).contains(&c) {
                        continue; // unplugged probe
                    }
                    s.temps.push(Reading { group: i.group.clone(), id: i.id.clone(), label, value: c });
                } else {
                    s.fans.push(Reading { group: i.group.clone(), id: i.id.clone(), label, value: v as f32 });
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
            let read: Vec<(PowerSource, f64)> = self.supplies.iter().filter_map(|p| supply(p)).collect();
            if read.len() < self.supplies.len() {
                self.found_at = None; // one went away: look again next time
            }
            (self.power, self.capacities) = read.into_iter().unzip();
            s.battery = combined_battery(&self.power, &self.capacities);
            s
        }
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

    /// "cpu-thermal" → "CPU", "gpu_thermal" → "GPU", "soc-thermal" → "SoC".
    fn zone_label(kind: &str) -> String {
        let base = kind.trim_end_matches("-thermal").trim_end_matches("_thermal");
        match base.to_ascii_lowercase().as_str() {
            "cpu" | "cpu0" => "CPU".into(),
            "gpu" => "GPU".into(),
            "soc" => "SoC".into(),
            "ddr" => "Memory".into(),
            _ => base.replace(['_', '-'], " "),
        }
    }

    /// The PC's own batteries and UPSes (`scope` "Device" is a mouse's or a
    /// headset's: those are peripherals).
    fn find_supplies(root: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = fs::read_dir(root.join("class/power_supply"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                matches!(text(&p.join("type")).as_deref(), Some("Battery" | "UPS"))
                    && text(&p.join("scope")).as_deref() != Some("Device")
                    && text(&p.join("present")).as_deref() != Some("0")
                    && (p.join("capacity").exists() || p.join("energy_now").exists() || p.join("charge_now").exists())
            })
            .collect();
        v.sort();
        v
    }

    /// One supply, and its full capacity (Wh or Ah, whichever it reports).
    pub(crate) fn supply(p: &Path) -> Option<(PowerSource, f64)> {
        let id = p.file_name()?.to_string_lossy().into_owned();
        let kind = if text(&p.join("type")).as_deref() == Some("UPS") { "ups" } else { "battery" };
        let (now, full) = match (num(&p.join("energy_now")), num(&p.join("energy_full"))) {
            (Some(n), Some(f)) => (Some(n), Some(f)),
            _ => (num(&p.join("charge_now")), num(&p.join("charge_full"))),
        };
        let pct = num(&p.join("capacity")).or_else(|| Some(now? / full.filter(|f| *f > 0.0)? * 100.0))? as f32;
        let status = text(&p.join("status")).unwrap_or_default();
        let charging = status == "Charging";
        // "Not charging" is a full (or charge-limited) battery on mains.
        let plugged = matches!(status.as_str(), "Charging" | "Full" | "Not charging");
        let power = num(&p.join("power_now"))
            .or_else(|| Some(num(&p.join("current_now"))? * num(&p.join("voltage_now"))? / 1e6))
            .map(|uw| (uw.abs() / 1e6) as f32)
            .filter(|w| *w > 0.05);
        // Minutes left: what the firmware says, else from charge and rate.
        let rate = if p.join("energy_now").exists() { num(&p.join("power_now")) } else { num(&p.join("current_now")) }.map(f64::abs).filter(|r| *r > 0.0);
        let minutes = if charging {
            num(&p.join("time_to_full_now")).map(|s| s / 60.0).or_else(|| Some((full? - now?).max(0.0) / rate? * 60.0))
        } else if status == "Discharging" {
            num(&p.join("time_to_empty_now")).map(|s| s / 60.0).or_else(|| Some(now? / rate? * 60.0))
        } else {
            None
        };
        let name = match (text(&p.join("manufacturer")), text(&p.join("model_name"))) {
            _ if kind == "battery" => if id.starts_with("BAT") { format!("Battery {}", id.trim_start_matches("BAT")) } else { "Battery".into() },
            (Some(m), Some(n)) if !n.is_empty() => format!("{m} {n}").trim().to_string(),
            (_, Some(n)) if !n.is_empty() => n,
            _ => "UPS".into(),
        };
        Some((
            PowerSource {
                id,
                name,
                kind: kind.into(),
                pct: pct.clamp(0.0, 100.0),
                charging,
                plugged,
                power_w: power,
                minutes: minutes.filter(|m| m.is_finite() && *m > 0.0 && *m < 100.0 * 60.0).map(|m| m.round() as u32),
            },
            full.unwrap_or(0.0),
        ))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::linux::gpu::tests::Tmp;

        fn bat(t: &Tmp, name: &str, now: &str, full: &str, status: &str, power: &str) {
            let d = format!("class/power_supply/{name}");
            t.put(&format!("{d}/type"), "Battery\n");
            t.put(&format!("{d}/present"), "1\n");
            t.put(&format!("{d}/status"), status);
            t.put(&format!("{d}/energy_now"), now);
            t.put(&format!("{d}/energy_full"), full);
            t.put(&format!("{d}/power_now"), power);
        }

        #[test]
        fn two_batteries_combine_by_capacity() {
            let t = Tmp::new("bat2");
            // A ThinkPad: a 24 Wh internal one, nearly empty, and a 72 Wh
            // external one at 75%.
            bat(&t, "BAT0", "2400000", "24000000", "Discharging", "0");
            bat(&t, "BAT1", "54000000", "72000000", "Discharging", "9000000");
            // A wireless mouse and the charger: not the PC's.
            t.put("class/power_supply/hidpp_battery_0/type", "Battery");
            t.put("class/power_supply/hidpp_battery_0/scope", "Device");
            t.put("class/power_supply/hidpp_battery_0/capacity", "40");
            t.put("class/power_supply/AC/type", "Mains");
            let mut c = Cache::at(t.0.clone());
            let s = c.read();
            assert_eq!(c.power.len(), 2);
            assert_eq!(c.power[0].name, "Battery 0");
            assert_eq!(c.power[0].pct, 10.0);
            assert_eq!(c.power[1].minutes, Some(360)); // 54 Wh at 9 W
            let b = s.battery.unwrap();
            assert!((b.pct - 58.75).abs() < 0.01, "{}", b.pct);
            assert!(!b.charging);
            assert_eq!(b.power_w, Some(9.0));
        }

        #[test]
        fn desktop_without_battery_and_a_ups() {
            let t = Tmp::new("ups");
            t.put("class/power_supply/AC/type", "Mains");
            let mut c = Cache::at(t.0.clone());
            assert_eq!(c.read().battery, None);
            assert!(c.power.is_empty());
            let t = Tmp::new("ups2");
            let d = "class/power_supply/ups0";
            t.put(&format!("{d}/type"), "UPS");
            t.put(&format!("{d}/capacity"), "100");
            t.put(&format!("{d}/status"), "Full");
            t.put(&format!("{d}/manufacturer"), "APC");
            t.put(&format!("{d}/model_name"), "Back-UPS 700");
            let mut c = Cache::at(t.0.clone());
            assert_eq!(c.read().battery, None, "a UPS isn't the PC's battery");
            assert_eq!(c.power.len(), 1);
            let u = &c.power[0];
            assert_eq!((u.kind.as_str(), u.name.as_str(), u.plugged, u.pct), ("ups", "APC Back-UPS 700", true, 100.0));
        }

        #[test]
        fn charge_based_battery_charging() {
            let t = Tmp::new("bat-charge");
            let d = "class/power_supply/BAT0";
            t.put(&format!("{d}/type"), "Battery");
            t.put(&format!("{d}/status"), "Charging");
            t.put(&format!("{d}/capacity"), "50");
            t.put(&format!("{d}/charge_now"), "2000000");
            t.put(&format!("{d}/charge_full"), "4000000");
            t.put(&format!("{d}/current_now"), "1000000");
            t.put(&format!("{d}/voltage_now"), "12000000");
            let mut c = Cache::at(t.0.clone());
            let b = c.read().battery.unwrap();
            assert!(b.charging);
            assert_eq!(b.power_w, Some(12.0));
            assert_eq!(c.power[0].minutes, Some(120)); // 2 Ah to go at 1 A
        }

        #[test]
        fn hwmon_sensors_and_a_sleeping_gpu() {
            let t = Tmp::new("hwmon");
            t.put("class/hwmon/hwmon0/name", "k10temp");
            t.put("class/hwmon/hwmon0/temp1_input", "55000");
            t.put("class/hwmon/hwmon0/temp1_label", "Tctl");
            t.put("class/hwmon/hwmon1/name", "nct6798");
            t.put("class/hwmon/hwmon1/fan2_input", "900");
            t.put("class/hwmon/hwmon1/fan2_label", "CPU fan");
            t.put("class/hwmon/hwmon2/name", "nvme");
            t.put("class/hwmon/hwmon2/temp1_input", "38000");
            t.put("class/hwmon/hwmon2/temp1_label", "Composite");
            t.put("class/hwmon/hwmon3/name", "amdgpu");
            t.put("class/hwmon/hwmon3/temp1_input", "50000");
            t.put("class/hwmon/hwmon3/temp1_label", "edge");
            t.put("class/hwmon/hwmon3/device/power/runtime_status", "suspended");
            // x86 thermal zones mirror hwmon: not added.
            t.put("class/thermal/thermal_zone0/type", "acpitz");
            t.put("class/thermal/thermal_zone0/temp", "40000");
            let mut c = Cache::at(t.0.clone());
            let s = c.read();
            let temps: Vec<(&str, &str)> = s.temps.iter().map(|r| (r.label.as_str(), r.group.as_str())).collect();
            assert_eq!(temps, [("Tctl", "cpu"), ("Composite", "disk")], "the sleeping GPU's hwmon isn't read");
            assert_eq!(s.fans[0].label, "CPU fan");
            assert_eq!(c.cpu_temp(), Some(55.0));
            t.put("class/hwmon/hwmon3/device/power/runtime_status", "active");
            assert_eq!(c.read().temps.len(), 3);
        }

        #[test]
        fn arm_board_thermal_zones() {
            let t = Tmp::new("thermal");
            t.put("class/thermal/thermal_zone0/type", "cpu-thermal");
            t.put("class/thermal/thermal_zone0/temp", "48300");
            t.put("class/thermal/thermal_zone1/type", "gpu-thermal");
            t.put("class/thermal/thermal_zone1/temp", "45000");
            let mut c = Cache::at(t.0.clone());
            let s = c.read();
            let temps: Vec<(&str, &str, f32)> = s.temps.iter().map(|r| (r.label.as_str(), r.group.as_str(), r.value)).collect();
            assert_eq!(temps, [("CPU", "cpu", 48.3), ("GPU", "gpu", 45.0)]);
            assert_eq!(c.cpu_temp(), Some(48.3));
            // A Pi with the hwmon cpu_thermal too: listed once.
            t.put("class/hwmon/hwmon0/name", "cpu_thermal");
            t.put("class/hwmon/hwmon0/temp1_input", "48300");
            let s = Cache::at(t.0.clone()).read();
            assert_eq!(s.temps.len(), 1, "{:?}", s.temps);
        }
    }
}

#[cfg(windows)]
pub(crate) mod windows {
    use super::*;
    use ::windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

    /// The PC's battery (Windows reports one, all packs together). None on
    /// desktops ("no system battery").
    pub fn power() -> Vec<PowerSource> {
        let mut s = SYSTEM_POWER_STATUS::default();
        // SAFETY: a plain out-struct.
        if unsafe { GetSystemPowerStatus(&mut s) }.is_err() {
            return Vec::new();
        }
        // BatteryFlag 128: no system battery; 255: unknown.
        if s.BatteryFlag & 128 != 0 || s.BatteryFlag == 255 || s.BatteryLifePercent > 100 {
            return Vec::new();
        }
        let plugged = s.ACLineStatus == 1;
        vec![PowerSource {
            id: "battery".into(),
            name: "Battery".into(),
            kind: "battery".into(),
            pct: s.BatteryLifePercent as f32,
            charging: s.BatteryFlag & 8 != 0,
            plugged,
            power_w: None,
            minutes: (!plugged && s.BatteryLifeTime != u32::MAX).then_some(s.BatteryLifeTime / 60),
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups() {
        assert_eq!(group_of("Package id 0", "coretemp"), "cpu");
        assert_eq!(group_of("Core 4", "coretemp"), "core");
        assert_eq!(group_of("Composite", "nvme"), "disk");
        assert_eq!(group_of("edge", "amdgpu"), "gpu");
        assert_eq!(group_of("Ambient", "dell_ddv"), "board");
        assert_eq!(group_of("cpu-thermal", "cpu-thermal"), "cpu");
    }

    #[test]
    fn pi_throttle_flags() {
        assert_eq!(parse_throttled("throttled=0x0\n"), Some(PiThrottle::default()));
        let t = parse_throttled("throttled=0x50005\n").unwrap();
        assert!(t.under_voltage_now && t.throttled_now && t.under_voltage_since_boot && t.throttled_since_boot);
        assert_eq!(parse_throttled("error"), None);
    }

    #[test]
    fn ups_isnt_in_the_battery() {
        let ups = PowerSource { kind: "ups".into(), pct: 100.0, plugged: true, ..Default::default() };
        assert_eq!(combined_battery(&[ups], &[0.0]), None);
    }
}

#[cfg(test)]
mod live {
    /// `cargo test -p mira-platform print_sensors -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn print_sensors() {
        let mut s = crate::stats::Sampler::new().unwrap();
        let t = std::time::Instant::now();
        println!("{:#?}", s.sensors());
        println!("{:#?}", s.hardware());
        println!("first read (finds the inputs): {:?}", t.elapsed());
        let t = std::time::Instant::now();
        let again = s.sensors();
        println!("next read: {:?} ({} temps)", t.elapsed(), again.temps.len());
    }
}
