//! See `crate::gpu`. Everything is read relative to a sysfs root so the
//! tests can run on fixture trees.

use crate::gpu::{busy_from_idle, pci_ids_lookup, pretty_name, vendor_name, vendor_of};
use mira_proto::{Gpu, GpuInfo};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn num(p: &Path) -> Option<f64> {
    fs::read_to_string(p).ok()?.trim().parse().ok()
}
fn text(p: &Path) -> Option<String> {
    Some(fs::read_to_string(p).ok()?.trim().to_string())
}
fn first_existing(paths: &[PathBuf]) -> Option<PathBuf> {
    paths.iter().find(|p| p.exists()).cloned()
}

/// Re-list cards now and then (eGPU plugged in, a driver loaded later).
const REDISCOVER: Duration = Duration::from_secs(300);
/// NVML / nvidia-smi: not more often than this.
const NVIDIA_EVERY: Duration = Duration::from_secs(5);

/// Display drivers that aren't a GPU worth showing (firmware framebuffers,
/// USB / virtual displays).
const NOT_GPUS: &[&str] = &["simpledrm", "efidrm", "vesadrm", "ofdrm", "vkms", "evdi", "udl", "gm12u320", "gud", "bochs", "vboxvideo", "vmwgfx", "qxl", "virtio_gpu", "virtio-pci", "cirrus", "hyperv_drm"];

#[derive(Debug)]
struct Card {
    id: String,
    dev: PathBuf,
    vendor: &'static str,
    driver: String,
    name: String,
    discrete: bool,
    hwmon: Option<PathBuf>,
    idle_ms: Option<PathBuf>,
    freq_mhz: Option<PathBuf>,
    /// devfreq `cur_freq` (Hz), for SoC GPUs.
    devfreq: Option<PathBuf>,
    last_idle: Option<(u64, Instant)>,
    last_energy: Option<(f64, Instant)>,
}

pub struct Gpus {
    root: PathBuf,
    cards: Vec<Card>,
    found_at: Option<Instant>,
    names: HashMap<(String, String), String>,
    nvidia_at: Option<Instant>,
    nvidia_last: Vec<GpuInfo>,
    /// nvidia-smi isn't installed (don't try again).
    no_smi: bool,
}

impl Gpus {
    pub fn new(root: PathBuf) -> Self {
        Self { root, cards: Vec::new(), found_at: None, names: HashMap::new(), nvidia_at: None, nvidia_last: Vec::new(), no_smi: false }
    }

    pub fn read(&mut self) -> Vec<Gpu> {
        let now = Instant::now();
        if self.found_at.is_none_or(|t| now.duration_since(t) >= REDISCOVER) {
            self.discover();
            self.found_at = Some(now);
        }
        // The proprietary NVIDIA driver: one NVML pass for all of them, and
        // none at all while any of them sleeps (it would wake it).
        let nv: Vec<usize> = (0..self.cards.len()).filter(|&i| self.cards[i].vendor == "nvidia" && self.cards[i].driver == "nvidia").collect();
        let nv_asleep = nv.iter().any(|&i| asleep(&self.cards[i].dev));
        if !nv.is_empty() && !nv_asleep && self.nvidia_at.is_none_or(|t| t.elapsed() >= NVIDIA_EVERY) {
            self.nvidia_at = Some(now);
            self.nvidia_last = self.query_nvidia();
        }
        let mut out = Vec::new();
        for (i, c) in self.cards.iter_mut().enumerate() {
            let mut g = Gpu { id: c.id.clone(), vendor: c.vendor.into(), discrete: c.discrete, ..Default::default() };
            g.info.name = c.name.clone();
            if asleep(&c.dev) {
                g.asleep = true;
                c.last_idle = None;
                c.last_energy = None;
                out.push(g);
                continue;
            }
            if let Some(k) = nv.iter().position(|&j| j == i) {
                if !nv_asleep && let Some(info) = self.nvidia_last.get(k) {
                    let name = std::mem::take(&mut g.info.name);
                    g.info = info.clone();
                    if g.info.name.is_empty() {
                        g.info.name = name;
                    }
                }
                out.push(g);
                continue;
            }
            read_sysfs(c, &mut g, now);
            out.push(g);
        }
        out
    }

    fn query_nvidia(&mut self) -> Vec<GpuInfo> {
        if let Some(v) = super::nvml::read() {
            return v;
        }
        if self.no_smi {
            return Vec::new();
        }
        match std::process::Command::new("nvidia-smi")
            .args(["--query-gpu=index,name,utilization.gpu,temperature.gpu,memory.used,memory.total,power.draw,clocks.gr", "--format=csv,noheader,nounits"])
            .stdin(std::process::Stdio::null())
            .output()
        {
            Ok(o) if o.status.success() => crate::gpu::parse_nvidia_smi(&String::from_utf8_lossy(&o.stdout)),
            Ok(_) => Vec::new(),
            Err(e) => {
                if e.kind() == std::io::ErrorKind::NotFound {
                    self.no_smi = true;
                }
                Vec::new()
            }
        }
    }

    fn discover(&mut self) {
        type Last = (Option<(u64, Instant)>, Option<(f64, Instant)>);
        let old: HashMap<String, Last> = self.cards.drain(..).map(|c| (c.id, (c.last_idle, c.last_energy))).collect();
        let mut seen = std::collections::HashSet::new();
        let mut cards = Vec::new();
        let drm = self.root.join("class/drm");
        let mut names: Vec<PathBuf> = fs::read_dir(&drm)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().is_some_and(|n| {
                let n = n.to_string_lossy();
                n.starts_with("card") && !n.contains('-')
            }))
            .collect();
        names.sort_by_key(|p| {
            let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            n.trim_start_matches("card").parse::<u32>().unwrap_or(u32::MAX)
        });
        for card in names {
            let dev = card.join("device");
            let key = slot(&dev).unwrap_or_else(|| fs::canonicalize(&dev).unwrap_or(dev.clone()).to_string_lossy().into_owned());
            if !seen.insert(key) {
                continue;
            }
            let id = card.file_name().unwrap_or_default().to_string_lossy().into_owned();
            if let Some(c) = self.card(id, Some(card), dev) {
                cards.push(c);
            }
        }
        // Display controllers with no DRM card.
        let pci = self.root.join("bus/pci/devices");
        let mut devs: Vec<PathBuf> = fs::read_dir(&pci).into_iter().flatten().flatten().map(|e| e.path()).collect();
        devs.sort();
        for dev in devs {
            if !text(&dev.join("class")).is_some_and(|c| c.starts_with("0x03")) {
                continue;
            }
            let key = slot(&dev).unwrap_or_else(|| dev.file_name().unwrap_or_default().to_string_lossy().into_owned());
            if !seen.insert(key.clone()) {
                continue;
            }
            if let Some(c) = self.card(format!("pci:{key}"), None, dev) {
                cards.push(c);
            }
        }
        // Discrete or integrated, once all are known.
        let multi = cards.len() > 1;
        for c in &mut cards {
            let device = text(&c.dev.join("device")).unwrap_or_default().to_ascii_lowercase();
            let boot_vga = text(&c.dev.join("boot_vga")).as_deref() == Some("1");
            c.discrete = match c.vendor {
                "nvidia" => true,
                // Arc / Battlemage cards.
                "intel" => device.starts_with("0x56") || device.starts_with("0xe2"),
                // APUs carve out little VRAM (read only while awake:
                // amdgpu's files wake a sleeping card); a sleeping one, or
                // one whose VRAM isn't known, by which one the firmware
                // booted on.
                "amd" => match (asleep(&c.dev), num(&c.dev.join("mem_info_vram_total"))) {
                    (false, Some(v)) => v > 2.5 * (1u64 << 30) as f64,
                    _ => !multi || !boot_vga,
                },
                _ => false,
            };
            if let Some((idle, energy)) = old.get(&c.id) {
                c.last_idle = *idle;
                c.last_energy = *energy;
            }
        }
        self.cards = cards;
    }

    fn card(&mut self, id: String, card: Option<PathBuf>, dev: PathBuf) -> Option<Card> {
        let driver = fs::read_link(dev.join("driver")).ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
        if NOT_GPUS.contains(&driver.as_str()) {
            return None;
        }
        let pci_vendor = text(&dev.join("vendor"));
        let vendor = match (pci_vendor.as_deref().map(vendor_of), driver.as_str()) {
            (Some(v), _) if v != "other" => v,
            (_, "panfrost" | "panthor" | "lima") => "arm",
            (_, "amdgpu" | "radeon") => "amd",
            (_, "i915" | "xe") => "intel",
            (_, "nvidia" | "nouveau") => "nvidia",
            _ => "other",
        };
        let name = match (&pci_vendor, text(&dev.join("device"))) {
            (Some(v), Some(d)) => {
                let key = (v.clone(), d.clone());
                if let Some(n) = self.names.get(&key) {
                    n.clone()
                } else {
                    let n = pci_name(&self.root, v, &d).map(|n| pretty_name(vendor, &n)).unwrap_or_else(|| vendor_name(vendor).to_string());
                    self.names.insert(key, n.clone());
                    n
                }
            }
            _ => match driver.as_str() {
                "panfrost" | "panthor" => "Mali GPU".into(),
                "lima" => "Mali-400 GPU".into(),
                "v3d" | "vc4" => "VideoCore GPU".into(),
                "msm" => "Adreno GPU".into(),
                "etnaviv" => "Vivante GPU".into(),
                "" => vendor_name(vendor).into(),
                d => format!("{d} GPU"),
            },
        };
        let hwmon = fs::read_dir(dev.join("hwmon")).ok().and_then(|d| {
            let mut v: Vec<PathBuf> = d.flatten().map(|e| e.path()).collect();
            v.sort();
            v.into_iter().next()
        });
        let c = card.clone().unwrap_or_else(|| dev.clone());
        let idle_ms = first_existing(&[c.join("gt/gt0/rc6_residency_ms"), c.join("power/rc6_residency_ms"), dev.join("tile0/gt0/gtidle/idle_residency_ms")]);
        let freq_mhz = first_existing(&[c.join("gt_act_freq_mhz"), c.join("gt/gt0/rps_act_freq_mhz"), dev.join("tile0/gt0/freq0/act_freq")]);
        let devfreq = fs::read_dir(dev.join("devfreq")).ok().and_then(|d| d.flatten().map(|e| e.path().join("cur_freq")).find(|p| p.exists()));
        Some(Card { id, dev, vendor, driver, name, discrete: false, hwmon, idle_ms, freq_mhz, devfreq, last_idle: None, last_energy: None })
    }
}

/// Runtime PM says the device is powered down: don't touch it.
fn asleep(dev: &Path) -> bool {
    text(&dev.join("power/runtime_status")).as_deref() == Some("suspended")
}

/// "0000:01:00.0" from the device's uevent.
fn slot(dev: &Path) -> Option<String> {
    text(&dev.join("uevent"))?.lines().find_map(|l| l.strip_prefix("PCI_SLOT_NAME=").map(str::to_string))
}

fn pci_name(root: &Path, vendor: &str, device: &str) -> Option<String> {
    // The fixture root's own copy first (tests), then the system's.
    let candidates = [root.join("pci.ids"), "/usr/share/hwdata/pci.ids".into(), "/usr/share/misc/pci.ids".into(), "/usr/share/pci.ids".into()];
    let ids = candidates.iter().find_map(|p| fs::read_to_string(p).ok())?;
    pci_ids_lookup(&ids, vendor, device)
}

fn read_sysfs(c: &mut Card, g: &mut Gpu, now: Instant) {
    let dev = &c.dev;
    let hw = c.hwmon.as_deref();
    let hnum = |f: &str| hw.and_then(|h| num(&h.join(f)));
    let i = &mut g.info;
    if c.vendor == "amd" {
        i.load_pct = num(&dev.join("gpu_busy_percent")).map(|v| v as f32);
        i.vram_used = num(&dev.join("mem_info_vram_used")).map(|v| v as u64);
        i.vram_total = num(&dev.join("mem_info_vram_total")).map(|v| v as u64);
    }
    if let Some(p) = &c.idle_ms
        && let Some(idle) = num(p).map(|v| v as u64)
    {
        if let Some((before, at)) = c.last_idle {
            i.load_pct = busy_from_idle(before, idle, now.duration_since(at).as_secs_f64() * 1000.0);
        }
        c.last_idle = Some((idle, now));
    }
    i.mhz = c
        .freq_mhz
        .as_deref()
        .and_then(num)
        .or_else(|| hnum("freq1_input").map(|hz| hz / 1e6))
        .or_else(|| c.devfreq.as_deref().and_then(num).map(|hz| hz / 1e6))
        .map(|v| v as f32);
    i.temp_c = hnum("temp1_input").map(|v| (v / 1000.0) as f32).filter(|t| (1.0..150.0).contains(t));
    i.power_w = hnum("power1_average").or_else(|| hnum("power1_input")).map(|uw| (uw / 1e6) as f32);
    if i.power_w.is_none()
        && let Some(uj) = hnum("energy1_input")
    {
        if let Some((before, at)) = c.last_energy {
            let s = now.duration_since(at).as_secs_f64();
            if s > 0.05 && uj >= before {
                i.power_w = Some(((uj - before) / 1e6 / s) as f32);
            }
        }
        c.last_energy = Some((uj, now));
    }
    g.fan_rpm = hnum("fan1_input").map(|v| v as f32).filter(|v| *v > 0.0 || c.vendor != "intel");
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A fresh directory under the system temp dir (removed on drop).
    pub struct Tmp(pub PathBuf);
    impl Tmp {
        pub fn new(tag: &str) -> Self {
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("mira-test-{tag}-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        pub fn put(&self, rel: &str, body: &str) {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
        }
        pub fn link(&self, rel: &str, to: &str) {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(to, p).unwrap();
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const IDS: &str = "1002  AMD\n\t73df  Navi 22 [Radeon RX 6700/6700 XT]\n\t1681  Rembrandt [Radeon 680M]\n8086  Intel Corporation\n\t46a8  Alder Lake-UP3 GT2 [Iris Xe Graphics]\n10de  NVIDIA Corporation\n\t2520  GA106M [GeForce RTX 3060 Mobile / Max-Q]\n";

    fn amd(t: &Tmp, card: &str, slot: &str, device: &str, boot_vga: &str, status: &str) {
        let d = format!("class/drm/{card}/device");
        t.put(&format!("{d}/vendor"), "0x1002\n");
        t.put(&format!("{d}/device"), &format!("{device}\n"));
        t.put(&format!("{d}/boot_vga"), boot_vga);
        t.put(&format!("{d}/uevent"), &format!("DRIVER=amdgpu\nPCI_SLOT_NAME={slot}\n"));
        t.link(&format!("{d}/driver"), "../../bus/pci/drivers/amdgpu");
        t.put(&format!("{d}/power/runtime_status"), status);
        t.put(&format!("{d}/gpu_busy_percent"), "42\n");
        t.put(&format!("{d}/mem_info_vram_used"), "1073741824\n");
        t.put(&format!("{d}/mem_info_vram_total"), "12884901888\n");
        t.put(&format!("{d}/hwmon/hwmon5/temp1_input"), "61000\n");
        t.put(&format!("{d}/hwmon/hwmon5/power1_average"), "45000000\n");
        t.put(&format!("{d}/hwmon/hwmon5/fan1_input"), "1100\n");
        t.put(&format!("{d}/hwmon/hwmon5/freq1_input"), "2100000000\n");
    }

    fn intel(t: &Tmp, card: &str) {
        let d = format!("class/drm/{card}");
        t.put(&format!("{d}/device/vendor"), "0x8086\n");
        t.put(&format!("{d}/device/device"), "0x46a8\n");
        t.put(&format!("{d}/device/boot_vga"), "1");
        t.put(&format!("{d}/device/uevent"), "DRIVER=i915\nPCI_SLOT_NAME=0000:00:02.0\n");
        t.link(&format!("{d}/device/driver"), "../../bus/pci/drivers/i915");
        t.put(&format!("{d}/device/power/runtime_status"), "active");
        t.put(&format!("{d}/gt_act_freq_mhz"), "1250\n");
        t.put(&format!("{d}/gt/gt0/rc6_residency_ms"), "1000\n");
    }

    #[test]
    fn hybrid_laptop_leaves_the_sleeping_dgpu_alone() {
        let t = Tmp::new("gpu-hybrid");
        t.put("pci.ids", IDS);
        intel(&t, "card1");
        amd(&t, "card0", "0000:03:00.0", "0x73df", "0", "suspended");
        // The connector entries aren't cards.
        t.put("class/drm/card1-eDP-1/status", "connected");
        let mut g = Gpus::new(t.0.clone());
        let v = g.read();
        assert_eq!(v.len(), 2);
        let (d, i) = (&v[0], &v[1]);
        assert_eq!((d.id.as_str(), d.vendor.as_str(), d.discrete, d.asleep), ("card0", "amd", true, true));
        assert_eq!(d.info.name, "AMD Radeon RX 6700");
        assert_eq!(d.info.load_pct, None, "nothing read from a sleeping card");
        assert_eq!((i.id.as_str(), i.vendor.as_str(), i.discrete, i.asleep), ("card1", "intel", false, false));
        assert_eq!(i.info.name, "Intel Iris Xe Graphics");
        assert_eq!(i.info.mhz, Some(1250.0));
        assert_eq!(i.info.load_pct, None, "busy needs two reads");
        // 600 ms of RC6 in (at least) the time since: some busy figure.
        std::thread::sleep(Duration::from_millis(80));
        t.put("class/drm/card1/gt/gt0/rc6_residency_ms", "1040\n");
        let v = g.read();
        assert!(v[1].info.load_pct.is_some());
        assert_eq!(crate::gpu::primary(&v).unwrap().name, "Intel Iris Xe Graphics");
    }

    #[test]
    fn awake_amd_reads_everything() {
        let t = Tmp::new("gpu-amd");
        t.put("pci.ids", IDS);
        amd(&t, "card0", "0000:03:00.0", "0x73df", "1", "active");
        let v = Gpus::new(t.0.clone()).read();
        assert_eq!(v.len(), 1);
        let g = &v[0];
        assert!(g.discrete, "12 GB of VRAM: a graphics card");
        assert_eq!(g.info.load_pct, Some(42.0));
        assert_eq!(g.info.vram_total, Some(12884901888));
        assert_eq!(g.info.temp_c, Some(61.0));
        assert_eq!(g.info.power_w, Some(45.0));
        assert_eq!(g.info.mhz, Some(2100.0));
        assert_eq!(g.fan_rpm, Some(1100.0));
    }

    #[test]
    fn two_cards_and_a_framebuffer() {
        let t = Tmp::new("gpu-multi");
        t.put("pci.ids", IDS);
        amd(&t, "card0", "0000:03:00.0", "0x73df", "1", "active");
        amd(&t, "card1", "0000:0a:00.0", "0x1681", "1", "active");
        t.put("class/drm/card1/device/mem_info_vram_total", "536870912\n");
        t.put("class/drm/card2/device/uevent", "DRIVER=simpledrm\n");
        t.link("class/drm/card2/device/driver", "../../bus/platform/drivers/simpledrm");
        // NVIDIA without a DRM card, found on the PCI bus.
        t.put("bus/pci/devices/0000:01:00.0/class", "0x030000\n");
        t.put("bus/pci/devices/0000:01:00.0/vendor", "0x10de\n");
        t.put("bus/pci/devices/0000:01:00.0/device", "0x2520\n");
        t.put("bus/pci/devices/0000:01:00.0/power/runtime_status", "suspended\n");
        // card0's own PCI entry: listed once.
        t.put("bus/pci/devices/0000:03:00.0/class", "0x030000\n");
        t.put("bus/pci/devices/0000:03:00.0/uevent", "PCI_SLOT_NAME=0000:03:00.0\n");
        let v = Gpus::new(t.0.clone()).read();
        let ids: Vec<_> = v.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["card0", "card1", "pci:0000:01:00.0"]);
        assert!(v[0].discrete && !v[1].discrete, "an APU has little VRAM");
        assert_eq!(v[1].info.name, "AMD Radeon 680M");
        assert!(v[2].asleep && v[2].discrete);
        assert_eq!(v[2].info.name, "NVIDIA GeForce RTX 3060 Mobile");
    }

    #[test]
    fn arm_soc_gpu_by_driver_and_devfreq() {
        let t = Tmp::new("gpu-arm");
        t.link("class/drm/card0/device/driver", "../../bus/platform/drivers/panfrost");
        t.put("class/drm/card0/device/devfreq/fb000000.gpu/cur_freq", "800000000\n");
        let v = Gpus::new(t.0.clone()).read();
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].vendor.as_str(), v[0].info.name.as_str(), v[0].info.mhz), ("arm", "Mali GPU", Some(800.0)));
    }
}
