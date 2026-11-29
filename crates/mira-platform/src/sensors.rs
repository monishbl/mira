//! Hardware sensors: temperatures, fans, GPU and battery. Linux reads
//! hwmon / DRM / power_supply directly (and `nvidia-smi` when it's there);
//! other systems get what `sysinfo` reports.

use mira_proto::{Reading, Sensors};
#[cfg(target_os = "linux")]
use mira_proto::{Battery, GpuInfo};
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
    /// nvidia-smi is a process start each time: not more often than this.
    const NVIDIA_EVERY: Duration = Duration::from_secs(5);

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
    }

    impl Input {
        fn refresh(&mut self, now: Instant) {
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

    enum GpuSrc {
        Amd { dev: PathBuf, hw: Option<PathBuf> },
        Intel { card: PathBuf },
        None,
    }

    /// Where the readings live, found once (listing /sys/class/hwmon and
    /// reading every label on each refresh was most of the cost), plus the
    /// last value of each slow input.
    pub struct Cache {
        inputs: Vec<Input>,
        found_at: Option<Instant>,
        gpu: GpuSrc,
        battery: Option<PathBuf>,
        /// None: not tried yet; Some(false): no nvidia-smi on this PC.
        nvidia_ok: Option<bool>,
        nvidia_at: Option<Instant>,
        nvidia_last: Option<GpuInfo>,
    }

    impl Default for Cache {
        fn default() -> Self {
            Self { inputs: Vec::new(), found_at: None, gpu: GpuSrc::None, battery: None, nvidia_ok: None, nvidia_at: None, nvidia_last: None }
        }
    }

    impl Cache {
        fn discover(&mut self, now: Instant) {
            // Keep what's known about slow inputs across re-listing, so a
            // rediscovery doesn't read them all again.
            let old: std::collections::HashMap<PathBuf, (bool, Option<f64>, Option<Instant>)> =
                self.inputs.drain(..).map(|i| (i.path, (i.slow, i.value, i.read_at))).collect();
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
                        });
                    }
                }
            }
            self.gpu = find_gpu();
            self.battery = find_battery();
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
                    l.contains("package") || l.contains("tctl") || l.contains("tdie") || l.contains("cpu")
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
            s.gpu = self.gpu();
            s.battery = self.battery.as_deref().and_then(battery);
            if s.battery.is_none() && self.battery.is_some() {
                self.battery = None; // gone: look again on the next listing
            }
            if let Some(g) = &mut s.gpu
                && g.temp_c.is_none()
            {
                g.temp_c = s.temps.iter().filter(|t| t.group == "gpu").map(|t| t.value).reduce(f32::max);
            }
            s
        }

        fn gpu(&mut self) -> Option<GpuInfo> {
            // NVIDIA (proprietary driver): nvidia-smi has everything. It's
            // a child process: skip it where it isn't installed, and don't
            // start it more often than NVIDIA_EVERY.
            if self.nvidia_ok != Some(false) {
                let due = self.nvidia_at.is_none_or(|t| t.elapsed() >= NVIDIA_EVERY);
                if due {
                    self.nvidia_at = Some(Instant::now());
                    match nvidia() {
                        Err(()) => self.nvidia_ok = Some(false),
                        Ok(g) => {
                            self.nvidia_ok = Some(true);
                            self.nvidia_last = g;
                        }
                    }
                }
                if let Some(g) = &self.nvidia_last {
                    return Some(g.clone());
                }
            }
            match &self.gpu {
                GpuSrc::Amd { dev, hw } => Some(GpuInfo {
                    name: "AMD GPU".into(),
                    load_pct: num(&dev.join("gpu_busy_percent")).map(|v| v as f32),
                    vram_used: num(&dev.join("mem_info_vram_used")).map(|v| v as u64),
                    vram_total: num(&dev.join("mem_info_vram_total")).map(|v| v as u64),
                    temp_c: hw.as_ref().and_then(|h| num(&h.join("temp1_input"))).map(|v| (v / 1000.0) as f32),
                    power_w: hw.as_ref().and_then(|h| num(&h.join("power1_average")).or_else(|| num(&h.join("power1_input")))).map(|v| (v / 1e6) as f32),
                    mhz: None,
                }),
                GpuSrc::Intel { card } => {
                    let mhz = num(&card.join("gt_act_freq_mhz")).or_else(|| num(&card.join("gt/gt0/rps_act_freq_mhz")));
                    Some(GpuInfo { name: "Intel GPU".into(), mhz: mhz.map(|v| v as f32), ..Default::default() })
                }
                GpuSrc::None => None,
            }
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

    fn find_gpu() -> GpuSrc {
        let Ok(dir) = fs::read_dir("/sys/class/drm") else { return GpuSrc::None };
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
                    return GpuSrc::Amd { dev, hw };
                }
                Some("0x8086") => return GpuSrc::Intel { card },
                _ => {}
            }
        }
        GpuSrc::None
    }

    /// Err: nvidia-smi isn't there (don't try again). Ok(None): it ran
    /// but reported nothing usable.
    fn nvidia() -> Result<Option<GpuInfo>, ()> {
        let out = match std::process::Command::new("nvidia-smi")
            .args(["--query-gpu=name,utilization.gpu,temperature.gpu,memory.used,memory.total,power.draw,clocks.gr", "--format=csv,noheader,nounits"])
            .output()
        {
            Ok(o) => o,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(()),
            Err(_) => return Ok(None),
        };
        if !out.status.success() {
            return Ok(None);
        }
        let parse = || {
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
        };
        Ok(parse())
    }

    fn find_battery() -> Option<PathBuf> {
        let dir = fs::read_dir("/sys/class/power_supply").ok()?;
        dir.flatten().map(|e| e.path()).find(|p| {
            text(&p.join("type")).as_deref() == Some("Battery") && text(&p.join("scope")).as_deref() != Some("Device") && p.join("capacity").exists()
        })
    }

    fn battery(p: &Path) -> Option<Battery> {
        let pct = num(&p.join("capacity"))? as f32;
        let status = text(&p.join("status")).unwrap_or_default();
        let power = num(&p.join("power_now"))
            .or_else(|| Some(num(&p.join("current_now"))? * num(&p.join("voltage_now"))? / 1e6))
            .map(|uw| (uw / 1e6) as f32)
            .filter(|w| *w > 0.0);
        Some(Battery { pct, charging: status == "Charging" || status == "Full", power_w: power })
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
        let t = std::time::Instant::now();
        println!("{:#?}", s.sensors());
        println!("first read (finds the inputs): {:?}", t.elapsed());
        let t = std::time::Instant::now();
        let again = s.sensors();
        println!("next read: {:?} ({} temps)", t.elapsed(), again.temps.len());
    }
}
