//! Every GPU in the PC: integrated, discrete, several at once.
//!
//! Linux reads DRM / PCI sysfs: amdgpu (`gpu_busy_percent`, VRAM, hwmon
//! temperature / power / fan / clock), Intel i915 and xe (clock, and busy %
//! from the RC6 idle residency between two reads), NVIDIA through NVML
//! (`libnvidia-ml.so.1`, opened with `dlopen` when the driver has it) or
//! `nvidia-smi`, nouveau through hwmon, and ARM SoC GPUs (panfrost, lima,
//! v3d, msm…) through devfreq. A GPU whose PCI device is runtime-suspended
//! (a hybrid laptop's idle dGPU) is reported asleep and NOT read: reading
//! amdgpu's sysfs or asking NVML would power it up.
//!
//! Windows: DXGI lists the adapters (name, dedicated VRAM) and the PDH
//! "GPU Engine" / "GPU Adapter Memory" counters give load and VRAM in use.

use mira_proto::{Gpu, GpuInfo};

pub struct Gpus {
    #[cfg(target_os = "linux")]
    imp: crate::linux::gpu::Gpus,
    #[cfg(windows)]
    imp: crate::windows::gpu::Gpus,
}

impl Default for Gpus {
    fn default() -> Self {
        Self::new()
    }
}

impl Gpus {
    pub fn new() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            imp: crate::linux::gpu::Gpus::new(std::path::PathBuf::from("/sys")),
            #[cfg(windows)]
            imp: crate::windows::gpu::Gpus::new(),
        }
    }

    /// Reads every GPU now (cheap: sysfs reads, an NVML call every few
    /// seconds at most). Busy figures cover the time since the last read.
    pub fn read(&mut self) -> Vec<Gpu> {
        #[cfg(any(target_os = "linux", windows))]
        return self.imp.read();
        #[cfg(not(any(target_os = "linux", windows)))]
        Vec::new()
    }
}

/// The GPU older apps show (`Sensors::gpu`): the busiest awake discrete
/// one, else the first awake one.
pub fn primary(gpus: &[Gpu]) -> Option<GpuInfo> {
    let awake = || gpus.iter().filter(|g| !g.asleep);
    awake()
        .filter(|g| g.discrete)
        .max_by(|a, b| a.info.load_pct.unwrap_or(0.0).total_cmp(&b.info.load_pct.unwrap_or(0.0)))
        .or_else(|| awake().next())
        .map(|g| g.info.clone())
}

/// A GPU's marketing name from its pci.ids entry: "Navi 22 [Radeon RX
/// 6700/6700 XT…]" → "AMD Radeon RX 6700"; "Alder Lake-UP3 GT2 [Iris Xe
/// Graphics]" → "Intel Iris Xe Graphics".
pub fn pretty_name(vendor: &str, pci_name: &str) -> String {
    let inner = match (pci_name.find('['), pci_name.rfind(']')) {
        (Some(a), Some(b)) if b > a => &pci_name[a + 1..b],
        _ => pci_name,
    };
    // "Radeon RX 6700/6700 XT / 6800M": the first model is plenty.
    let first = inner.split('/').next().unwrap_or(inner).trim();
    let brand = match vendor {
        "amd" => "AMD",
        "intel" => "Intel",
        "nvidia" => "NVIDIA",
        _ => "",
    };
    if first.is_empty() {
        return vendor_name(vendor).to_string();
    }
    if brand.is_empty() || first.to_ascii_lowercase().starts_with(&brand.to_ascii_lowercase()) {
        first.to_string()
    } else {
        format!("{brand} {first}")
    }
}

pub fn vendor_name(vendor: &str) -> &'static str {
    match vendor {
        "amd" => "AMD GPU",
        "intel" => "Intel GPU",
        "nvidia" => "NVIDIA GPU",
        "arm" => "GPU",
        _ => "GPU",
    }
}

/// PCI vendor id → Mira's vendor name.
pub fn vendor_of(pci_vendor: &str) -> &'static str {
    match pci_vendor.trim().to_ascii_lowercase().as_str() {
        "0x1002" | "0x1022" => "amd",
        "0x8086" => "intel",
        "0x10de" => "nvidia",
        _ => "other",
    }
}

/// A device's name in a `pci.ids` file (vendor and device as 4 hex digits).
pub fn pci_ids_lookup(ids: &str, vendor: &str, device: &str) -> Option<String> {
    let (vendor, device) = (vendor.trim_start_matches("0x").to_ascii_lowercase(), device.trim_start_matches("0x").to_ascii_lowercase());
    let mut in_vendor = false;
    for l in ids.lines() {
        if l.starts_with('#') || l.is_empty() {
            continue;
        }
        if !l.starts_with('\t') {
            if in_vendor {
                return None; // past our vendor's devices
            }
            in_vendor = l.get(..4).is_some_and(|v| v.eq_ignore_ascii_case(&vendor));
            continue;
        }
        if in_vendor && !l.starts_with("\t\t") {
            let t = &l[1..];
            if t.get(..4).is_some_and(|d| d.eq_ignore_ascii_case(&device)) {
                return Some(t[4..].trim().to_string());
            }
        }
    }
    None
}

/// `nvidia-smi --query-gpu=index,name,utilization.gpu,temperature.gpu,
/// memory.used,memory.total,power.draw,clocks.gr --format=csv,noheader,nounits`:
/// one line per GPU. "[N/A]" fields are left out.
pub fn parse_nvidia_smi(out: &str) -> Vec<GpuInfo> {
    out.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|line| {
            let f: Vec<&str> = line.split(',').map(str::trim).collect();
            let n = |i: usize| f.get(i).and_then(|v| v.parse::<f64>().ok());
            let name = f.get(1)?.to_string();
            Some(GpuInfo {
                name,
                load_pct: n(2).map(|v| v as f32),
                temp_c: n(3).map(|v| v as f32),
                vram_used: n(4).map(|v| (v * 1048576.0) as u64),
                vram_total: n(5).map(|v| (v * 1048576.0) as u64),
                power_w: n(6).map(|v| v as f32),
                mhz: n(7).map(|v| v as f32),
            })
        })
        .collect()
}

/// Busy % from an idle-residency counter (ms) read twice `wall_ms` apart.
pub fn busy_from_idle(idle_before: u64, idle_now: u64, wall_ms: f64) -> Option<f32> {
    if wall_ms < 50.0 || idle_now < idle_before {
        return None;
    }
    let idle = (idle_now - idle_before) as f64 / wall_ms;
    Some((100.0 * (1.0 - idle)).clamp(0.0, 100.0) as f32)
}

/// The adapter LUID in a PDH GPU counter instance name
/// ("pid_1_luid_0x00000000_0x0000C3F2_phys_0_eng_3_engtype_3D") as
/// (high, low).
pub fn pdh_luid(instance: &str) -> Option<(i32, u32)> {
    let rest = &instance[instance.find("luid_0x")? + 7..];
    let (hi, rest) = rest.split_once("_0x")?;
    let lo: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    Some((u32::from_str_radix(hi, 16).ok()? as i32, u32::from_str_radix(&lo, 16).ok()?))
}

/// Per-adapter load from "GPU Engine(*)\Utilization Percentage" values,
/// the way Task Manager shows it: each engine's processes added up, and
/// the busiest engine is the GPU's figure.
pub fn pdh_loads(items: &[(String, f64)]) -> std::collections::HashMap<(i32, u32), f32> {
    let mut per_engine: std::collections::HashMap<((i32, u32), String), f64> = Default::default();
    for (name, v) in items {
        let Some(luid) = pdh_luid(name) else { continue };
        let eng = name.find("_phys_").map(|i| name[i..].split("_engtype_").next().unwrap_or_default().to_string()).unwrap_or_default();
        *per_engine.entry((luid, eng)).or_default() += v;
    }
    let mut out: std::collections::HashMap<(i32, u32), f32> = Default::default();
    for ((luid, _), v) in per_engine {
        let e = out.entry(luid).or_default();
        *e = e.max(v.clamp(0.0, 100.0) as f32);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdh_instances() {
        assert_eq!(pdh_luid("pid_1234_luid_0x00000000_0x0000C3F2_phys_0_eng_0_engtype_3D"), Some((0, 0xC3F2)));
        assert_eq!(pdh_luid("luid_0x00000000_0x0001D0A1_phys_0"), Some((0, 0x1D0A1)));
        assert_eq!(pdh_luid("_Total"), None);
        let items = [
            ("pid_1_luid_0x00000000_0x0000C3F2_phys_0_eng_0_engtype_3D".to_string(), 20.0),
            ("pid_2_luid_0x00000000_0x0000C3F2_phys_0_eng_0_engtype_3D".to_string(), 15.0),
            ("pid_2_luid_0x00000000_0x0000C3F2_phys_0_eng_4_engtype_VideoDecode".to_string(), 30.0),
            ("pid_9_luid_0x00000000_0x0000D000_phys_0_eng_0_engtype_3D".to_string(), 3.0),
        ];
        let l = pdh_loads(&items);
        assert_eq!(l[&(0, 0xC3F2)], 35.0);
        assert_eq!(l[&(0, 0xD000)], 3.0);
    }

    #[test]
    fn names_from_pci_ids() {
        let ids = "# comment\n1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\t73df  Navi 22 [Radeon RX 6700/6700 XT/6750 XT / 6800M/6850M XT]\n\t\t1002 0e36  sub\n10de  NVIDIA Corporation\n\t2520  GA106M [GeForce RTX 3060 Mobile / Max-Q]\n8086  Intel Corporation\n\t46a8  Alder Lake-UP3 GT2 [Iris Xe Graphics]\n";
        let amd = pci_ids_lookup(ids, "0x1002", "0x73df").unwrap();
        assert_eq!(pretty_name("amd", &amd), "AMD Radeon RX 6700");
        let nv = pci_ids_lookup(ids, "0x10de", "0x2520").unwrap();
        assert_eq!(pretty_name("nvidia", &nv), "NVIDIA GeForce RTX 3060 Mobile");
        let i = pci_ids_lookup(ids, "0x8086", "0x46A8").unwrap();
        assert_eq!(pretty_name("intel", &i), "Intel Iris Xe Graphics");
        assert_eq!(pci_ids_lookup(ids, "0x1002", "0x0e36"), None); // a subsystem line isn't a device
        assert_eq!(pci_ids_lookup(ids, "0x1234", "0x0001"), None);
    }

    #[test]
    fn nvidia_smi_csv() {
        let out = "0, NVIDIA GeForce RTX 3080, 37, 54, 1024, 10240, 85.50, 1710\n1, Tesla T4, [N/A], 40, 0, 15360, [N/A], 300\n";
        let g = parse_nvidia_smi(out);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].name, "NVIDIA GeForce RTX 3080");
        assert_eq!(g[0].load_pct, Some(37.0));
        assert_eq!(g[0].vram_total, Some(10240 * 1048576));
        assert_eq!(g[0].power_w, Some(85.5));
        assert_eq!(g[1].load_pct, None);
        assert_eq!(g[1].power_w, None);
        assert_eq!(g[1].mhz, Some(300.0));
    }

    #[test]
    fn idle_residency_to_busy() {
        assert_eq!(busy_from_idle(1000, 1750, 1000.0), Some(25.0));
        assert_eq!(busy_from_idle(1000, 2000, 1000.0), Some(0.0));
        assert_eq!(busy_from_idle(1000, 900, 1000.0), None); // counter reset
    }

    fn g(id: &str, discrete: bool, asleep: bool, load: f32) -> Gpu {
        Gpu { id: id.into(), discrete, asleep, info: GpuInfo { name: id.into(), load_pct: Some(load), ..Default::default() }, ..Default::default() }
    }

    #[test]
    fn primary_prefers_an_awake_dgpu() {
        assert_eq!(primary(&[g("igpu", false, false, 10.0), g("dgpu", true, false, 5.0)]).unwrap().name, "dgpu");
        // The dGPU sleeps: the iGPU it is.
        assert_eq!(primary(&[g("igpu", false, false, 10.0), g("dgpu", true, true, 0.0)]).unwrap().name, "igpu");
        assert_eq!(primary(&[g("dgpu", true, true, 0.0)]), None);
    }
}
