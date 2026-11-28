//! Android USB without USB debugging: Android Open Accessory (AOA).
//!
//! Every second, look at the USB bus. A plugged-in Android phone (not in
//! "File transfer" mode, which is left alone) is asked to switch into
//! accessory mode as "Mira / Mira Link"; it comes back as Google's accessory
//! device (18d1:2d00/2d01) and the Mira app picks it up. Its bulk pipe then
//! carries channels: each one the phone's link opens becomes a TCP
//! connection to the daemon on this machine's loopback, exactly like
//! `adb reverse` did, so pairing over the cable works the same way.
//!
//! Frames (the app's UsbLink.kt has the same): type u8, channel u32 BE,
//! length u32 BE, payload. No write ends on a multiple of 64 bytes (a NOP
//! frame is appended), so no transfer waits for a zero-length packet.
//!
//! Linux needs the user to have access to the phone's USB device: the udev
//! rule in packaging/linux/51-mira-android.rules (adb's own rules work too).

use rusb::{Context, Device, DeviceHandle, Direction, TransferType, UsbContext};
use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::{Arc, Mutex, mpsc as std_mpsc};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

const NOP: u8 = 0;
const OPEN: u8 = 1;
const DATA: u8 = 2;
const CLOSE: u8 = 3;
const HELLO: u8 = 4;
const HEADER: usize = 9;
const CHUNK: usize = 16 * 1024 - 2 * HEADER;

const GOOGLE: u16 = 0x18d1;
/// Accessory (+adb, +audio…) product ids.
const ACCESSORY: std::ops::RangeInclusive<u16> = 0x2d00..=0x2d05;
/// Phone makers' USB vendor ids (a phone without USB debugging shows only these).
const ANDROID_VENDORS: &[u16] = &[
    0x18d1, // Google
    0x04e8, // Samsung
    0x22d9, // OPPO / realme / OnePlus (newer)
    0x2a70, // OnePlus
    0x2717, // Xiaomi
    0x12d1, // Huawei / Honor
    0x0bb4, // HTC
    0x1004, // LG
    0x0fce, // Sony
    0x22b8, // Motorola
    0x05c6, // Qualcomm reference
    0x0e8d, // MediaTek reference
    0x19d2, // ZTE / nubia
    0x2ae5, // Fairphone
    0x1949, // Amazon
    0x2d95, // vivo
    0x2970, // Nothing / Wileyfox
    0x29a9, // Nothing
];

/// (bus, address): a device for as long as it stays plugged in.
type Key = (u8, u8);

pub fn spawn(port: u16) {
    let ctx = match Context::new() {
        Ok(c) => c,
        Err(e) => {
            warn!(%e, "libusb unavailable: USB without USB debugging is off (adb and Wi-Fi still work)");
            return;
        }
    };
    let active: Arc<Mutex<HashSet<Key>>> = Arc::default();
    let rt = tokio::runtime::Handle::current(); // here, on the runtime
    std::thread::Builder::new()
        .name("mira-aoa".into())
        .spawn(move || watch(ctx, port, active, rt))
        .ok();
}

fn watch(ctx: Context, port: u16, active: Arc<Mutex<HashSet<Key>>>, rt: tokio::runtime::Handle) {
    // Phones asked to switch (don't ask again while they stay plugged in),
    // and devices we couldn't open (say so once).
    let mut asked: HashMap<Key, Instant> = HashMap::new();
    let mut warned = false;
    // Devices that aren't phones (keyboards, hubs…): not looked at again.
    let mut not_phone: HashSet<Key> = HashSet::new();
    let mut denied: HashMap<Key, Instant> = HashMap::new();
    loop {
        let list = ctx.devices().map(|l| l.iter().collect::<Vec<_>>()).unwrap_or_default();
        let present: HashSet<Key> = list.iter().map(|d| (d.bus_number(), d.address())).collect();
        asked.retain(|k, _| present.contains(k));
        // Retry ones we couldn't open every 10 s (the rule may be installed meanwhile).
        denied.retain(|k, t| present.contains(k) && t.elapsed() < Duration::from_secs(10));
        not_phone.retain(|k| present.contains(k));
        for dev in list {
            let key = (dev.bus_number(), dev.address());
            let Ok(desc) = dev.device_descriptor() else { continue };
            if desc.vendor_id() == GOOGLE && ACCESSORY.contains(&desc.product_id()) {
                if active.lock().unwrap().insert(key) {
                    let (active, rt) = (active.clone(), rt.clone());
                    std::thread::Builder::new()
                        .name("mira-aoa-link".into())
                        .spawn(move || {
                            match bridge(&dev, port, &rt) {
                                Ok(()) => info!("USB accessory link ended (unplugged)"),
                                Err(e) => warn!(%e, "USB accessory link ended"),
                            }
                            active.lock().unwrap().remove(&key);
                        })
                        .ok();
                }
                continue;
            }
            if asked.contains_key(&key) || denied.contains_key(&key) || not_phone.contains(&key) {
                continue;
            }
            if !is_android(&dev, desc.vendor_id()) {
                not_phone.insert(key);
                continue;
            }
            asked.insert(key, Instant::now());
            match switch(&dev) {
                Ok(true) => info!(vid = desc.vendor_id(), pid = desc.product_id(), "asked the phone to open Mira over USB"),
                Ok(false) => debug!(vid = desc.vendor_id(), "no accessory support"),
                Err(rusb::Error::Access) => {
                    asked.remove(&key);
                    let first = denied.insert(key, Instant::now()).is_none() && !warned;
                    warned = true;
                    if first {
                        warn!(
                        "no access to the phone's USB device: install packaging/linux/51-mira-android.rules \
                         (USB debugging still works without it)"
                        );
                    }
                }
                Err(e) => debug!(%e, "accessory switch failed"),
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// A phone worth asking: it shows adb, or it's from a phone maker and has no
/// "File transfer"/"PTP" interface (the user picked that mode: leave it).
fn is_android(dev: &Device<Context>, vendor: u16) -> bool {
    let Ok(cfg) = dev.active_config_descriptor() else { return false };
    let mut adb = false;
    let mut files = false;
    for iface in cfg.interfaces() {
        for d in iface.descriptors() {
            match (d.class_code(), d.sub_class_code(), d.protocol_code()) {
                (0xff, 0x42, 0x01) => adb = true,
                (0x06, 0x01, 0x01) | (0xff, 0xff, 0x00) => files = true,
                _ => {}
            }
        }
    }
    !files && (adb || ANDROID_VENDORS.contains(&vendor))
}

/// AOA: check the protocol, send our identity, start accessory mode.
fn switch(dev: &Device<Context>) -> rusb::Result<bool> {
    let h = dev.open()?;
    let t = Duration::from_secs(1);
    let mut ver = [0u8; 2];
    let n = h.read_control(0xc0, 51, 0, 0, &mut ver, t)?;
    if n < 2 || u16::from_le_bytes(ver) < 1 {
        return Ok(false);
    }
    let strings = [
        "Mira",
        "Mira Link",
        "Mira: control your PC from this phone",
        "1",
        "https://github.com/monishbl/mira",
        "mira",
    ];
    for (i, s) in strings.iter().enumerate() {
        let mut b = s.as_bytes().to_vec();
        b.push(0);
        h.write_control(0x40, 52, 0, i as u16, &b, t)?;
    }
    h.write_control(0x40, 53, 0, 0, &[], t)?;
    Ok(true)
}

/// One frame (+ NOP if it would end on a 64-byte boundary).
fn frame(ty: u8, ch: u32, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(payload.len() + 2 * HEADER);
    v.push(ty);
    v.extend_from_slice(&ch.to_be_bytes());
    v.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    v.extend_from_slice(payload);
    if v.len() % 64 == 0 {
        v.extend_from_slice(&[NOP, 0, 0, 0, 0, 0, 0, 0, 0]);
    }
    v
}

/// Splits a byte stream into frames; returns how much was used.
fn parse(buf: &[u8], mut f: impl FnMut(u8, u32, &[u8])) -> io::Result<usize> {
    let mut at = 0;
    while buf.len() - at >= HEADER {
        let ty = buf[at];
        let ch = u32::from_be_bytes(buf[at + 1..at + 5].try_into().unwrap());
        let n = u32::from_be_bytes(buf[at + 5..at + 9].try_into().unwrap()) as usize;
        if n > 1 << 20 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad frame"));
        }
        if buf.len() - at < HEADER + n {
            break;
        }
        f(ty, ch, &buf[at + HEADER..at + HEADER + n]);
        at += HEADER + n;
    }
    Ok(at)
}

fn endpoints(dev: &Device<Context>) -> rusb::Result<(u8, u8, u8)> {
    let cfg = dev.active_config_descriptor()?;
    for iface in cfg.interfaces() {
        for d in iface.descriptors() {
            if d.class_code() != 0xff || d.sub_class_code() == 0x42 {
                continue; // not the accessory one (adb is ff/42)
            }
            let (mut i, mut o) = (None, None);
            for e in d.endpoint_descriptors() {
                if e.transfer_type() == TransferType::Bulk {
                    match e.direction() {
                        Direction::In => i = Some(e.address()),
                        Direction::Out => o = Some(e.address()),
                    }
                }
            }
            if let (Some(i), Some(o)) = (i, o) {
                return Ok((d.interface_number(), i, o));
            }
        }
    }
    Err(rusb::Error::NotFound)
}

enum Up {
    Open(u32),
    Data(u32, Vec<u8>),
    Close(u32),
    Hello,
}

/// Runs the link over one accessory until it's unplugged.
fn bridge(dev: &Device<Context>, port: u16, rt: &tokio::runtime::Handle) -> rusb::Result<()> {
    let (iface, ep_in, ep_out) = endpoints(dev)?;
    let h: Arc<DeviceHandle<Context>> = Arc::new(dev.open()?);
    let _ = h.set_auto_detach_kernel_driver(true);
    h.claim_interface(iface)?;
    info!(port, "USB link ready (accessory mode, no USB debugging needed)");

    // Writer: one thread, whole frames.
    let (wtx, wrx) = std_mpsc::sync_channel::<Vec<u8>>(256);
    let hw = h.clone();
    std::thread::Builder::new()
        .name("mira-aoa-write".into())
        .spawn(move || {
            for b in wrx {
                if hw.write_bulk(ep_out, &b, Duration::ZERO).is_err() {
                    return;
                }
            }
        })
        .ok();

    // Channels ↔ loopback TCP, on the runtime.
    let (utx, urx) = mpsc::unbounded_channel::<Up>();
    rt.spawn(channels(urx, wtx, port));

    // Reader: this thread (blocking, no timeout: no partial transfers lost).
    let mut buf = vec![0u8; 16 * 1024];
    let mut pending: Vec<u8> = Vec::new();
    let res = loop {
        match h.read_bulk(ep_in, &mut buf, Duration::ZERO) {
            Ok(n) => {
                pending.extend_from_slice(&buf[..n]);
                let used = parse(&pending, |ty, ch, p| {
                    let _ = utx.send(match ty {
                        OPEN => Up::Open(ch),
                        DATA => Up::Data(ch, p.to_vec()),
                        CLOSE => Up::Close(ch),
                        HELLO => Up::Hello,
                        _ => return,
                    });
                });
                match used {
                    Ok(u) => {
                        pending.drain(..u);
                    }
                    Err(_) => break Err(rusb::Error::Io),
                }
            }
            Err(rusb::Error::Timeout | rusb::Error::Interrupted) => {}
            Err(rusb::Error::NoDevice) => break Ok(()),
            Err(e) => break Err(e),
        }
    };
    let _ = h.release_interface(iface);
    res
}

async fn channels(mut up: mpsc::UnboundedReceiver<Up>, wtx: std_mpsc::SyncSender<Vec<u8>>, port: u16) {
    let mut open: HashMap<u32, mpsc::Sender<Vec<u8>>> = HashMap::new();
    let send = move |w: &std_mpsc::SyncSender<Vec<u8>>, b: Vec<u8>| {
        let w = w.clone();
        // The writer thread may block on USB; don't stall the runtime.
        tokio::task::spawn_blocking(move || w.send(b).is_ok())
    };
    while let Some(m) = up.recv().await {
        match m {
            Up::Hello => open.clear(), // the app restarted: old channels are gone
            Up::Open(ch) => {
                let (tx, mut rx) = mpsc::channel::<Vec<u8>>(64);
                open.insert(ch, tx);
                let w = wtx.clone();
                tokio::spawn(async move {
                    let Ok(tcp) = tokio::net::TcpStream::connect(("127.0.0.1", port)).await else {
                        let _ = send(&w, frame(CLOSE, ch, &[])).await;
                        return;
                    };
                    let _ = tcp.set_nodelay(true);
                    let (mut r, mut wr) = tcp.into_split();
                    let w2 = w.clone();
                    // Phone → daemon.
                    let down = tokio::spawn(async move {
                        while let Some(b) = rx.recv().await {
                            if wr.write_all(&b).await.is_err() {
                                break;
                            }
                        }
                    });
                    // Daemon → phone.
                    let mut buf = vec![0u8; CHUNK];
                    loop {
                        match r.read(&mut buf).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if !send(&w2, frame(DATA, ch, &buf[..n])).await.unwrap_or(false) {
                                    break;
                                }
                            }
                        }
                    }
                    let _ = send(&w2, frame(CLOSE, ch, &[])).await;
                    down.abort();
                });
            }
            Up::Data(ch, b) => {
                if let Some(tx) = open.get(&ch)
                    && tx.send(b).await.is_err()
                {
                    open.remove(&ch);
                }
            }
            Up::Close(ch) => {
                open.remove(&ch); // dropping the sender ends the TCP side
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_and_never_end_on_64() {
        for n in 0..300 {
            let p: Vec<u8> = (0..n).map(|i| i as u8).collect();
            let f = frame(DATA, 7, &p);
            assert_ne!(f.len() % 64, 0, "payload {n}");
            let mut got = Vec::new();
            let used = parse(&f, |ty, ch, b| got.push((ty, ch, b.to_vec()))).unwrap();
            assert_eq!(used, f.len());
            assert_eq!(got[0], (DATA, 7, p));
            assert!(got[1..].iter().all(|g| g.0 == NOP));
        }
    }

    #[test]
    fn partial_frames_wait_for_more() {
        let f = frame(OPEN, 3, b"hello");
        let used = parse(&f[..f.len() - 1], |_, _, _| panic!("too early")).unwrap();
        assert_eq!(used, 0);
    }
}
