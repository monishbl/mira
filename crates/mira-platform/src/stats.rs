//! System stats (D3). Cross-platform through `sysinfo`.

use mira_proto::{DiskStat, SysStats};
use std::collections::HashSet;
use std::time::Instant;
#[cfg(not(target_os = "linux"))]
use sysinfo::Components;
use sysinfo::{Disks, Networks, System};

/// Total memory in bytes (0 when unknown).
pub fn total_memory() -> u64 {
    System::new().map(|mut s| {
        s.refresh_memory();
        s.total_memory()
    }).unwrap_or(0)
}

pub struct Sampler {
    sys: System,
    networks: Networks,
    disks: Disks,
    #[cfg(not(target_os = "linux"))]
    components: Components,
    /// Linux reads hwmon itself, finding the inputs once and reading slow
    /// (firmware) ones rarely; sysinfo's Components re-reads every input
    /// and label on each refresh.
    #[cfg(target_os = "linux")]
    sensors: crate::sensors::linux::Cache,
    last: Instant,
    /// Disks and sensors change slowly: refresh them every 10th sample.
    n: u32,
    #[cfg(target_os = "linux")]
    cpu_temp: Option<f32>,
    gpus: crate::gpu::Gpus,
    /// What the last [Sampler::sensors] found beyond `Sensors`.
    last_gpus: Vec<mira_proto::Gpu>,
    last_power: Vec<mira_proto::PowerSource>,
}

impl Sampler {
    pub fn new() -> crate::Result<Self> {
        let e = crate::PlatformError::other;
        let mut sys = System::new().map_err(e)?;
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        Ok(Self {
            sys,
            networks: Networks::new_with_refreshed_list().map_err(e)?,
            disks: Disks::new_with_refreshed_list().map_err(e)?,
            #[cfg(not(target_os = "linux"))]
            components: Components::new_with_refreshed_list().map_err(e)?,
            #[cfg(target_os = "linux")]
            sensors: Default::default(),
            last: Instant::now(),
            n: 0,
            #[cfg(target_os = "linux")]
            cpu_temp: None,
            gpus: crate::gpu::Gpus::new(),
            last_gpus: Vec::new(),
            last_power: Vec::new(),
        })
    }

    /// Call about once a second; CPU and network figures cover the time
    /// since the previous call.
    pub fn sample(&mut self) -> SysStats {
        let elapsed = self.last.elapsed().as_secs_f64().max(0.001);
        self.last = Instant::now();
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        self.networks.refresh(true);
        let slow_turn = self.n.is_multiple_of(10);
        if slow_turn {
            self.disks.refresh(true);
            #[cfg(not(target_os = "linux"))]
            self.components.refresh(true);
            #[cfg(target_os = "linux")]
            {
                self.cpu_temp = self.sensors.cpu_temp();
            }
        }
        self.n = self.n.wrapping_add(1);

        let (rx, tx) = self
            .networks
            .iter()
            .filter(|(name, _)| !is_virtual_iface(&name.to_string_lossy()))
            .fold((0u64, 0u64), |(r, t), (_, d)| {
                (r + d.received(), t + d.transmitted())
            });

        // btrfs/zfs show one disk under many mounts: keep the first per device.
        let mut seen = HashSet::new();
        let disks = self
            .disks
            .iter()
            .filter(|d| d.total_space() > 1 << 30)
            .filter(|d| seen.insert(d.name().to_os_string()))
            .map(|d| DiskStat {
                mount: d.mount_point().to_string_lossy().into_owned(),
                used: d.total_space() - d.available_space(),
                total: d.total_space(),
            })
            .collect();

        #[cfg(target_os = "linux")]
        let cpu_temp_c = self.cpu_temp;
        #[cfg(not(target_os = "linux"))]
        let cpu_temp_c = self
            .components
            .iter()
            .filter(|c| {
                let l = c.label().to_ascii_lowercase();
                l.contains("package")
                    || l.contains("tctl")
                    || l.contains("tdie")
                    || l.contains("cpu")
            })
            .filter_map(|c| c.temperature())
            .reduce(f32::max);

        SysStats {
            cpu_pct: self.sys.global_cpu_usage(),
            per_core_pct: self.sys.cpus().iter().map(|c| c.usage()).collect(),
            mem_used: self.sys.used_memory(),
            mem_total: self.sys.total_memory(),
            swap_used: self.sys.used_swap(),
            swap_total: self.sys.total_swap(),
            cpu_temp_c,
            net_rx_bps: (rx as f64 / elapsed) as u64,
            net_tx_bps: (tx as f64 / elapsed) as u64,
            disks,
            uptime_s: System::uptime().unwrap_or(0),
        }
    }
}

impl Sampler {
    /// Hardware sensors (temperatures, fans, GPU, battery). Also reads
    /// every GPU and power source, for [Sampler::hardware].
    pub fn sensors(&mut self) -> mira_proto::Sensors {
        #[cfg(not(target_os = "linux"))]
        self.components.refresh(true);
        self.sys.refresh_cpu_frequency();
        let cpus = self.sys.cpus();
        let mhz = if cpus.is_empty() { None } else { Some(cpus.iter().map(|c| c.frequency() as f32).sum::<f32>() / cpus.len() as f32) };
        let mhz = mhz.filter(|m| *m > 0.0);
        #[cfg(target_os = "linux")]
        let mut s = mira_proto::Sensors { cpu_mhz: mhz, ..self.sensors.read() };
        #[cfg(target_os = "linux")]
        {
            self.last_power = self.sensors.power.clone();
        }
        #[cfg(not(target_os = "linux"))]
        let mut s = crate::sensors::read(&self.components, mhz);
        #[cfg(windows)]
        {
            self.last_power = crate::sensors::windows::power();
            s.battery = crate::sensors::combined_battery(&self.last_power, &[]);
            // HWiNFO running with shared memory on: its temperatures and fans
            // (Windows has no sensor API of its own).
            if let Some((temps, fans)) = crate::hwinfo::read() {
                if !temps.is_empty() {
                    s.temps = temps;
                }
                s.fans = fans;
            }
        }
        self.last_gpus = self.gpus.read();
        s.gpu = crate::gpu::primary(&self.last_gpus);
        if let Some(g) = &mut s.gpu
            && g.temp_c.is_none()
        {
            g.temp_c = s.temps.iter().filter(|t| t.group == "gpu").map(|t| t.value).reduce(f32::max);
        }
        s
    }

    /// Every GPU and battery / UPS, as of the last [Sampler::sensors].
    pub fn hardware(&self) -> mira_proto::Hardware {
        mira_proto::Hardware { gpus: self.last_gpus.clone(), power: self.last_power.clone(), lite: false }
    }

    /// CPU model, physical cores and logical CPUs, total memory (bytes).
    pub fn machine(&self) -> (String, usize, usize, u64) {
        let model = self.sys.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default();
        let threads = self.sys.cpus().len();
        (model, System::physical_core_count().unwrap_or(threads), threads, self.sys.total_memory())
    }
}

fn is_virtual_iface(name: &str) -> bool {
    name == "lo"
        || [
            "docker",
            "veth",
            "br-",
            "virbr",
            "tailscale",
            "vEthernet",
            "Loopback",
        ]
        .iter()
        .any(|p| name.starts_with(p))
}
