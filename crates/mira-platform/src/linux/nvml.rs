//! NVIDIA's NVML (`libnvidia-ml.so.1`, part of the proprietary driver),
//! opened with `dlopen` so Mira neither links nor needs it. Each read is
//! init → query → shutdown: an NVML handle held open can keep a hybrid
//! laptop's dGPU from runtime-suspending. The caller only reads while the
//! GPU is awake.

use mira_proto::GpuInfo;
use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::sync::OnceLock;

type Ret = c_int;
type Dev = *mut c_void;

#[repr(C)]
#[derive(Default)]
#[allow(dead_code)] // filled in by NVML
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}

#[repr(C)]
#[derive(Default)]
#[allow(dead_code)] // filled in by NVML
struct Utilization {
    gpu: c_uint,
    memory: c_uint,
}

struct Lib {
    init: unsafe extern "C" fn() -> Ret,
    shutdown: unsafe extern "C" fn() -> Ret,
    count: unsafe extern "C" fn(*mut c_uint) -> Ret,
    handle: unsafe extern "C" fn(c_uint, *mut Dev) -> Ret,
    name: unsafe extern "C" fn(Dev, *mut c_char, c_uint) -> Ret,
    util: unsafe extern "C" fn(Dev, *mut Utilization) -> Ret,
    temp: unsafe extern "C" fn(Dev, c_int, *mut c_uint) -> Ret,
    mem: unsafe extern "C" fn(Dev, *mut Memory) -> Ret,
    power: unsafe extern "C" fn(Dev, *mut c_uint) -> Ret,
    clock: unsafe extern "C" fn(Dev, c_int, *mut c_uint) -> Ret,
}

// Plain function pointers into a library that stays loaded for good.
unsafe impl Send for Lib {}
unsafe impl Sync for Lib {}

fn lib() -> Option<&'static Lib> {
    static LIB: OnceLock<Option<Lib>> = OnceLock::new();
    LIB.get_or_init(|| unsafe { load() }).as_ref()
}

unsafe fn load() -> Option<Lib> {
    let h = unsafe { libc::dlopen(c"libnvidia-ml.so.1".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    if h.is_null() {
        return None;
    }
    macro_rules! sym {
        ($name:literal, $t:ty) => {{
            let p = unsafe { libc::dlsym(h, $name.as_ptr()) };
            if p.is_null() {
                return None;
            }
            // SAFETY: the symbol is NVML's documented C function of this type.
            unsafe { std::mem::transmute::<*mut c_void, $t>(p) }
        }};
    }
    Some(Lib {
        init: sym!(c"nvmlInit_v2", unsafe extern "C" fn() -> Ret),
        shutdown: sym!(c"nvmlShutdown", unsafe extern "C" fn() -> Ret),
        count: sym!(c"nvmlDeviceGetCount_v2", unsafe extern "C" fn(*mut c_uint) -> Ret),
        handle: sym!(c"nvmlDeviceGetHandleByIndex_v2", unsafe extern "C" fn(c_uint, *mut Dev) -> Ret),
        name: sym!(c"nvmlDeviceGetName", unsafe extern "C" fn(Dev, *mut c_char, c_uint) -> Ret),
        util: sym!(c"nvmlDeviceGetUtilizationRates", unsafe extern "C" fn(Dev, *mut Utilization) -> Ret),
        temp: sym!(c"nvmlDeviceGetTemperature", unsafe extern "C" fn(Dev, c_int, *mut c_uint) -> Ret),
        mem: sym!(c"nvmlDeviceGetMemoryInfo", unsafe extern "C" fn(Dev, *mut Memory) -> Ret),
        power: sym!(c"nvmlDeviceGetPowerUsage", unsafe extern "C" fn(Dev, *mut c_uint) -> Ret),
        clock: sym!(c"nvmlDeviceGetClockInfo", unsafe extern "C" fn(Dev, c_int, *mut c_uint) -> Ret),
    })
}

const NVML_TEMPERATURE_GPU: c_int = 0;
const NVML_CLOCK_GRAPHICS: c_int = 0;

/// Every NVIDIA GPU (NVML's order: PCI bus order). None: no NVML here, or
/// it wouldn't start.
pub fn read() -> Option<Vec<GpuInfo>> {
    let l = lib()?;
    // SAFETY: NVML's C API, called with valid out-pointers; handles are
    // only used between init and shutdown.
    unsafe {
        if (l.init)() != 0 {
            return None;
        }
        let mut n: c_uint = 0;
        let mut out = Vec::new();
        if (l.count)(&mut n) == 0 {
            for i in 0..n.min(16) {
                let mut d: Dev = std::ptr::null_mut();
                if (l.handle)(i, &mut d) != 0 {
                    continue;
                }
                let mut buf = [0 as c_char; 96];
                let name = if (l.name)(d, buf.as_mut_ptr(), buf.len() as c_uint) == 0 {
                    CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
                } else {
                    String::new()
                };
                let mut u = Utilization::default();
                let load = ((l.util)(d, &mut u) == 0).then_some(u.gpu as f32);
                let mut t: c_uint = 0;
                let temp = ((l.temp)(d, NVML_TEMPERATURE_GPU, &mut t) == 0).then_some(t as f32);
                let mut m = Memory::default();
                let mem_ok = (l.mem)(d, &mut m) == 0;
                let mut mw: c_uint = 0;
                let power = ((l.power)(d, &mut mw) == 0).then_some(mw as f32 / 1000.0);
                let mut mhz: c_uint = 0;
                let clock = ((l.clock)(d, NVML_CLOCK_GRAPHICS, &mut mhz) == 0).then_some(mhz as f32);
                out.push(GpuInfo {
                    name,
                    load_pct: load,
                    temp_c: temp,
                    vram_used: mem_ok.then_some(m.used),
                    vram_total: mem_ok.then_some(m.total),
                    power_w: power,
                    mhz: clock,
                });
            }
        }
        (l.shutdown)();
        Some(out)
    }
}
