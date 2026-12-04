//! See `crate::gpu`: DXGI for the adapters, PDH counters for load and
//! VRAM in use (what Task Manager shows).

use crate::gpu::{pdh_loads, pdh_luid, vendor_name};
use mira_proto::{Gpu, GpuInfo};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery,
    PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows::core::w;

const REDISCOVER: Duration = Duration::from_secs(300);

struct Adapter {
    luid: (i32, u32),
    name: String,
    vendor: &'static str,
    discrete: bool,
    vram_total: u64,
}

struct Pdh {
    query: PDH_HQUERY,
    engine: PDH_HCOUNTER,
    memory: PDH_HCOUNTER,
}

impl Drop for Pdh {
    fn drop(&mut self) {
        // SAFETY: the query was opened by PdhOpenQueryW.
        unsafe { PdhCloseQuery(self.query) };
    }
}

pub struct Gpus {
    adapters: Vec<Adapter>,
    found_at: Option<Instant>,
    pdh: Option<Pdh>,
    pdh_tried: bool,
}

impl Gpus {
    pub fn new() -> Self {
        Self { adapters: Vec::new(), found_at: None, pdh: None, pdh_tried: false }
    }

    pub fn read(&mut self) -> Vec<Gpu> {
        if self.found_at.is_none_or(|t| t.elapsed() >= REDISCOVER) {
            self.adapters = adapters();
            self.found_at = Some(Instant::now());
        }
        if !self.pdh_tried {
            self.pdh_tried = true;
            self.pdh = open_pdh();
        }
        let (loads, used) = match &self.pdh {
            // SAFETY: handles from open_pdh, alive as long as self.pdh.
            Some(p) if unsafe { PdhCollectQueryData(p.query) } == 0 => {
                let loads = pdh_loads(&array(p.engine));
                let mut used = std::collections::HashMap::new();
                for (name, v) in array(p.memory) {
                    if let Some(l) = pdh_luid(&name) {
                        *used.entry(l).or_insert(0u64) += v.max(0.0) as u64;
                    }
                }
                (loads, used)
            }
            _ => Default::default(),
        };
        let multi = self.adapters.len() > 1;
        self.adapters
            .iter()
            .map(|a| Gpu {
                id: format!("luid:{:x}:{:x}", a.luid.0, a.luid.1),
                vendor: a.vendor.into(),
                discrete: a.discrete || (multi && a.vram_total > (2 << 30)),
                asleep: false,
                info: GpuInfo {
                    name: a.name.clone(),
                    load_pct: loads.get(&a.luid).copied(),
                    vram_used: used.get(&a.luid).copied().filter(|_| a.vram_total > 0),
                    vram_total: (a.vram_total > 0).then_some(a.vram_total),
                    ..Default::default()
                },
                fan_rpm: None,
            })
            .collect()
    }
}

fn adapters() -> Vec<Adapter> {
    // SAFETY: plain DXGI calls; descriptions are fixed-size arrays.
    unsafe {
        let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() else { return Vec::new() };
        let mut out = Vec::new();
        let mut i = 0;
        while let Ok(a) = f.EnumAdapters1(i) {
            i += 1;
            let Ok(d) = a.GetDesc1() else { continue };
            // WARP / the Basic Render Driver.
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || d.VendorId == 0x1414 {
                continue;
            }
            let n = d.Description.iter().position(|c| *c == 0).unwrap_or(d.Description.len());
            let vendor = crate::gpu::vendor_of(&format!("0x{:04x}", d.VendorId));
            let name = String::from_utf16_lossy(&d.Description[..n]).trim().to_string();
            out.push(Adapter {
                luid: (d.AdapterLuid.HighPart, d.AdapterLuid.LowPart),
                name: if name.is_empty() { vendor_name(vendor).into() } else { name },
                vendor,
                discrete: vendor == "nvidia" || d.DedicatedVideoMemory > (2 << 30),
                vram_total: d.DedicatedVideoMemory as u64,
            });
        }
        out
    }
}

fn open_pdh() -> Option<Pdh> {
    // SAFETY: out-pointers to locals; the query is closed on drop.
    unsafe {
        let mut query = PDH_HQUERY::default();
        if PdhOpenQueryW(None, 0, &mut query) != 0 {
            return None;
        }
        let mut engine = PDH_HCOUNTER::default();
        let mut memory = PDH_HCOUNTER::default();
        if PdhAddEnglishCounterW(query, w!("\\GPU Engine(*)\\Utilization Percentage"), 0, &mut engine) != 0
            || PdhAddEnglishCounterW(query, w!("\\GPU Adapter Memory(*)\\Dedicated Usage"), 0, &mut memory) != 0
        {
            PdhCloseQuery(query);
            return None;
        }
        // Rates need a first sample to compare with.
        PdhCollectQueryData(query);
        Some(Pdh { query, engine, memory })
    }
}

/// Every instance of a wildcard counter: (instance name, value).
fn array(c: PDH_HCOUNTER) -> Vec<(String, f64)> {
    // SAFETY: the first call sizes the buffer; the second fills it. Names
    // point into the same buffer, read before it's dropped.
    unsafe {
        let (mut size, mut count) = (0u32, 0u32);
        let r = PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut size, &mut count, None);
        if r != PDH_MORE_DATA || size == 0 {
            return Vec::new();
        }
        let n = (size as usize).div_ceil(std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>());
        let mut buf: Vec<PDH_FMT_COUNTERVALUE_ITEM_W> = vec![Default::default(); n];
        if PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut size, &mut count, Some(buf.as_mut_ptr())) != 0 {
            return Vec::new();
        }
        buf.iter()
            .take(count as usize)
            .filter(|i| i.FmtValue.CStatus == 0)
            .map(|i| (i.szName.to_string().unwrap_or_default(), i.FmtValue.Anonymous.doubleValue))
            .collect()
    }
}
