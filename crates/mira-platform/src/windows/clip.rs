//! Clipboard: native copy, and history from `AddClipboardFormatListener` on
//! a message-only window (nothing runs between copies). Copies that ask to
//! be left out of clipboard history/monitors (password managers set
//! `ExcludeClipboardContentFromMonitorProcessing` or
//! `CanIncludeInClipboardHistory` = 0) are skipped.

use crate::{PlatformError, Result};
use std::cell::RefCell;
use std::time::Duration;
use tokio::sync::mpsc;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

const CF_UNICODETEXT: u32 = 13;
const WM_CLIPBOARDUPDATE: u32 = 0x031D;
/// Biggest text kept (longer copies are cut), as on Linux.
const MAX: usize = 16 * 1024;

/// Another app may hold the clipboard for a moment: retry briefly.
fn open(owner: Option<HWND>) -> Result<()> {
    for _ in 0..20 {
        // SAFETY: plain call.
        if unsafe { OpenClipboard(owner) }.is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err(PlatformError::Other("the clipboard is busy (another app holds it)".into()))
}

fn copy_blocking(text: &str) -> Result<()> {
    let w: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    open(None)?;
    // SAFETY: the memory is filled while locked, then owned by the
    // clipboard once SetClipboardData succeeds (freed here otherwise).
    let r = unsafe {
        (|| -> Result<()> {
            EmptyClipboard()?;
            let mem = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2)?;
            let p = GlobalLock(mem) as *mut u16;
            if p.is_null() {
                let _ = GlobalFree(Some(mem));
                return Err(PlatformError::Other("out of memory".into()));
            }
            std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
            let _ = GlobalUnlock(mem);
            if let Err(e) = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0))) {
                let _ = GlobalFree(Some(mem));
                return Err(e.into());
            }
            Ok(())
        })()
    };
    // SAFETY: opened above.
    let _ = unsafe { CloseClipboard() };
    r
}

pub async fn copy_text(text: &str) -> Result<()> {
    let t = text.to_string();
    tokio::task::spawn_blocking(move || copy_blocking(&t)).await.map_err(PlatformError::other)?
}

fn format(name: windows::core::PCWSTR) -> u32 {
    // SAFETY: static wide string.
    unsafe { RegisterClipboardFormatW(name) }
}

/// The clipboard's text, unless the copy asked to stay private.
fn read(owner: HWND) -> Option<String> {
    open(Some(owner)).ok()?;
    // SAFETY: the clipboard is open; handles are only read while locked.
    let r = unsafe {
        (|| {
            let exclude = format(w!("ExcludeClipboardContentFromMonitorProcessing"));
            let ignore = format(w!("Clipboard Viewer Ignore"));
            if IsClipboardFormatAvailable(exclude).is_ok() || IsClipboardFormatAvailable(ignore).is_ok() {
                return None;
            }
            let hist = format(w!("CanIncludeInClipboardHistory"));
            if IsClipboardFormatAvailable(hist).is_ok()
                && let Ok(h) = GetClipboardData(hist)
            {
                let g = HGLOBAL(h.0);
                let p = GlobalLock(g) as *const u32;
                let allowed = p.is_null() || *p != 0;
                let _ = GlobalUnlock(g);
                if !allowed {
                    return None;
                }
            }
            let h = GetClipboardData(CF_UNICODETEXT).ok()?;
            let g = HGLOBAL(h.0);
            let n = GlobalSize(g) / 2;
            let p = GlobalLock(g) as *const u16;
            if p.is_null() {
                return None;
            }
            let s = std::slice::from_raw_parts(p, n);
            let end = s.iter().position(|&c| c == 0).unwrap_or(n);
            let text = String::from_utf16_lossy(&s[..end]);
            let _ = GlobalUnlock(g);
            Some(text)
        })()
    };
    // SAFETY: opened above.
    let _ = unsafe { CloseClipboard() };
    let mut t = r?;
    if t.trim().is_empty() {
        return None;
    }
    if t.len() > MAX {
        let mut cut = MAX;
        while !t.is_char_boundary(cut) {
            cut -= 1;
        }
        t.truncate(cut);
    }
    Some(t)
}

thread_local!(static TX: RefCell<Option<mpsc::Sender<String>>> = const { RefCell::new(None) });

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_CLIPBOARDUPDATE {
        let closed = TX.with(|t| t.borrow().as_ref().is_none_or(|tx| tx.is_closed()));
        if closed {
            // SAFETY: our own window, on its thread.
            unsafe {
                let _ = RemoveClipboardFormatListener(h);
                PostQuitMessage(0);
            }
            return LRESULT(0);
        }
        if let Some(text) = read(h) {
            TX.with(|t| {
                if let Some(tx) = t.borrow().as_ref() {
                    let _ = tx.try_send(text);
                }
            });
        }
        return LRESULT(0);
    }
    // SAFETY: default handling.
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

pub fn watch() -> Option<mpsc::Receiver<String>> {
    let (tx, rx) = mpsc::channel(8);
    std::thread::Builder::new()
        .name("mira-clipboard".into())
        .spawn(move || {
            TX.with(|t| *t.borrow_mut() = Some(tx));
            // SAFETY: a message-only window owned by this thread, pumped below.
            unsafe {
                let Ok(inst) = GetModuleHandleW(None) else { return };
                let class = w!("MiraClipboardWatch");
                let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst.into(), lpszClassName: class, ..Default::default() };
                RegisterClassW(&wc);
                let Ok(h) = CreateWindowExW(Default::default(), class, None, Default::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(inst.into()), None) else {
                    return tracing::debug!("clipboard watch: no window");
                };
                if AddClipboardFormatListener(h).is_err() {
                    let _ = DestroyWindow(h);
                    return tracing::debug!("clipboard watch: listener refused");
                }
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let _ = DestroyWindow(h);
            }
        })
        .ok()?;
    Some(rx)
}
