//! App icons and names from the exe of a running process with that name
//! (`app` is the exe's stem, lowercase, as the window list reports it).
//! Icons are the exe's first icon at 96 px, rendered to PNG with WIC;
//! names are the exe's `FileDescription`. Both cached.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::ProcessStatus::EnumProcesses;
use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx, HICON, PrivateExtractIconsW};
use windows::core::PCWSTR;

const SIZE: i32 = 96;

/// Path of the exe of a running process named `app`.
fn exe_for(app: &str) -> Option<String> {
    let want = app.trim().to_lowercase();
    if want.is_empty() {
        return None;
    }
    let mut pids = vec![0u32; 4096];
    let mut got = 0u32;
    // SAFETY: buffer and its size in bytes.
    unsafe { EnumProcesses(pids.as_mut_ptr(), (pids.len() * 4) as u32, &mut got) }.ok()?;
    pids.truncate(got as usize / 4);
    pids.into_iter().filter(|&p| p != 0).find_map(|p| {
        let path = super::desktop::exe_path(p)?;
        let stem = path.rsplit('\\').next()?.to_lowercase();
        (stem.strip_suffix(".exe").unwrap_or(&stem) == want).then_some(path)
    })
}

/// `f` gets the exe's path. An app that isn't running isn't remembered
/// (it may start later); one found is, with or without a result.
fn cached<T: Clone>(cache: &'static OnceLock<Mutex<HashMap<String, Option<T>>>>, app: &str, f: impl FnOnce(&str) -> Option<T>) -> Option<T> {
    let c = cache.get_or_init(Default::default);
    if let Some(v) = c.lock().unwrap_or_else(|e| e.into_inner()).get(app) {
        return v.clone();
    }
    let v = f(&exe_for(app)?);
    c.lock().unwrap_or_else(|e| e.into_inner()).insert(app.to_string(), v.clone());
    v
}

/// BGRA pixels of an icon drawn at `SIZE`.
fn render(icon: HICON) -> Option<Vec<u8>> {
    // SAFETY: GDI objects created here are released before returning; the
    // DIB's bits are read after GdiFlush while it's alive.
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: SIZE,
                biHeight: -SIZE,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(None);
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(dib) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return None;
        };
        let old = SelectObject(dc, dib.into());
        let ok = DrawIconEx(dc, 0, 0, icon, SIZE, SIZE, 0, None, DI_NORMAL).is_ok();
        let _ = GdiFlush();
        let px = (ok && !bits.is_null()).then(|| std::slice::from_raw_parts(bits as *const u8, (SIZE * SIZE * 4) as usize).to_vec());
        SelectObject(dc, old);
        let _ = DeleteObject(dib.into());
        let _ = DeleteDC(dc);
        let mut px = px?;
        // Old icons without alpha draw with alpha 0 everywhere: make what
        // was drawn opaque.
        if px.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            for p in px.as_chunks_mut::<4>().0 {
                if p[0] | p[1] | p[2] != 0 {
                    p[3] = 255;
                }
            }
        }
        Some(px)
    }
}

fn icon_png(path: &str) -> Option<Vec<u8>> {
    let mut name = [0u16; 260];
    for (d, s) in name.iter_mut().zip(path.encode_utf16().take(259)) {
        *d = s;
    }
    let mut icons = [HICON::default()];
    // SAFETY: NUL-terminated path in a MAX_PATH buffer; one icon out.
    let n = unsafe { PrivateExtractIconsW(&name, 0, SIZE, SIZE, Some(&mut icons), None, 0) };
    if n == 0 || n == u32::MAX || icons[0].is_invalid() {
        return None;
    }
    let px = render(icons[0]);
    // SAFETY: ours to destroy.
    let _ = unsafe { DestroyIcon(icons[0]) };
    super::desktop::png(SIZE as u32, SIZE as u32, &px?).ok()
}

pub fn png(app: &str) -> Option<Vec<u8>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Vec<u8>>>>> = OnceLock::new();
    cached(&CACHE, app, icon_png)
}

/// The exe's FileDescription ("Google Chrome").
fn description(path: &str) -> Option<String> {
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let p: Vec<u16> = path.encode_utf16().chain([0]).collect();
    // SAFETY: buffers sized by the size query; pointers from VerQueryValueW
    // point into `buf`, read while it lives.
    unsafe {
        let len = GetFileVersionInfoSizeW(PCWSTR(p.as_ptr()), None);
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        GetFileVersionInfoW(PCWSTR(p.as_ptr()), None, len, buf.as_mut_ptr() as *mut _).ok()?;
        let mut ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut n = 0u32;
        let tr: Vec<u16> = "\\VarFileInfo\\Translation".encode_utf16().chain([0]).collect();
        let (lang, cp) = if VerQueryValueW(buf.as_ptr() as *const _, PCWSTR(tr.as_ptr()), &mut ptr, &mut n).as_bool() && n >= 4 {
            let w = ptr as *const u16;
            (*w, *w.add(1))
        } else {
            (0x0409, 0x04B0)
        };
        let q: Vec<u16> = format!("\\StringFileInfo\\{lang:04x}{cp:04x}\\FileDescription").encode_utf16().chain([0]).collect();
        if !VerQueryValueW(buf.as_ptr() as *const _, PCWSTR(q.as_ptr()), &mut ptr, &mut n).as_bool() || n == 0 {
            return None;
        }
        let s = std::slice::from_raw_parts(ptr as *const u16, n as usize);
        let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
        let d = String::from_utf16_lossy(&s[..end]).trim().to_string();
        (!d.is_empty()).then_some(d)
    }
}

pub fn name(app: &str) -> Option<String> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    cached(&CACHE, app, description)
}
