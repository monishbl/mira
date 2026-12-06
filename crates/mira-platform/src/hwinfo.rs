//! HWiNFO's sensors on Windows: temperatures and fans from its shared
//! memory (`Global\HWiNFO_SENS_SM2`), which HWiNFO fills while it runs with
//! Settings → "Shared Memory Support" on. Windows itself has no general
//! sensor API, so without HWiNFO the PC shows only what `sysinfo` finds.
//!
//! The parser works on bytes and runs everywhere (tested on Linux); only
//! [read] opens the mapping, and only on Windows.
//!
//! Layout (packed, little-endian), from HWiNFO's published SDK header:
//! header: signature u32 ("HWiS"; "DEAD" once HWiNFO stops), version u32,
//! revision u32, poll time i64, then offset / element size / count for the
//! sensor section and the same for the reading section. A sensor: id u32,
//! instance u32, original name [128], user name [128]. A reading: type u32
//! (1 temperature, 3 fan), sensor index u32, id u32, original label [128],
//! user label [128], unit [16], value / min / max / average f64.

use mira_proto::Reading;

pub const SIGNATURE: u32 = u32::from_le_bytes(*b"HWiS");
const HEADER: usize = 44;
const TEMP: u32 = 1;
const FAN: u32 = 3;

/// Temperatures (°C) and fans (RPM) from a copy of the shared memory.
/// None when it isn't HWiNFO's (or HWiNFO has stopped).
pub fn parse(mem: &[u8]) -> Option<(Vec<Reading>, Vec<Reading>)> {
    if mem.len() < HEADER || u32_at(mem, 0)? != SIGNATURE {
        return None;
    }
    let (s_off, s_size, s_num) = (u32_at(mem, 20)? as usize, u32_at(mem, 24)? as usize, u32_at(mem, 28)? as usize);
    let (r_off, r_size, r_num) = (u32_at(mem, 32)? as usize, u32_at(mem, 36)? as usize, u32_at(mem, 40)? as usize);
    if s_size < 264 || r_size < 316 {
        return None;
    }
    let sensors: Vec<(u32, u32, String)> = (0..s_num.min(512))
        .filter_map(|i| {
            let e = mem.get(s_off + i * s_size..s_off + (i + 1) * s_size)?;
            let name = pick(text(&e[136..264]), text(&e[8..136]));
            Some((u32_at(e, 0)?, u32_at(e, 4)?, name))
        })
        .collect();
    let (mut temps, mut fans) = (Vec::new(), Vec::new());
    for i in 0..r_num.min(4096) {
        let Some(e) = mem.get(r_off + i * r_size..r_off + (i + 1) * r_size) else { break };
        let kind = u32_at(e, 0)?;
        if kind != TEMP && kind != FAN {
            continue;
        }
        let Some((sid, inst, sensor)) = sensors.get(u32_at(e, 4)? as usize) else { continue };
        let label = pick(text(&e[140..268]), text(&e[12..140]));
        let value = f64::from_le_bytes(e[284..292].try_into().ok()?) as f32;
        if !value.is_finite() || label.is_empty() {
            continue;
        }
        let id = format!("hwinfo:{sid:x}:{inst}:{:x}", u32_at(e, 8)?);
        if kind == TEMP {
            let unit = text(&e[268..284]);
            // Fahrenheit if HWiNFO is set to it; skip "distance to TjMAX"-style
            // readings and sensors that aren't there (0, or absurd).
            let c = if unit.ends_with('F') { (value - 32.0) / 1.8 } else { value };
            if label.to_ascii_lowercase().contains("distance") || !(1.0..=150.0).contains(&c) {
                continue;
            }
            temps.push(Reading { id, group: group(sensor, &label), label: name(sensor, &label), value: c });
        } else {
            fans.push(Reading { id, group: group(sensor, &label), label: name(sensor, &label), value });
        }
    }
    Some((temps, fans))
}

/// The label people know: "CPU Package", or "GPU Temperature"; drives and
/// boards get the device's name in front ("Samsung SSD 980: Drive Temperature").
fn name(sensor: &str, label: &str) -> String {
    match group(sensor, label).as_str() {
        "disk" => format!("{}: {label}", short(sensor)),
        _ => label.to_string(),
    }
}

/// "S.M.A.R.T.: Samsung SSD 980 (S64…)" → "Samsung SSD 980".
fn short(sensor: &str) -> &str {
    let s = sensor.split_once(": ").map_or(sensor, |(_, r)| r);
    s.split(" (").next().unwrap_or(s).trim()
}

/// cpu, core, gpu, disk or board (as [crate::sensors::group_of]).
fn group(sensor: &str, label: &str) -> String {
    let (s, l) = (sensor.to_ascii_lowercase(), label.to_ascii_lowercase());
    let g = if s.starts_with("gpu") || l.starts_with("gpu") {
        "gpu"
    } else if s.starts_with("s.m.a.r.t") || s.starts_with("drive") || l.starts_with("drive") {
        "disk"
    } else if s.starts_with("cpu") {
        if l.starts_with("core") && l.chars().any(|c| c.is_ascii_digit()) { "core" } else { "cpu" }
    } else if l.starts_with("cpu") {
        "cpu"
    } else {
        "board"
    };
    g.to_string()
}

fn pick(user: String, orig: String) -> String {
    if user.is_empty() { orig } else { user }
}

/// A NUL-ended string in the system code page (Latin-1 is close enough for
/// sensor names).
fn text(b: &[u8]) -> String {
    b.iter().take_while(|c| **c != 0).map(|c| *c as char).collect::<String>().trim().to_string()
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// HWiNFO's temperatures and fans right now; None without HWiNFO (or with
/// its shared memory switched off).
#[cfg(windows)]
pub fn read() -> Option<(Vec<Reading>, Vec<Reading>)> {
    use ::windows::Win32::Foundation::CloseHandle;
    use ::windows::Win32::System::Memory::{FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, VirtualQuery};
    use ::windows::core::w;
    // SAFETY: a read-only view, copied out before it is unmapped; its size
    // comes from VirtualQuery, so every read stays inside it.
    unsafe {
        let h = OpenFileMappingW(FILE_MAP_READ.0, false, w!("Global\\HWiNFO_SENS_SM2")).ok()?;
        let view = MapViewOfFile(h, FILE_MAP_READ, 0, 0, 0);
        let out = if view.Value.is_null() {
            None
        } else {
            let mut mbi = MEMORY_BASIC_INFORMATION::default();
            let n = VirtualQuery(Some(view.Value), &mut mbi, std::mem::size_of::<MEMORY_BASIC_INFORMATION>());
            let r = (n != 0).then(|| std::slice::from_raw_parts(view.Value as *const u8, mbi.RegionSize).to_vec());
            let _ = UnmapViewOfFile(view);
            r.and_then(|m| parse(&m))
        };
        let _ = CloseHandle(h);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(b: &mut [u8], at: usize, s: &str) {
        b[at..at + s.len()].copy_from_slice(s.as_bytes());
    }

    /// A shared memory image with the given sensors and readings
    /// (type, sensor index, label, unit, value).
    fn image(sensors: &[&str], readings: &[(u32, u32, &str, &str, f64)]) -> Vec<u8> {
        let (ss, rs) = (264usize, 316usize);
        let s_off = HEADER;
        let r_off = s_off + ss * sensors.len();
        let mut m = vec![0u8; r_off + rs * readings.len()];
        m[0..4].copy_from_slice(&SIGNATURE.to_le_bytes());
        for (at, v) in [(20, s_off), (24, ss), (28, sensors.len()), (32, r_off), (36, rs), (40, readings.len())] {
            m[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes());
        }
        for (i, n) in sensors.iter().enumerate() {
            let e = s_off + i * ss;
            m[e..e + 4].copy_from_slice(&(0xf000 + i as u32).to_le_bytes());
            put(&mut m, e + 8, n);
        }
        for (i, (t, si, label, unit, v)) in readings.iter().enumerate() {
            let e = r_off + i * rs;
            m[e..e + 4].copy_from_slice(&t.to_le_bytes());
            m[e + 4..e + 8].copy_from_slice(&si.to_le_bytes());
            m[e + 8..e + 12].copy_from_slice(&(i as u32).to_le_bytes());
            put(&mut m, e + 12, label);
            put(&mut m, e + 268, unit);
            m[e + 284..e + 292].copy_from_slice(&v.to_le_bytes());
        }
        m
    }

    #[test]
    fn reads_temps_and_fans() {
        let m = image(
            &["CPU [#0]: AMD Ryzen 7 5800X", "GPU [#0]: NVIDIA GeForce RTX 3070", "S.M.A.R.T.: Samsung SSD 980 (S64DNX0R)", "ASUS ROG STRIX B550-F (Nuvoton NCT6798D)"],
            &[
                (TEMP, 0, "CPU (Tctl/Tdie)", "\u{b0}C", 54.5),
                (TEMP, 0, "Core 3 (CCD1)", "\u{b0}C", 50.0),
                (TEMP, 0, "Core 0 Distance to TjMAX", "\u{b0}C", 46.0),
                (2, 0, "Vcore", "V", 1.2),
                (TEMP, 1, "GPU Temperature", "\u{b0}C", 61.0),
                (TEMP, 2, "Drive Temperature", "\u{b0}C", 38.0),
                (TEMP, 3, "Motherboard", "\u{b0}C", 0.0),
                (FAN, 3, "CPU", "RPM", 1180.0),
                (FAN, 1, "GPU Fan1", "RPM", 0.0),
            ],
        );
        // The unit's ° is one Latin-1 byte in HWiNFO; the test writes UTF-8,
        // which still ends in 'C'.
        let (t, f) = parse(&m).unwrap();
        let got: Vec<_> = t.iter().map(|r| (r.label.as_str(), r.group.as_str(), r.value)).collect();
        assert_eq!(
            got,
            vec![
                ("CPU (Tctl/Tdie)", "cpu", 54.5),
                ("Core 3 (CCD1)", "core", 50.0),
                ("GPU Temperature", "gpu", 61.0),
                ("Samsung SSD 980: Drive Temperature", "disk", 38.0),
            ]
        );
        assert_eq!(f.len(), 2);
        assert_eq!((f[0].label.as_str(), f[0].group.as_str(), f[0].value), ("CPU", "cpu", 1180.0));
        assert_eq!(f[1].group, "gpu");
        assert!(t[0].id.starts_with("hwinfo:f000:0:"));
    }

    #[test]
    fn fahrenheit_is_converted() {
        let m = image(&["CPU [#0]: Intel"], &[(TEMP, 0, "CPU Package", "\u{b0}F", 140.0)]);
        assert_eq!(parse(&m).unwrap().0[0].value, 60.0);
    }

    #[test]
    fn not_hwinfo() {
        assert_eq!(parse(&[0u8; 100]), None);
        let mut m = image(&["CPU"], &[]);
        m[0..4].copy_from_slice(b"DEAD");
        assert_eq!(parse(&m), None);
        assert_eq!(parse(&m[..10]), None);
    }

    #[test]
    fn readings_past_the_end_are_ignored() {
        let mut m = image(&["CPU [#0]: Intel"], &[(TEMP, 0, "CPU Package", "\u{b0}C", 50.0)]);
        m[40..44].copy_from_slice(&5u32.to_le_bytes()); // claims 5, holds 1
        assert_eq!(parse(&m).unwrap().0.len(), 1);
        m[HEADER + 264 + 4..][..4].copy_from_slice(&9u32.to_le_bytes()); // sensor index out of range
        assert_eq!(parse(&m).unwrap().0.len(), 0);
    }
}
