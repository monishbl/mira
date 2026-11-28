//! System stats (D3). Cross-platform through `sysinfo`.

use mira_proto::{DiskStat, SysStats};
use std::collections::HashSet;
use std::time::Instant;
use sysinfo::{Components, Disks, Networks, System};

pub struct Sampler {
    sys: System,
    networks: Networks,
    disks: Disks,
    components: Components,
    last: Instant,
    /// Disks and sensors change slowly: refresh them every 10th sample.
    n: u32,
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
            components: Components::new_with_refreshed_list().map_err(e)?,
            last: Instant::now(),
            n: 0,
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
        if self.n.is_multiple_of(10) {
            self.disks.refresh(true);
            self.components.refresh(true);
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
    /// Hardware sensors (temperatures, fans, GPU, battery).
    pub fn sensors(&mut self) -> mira_proto::Sensors {
        self.components.refresh(true);
        self.sys.refresh_cpu_frequency();
        let cpus = self.sys.cpus();
        let mhz = if cpus.is_empty() { None } else { Some(cpus.iter().map(|c| c.frequency() as f32).sum::<f32>() / cpus.len() as f32) };
        crate::sensors::read(&self.components, mhz.filter(|m| *m > 0.0))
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
