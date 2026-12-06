//! WASAPI shared-mode streams in s16le at the rate and channel count asked
//! for. Windows converts (`AUTOCONVERTPCM`) where it can; where it refuses
//! (some loopback / capture endpoints) the stream runs in the device's mix
//! format and [`Converter`] does it.

use crate::{PlatformError, Result};
use ::windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use ::windows::Win32::Media::Audio::*;
use ::windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use ::windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const BUFFER_100NS: i64 = 1_000_000; // 100 ms
/// The device buffer for realtime playback (the phone mic): 30 ms.
const LIVE_BUFFER_100NS: i64 = 300_000;
const WAVE_FORMAT_IEEE_FLOAT: u32 = 3;
const WAVE_FORMAT_EXTENSIBLE: u32 = 0xFFFE;
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: ::windows::core::GUID = ::windows::core::GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

fn format(rate: u32, channels: u16) -> WAVEFORMATEX {
    let block = channels * 2;
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: channels,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: rate * block as u32,
        nBlockAlign: block,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}

pub(crate) fn name(dev: &IMMDevice) -> String {
    unsafe {
        dev.OpenPropertyStore(STGM_READ)
            .and_then(|s| s.GetValue(&PKEY_Device_FriendlyName))
            .ok()
            .and_then(|pv| super::audio::take_pwstr(PropVariantToStringAlloc(&pv).ok()?))
            .unwrap_or_default()
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    Ok(unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? })
}

/// Active endpoints of one direction: (id, friendly name).
pub(crate) fn endpoints(flow: EDataFlow) -> Result<Vec<(String, String)>> {
    unsafe {
        let coll = enumerator()?.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        let mut out = Vec::new();
        for i in 0..coll.GetCount()? {
            let dev = coll.Item(i)?;
            if let Some(id) = super::audio::take_pwstr(dev.GetId()?) {
                out.push((id, name(&dev)));
            }
        }
        Ok(out)
    }
}

/// The output whose name contains `hint` (case-insensitive), or whose id
/// is `hint`; "" = the default output.
fn find_render(hint: &str) -> Result<(IMMDevice, String)> {
    unsafe {
        let en = enumerator()?;
        if hint.trim().is_empty() {
            let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let n = name(&dev);
            return Ok((dev, n));
        }
        let coll = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let want = hint.to_lowercase();
        let mut names = Vec::new();
        for i in 0..coll.GetCount()? {
            let dev = coll.Item(i)?;
            let n = name(&dev);
            let id = dev.GetId().ok().and_then(super::audio::take_pwstr).unwrap_or_default();
            if id == hint || n.to_lowercase().contains(&want) {
                return Ok((dev, n));
            }
            names.push(n);
        }
        Err(PlatformError::Other(format!(
            "no output device matching “{hint}” (have: {}). {}",
            names.join(", "),
            crate::pcm::CABLE_HELP
        )))
    }
}

// ---- virtual cables -------------------------------------------------------------

/// Known virtual audio cables, best first: (product, what its playback
/// side's name contains).
const CABLES: &[(&str, &[&str])] = &[
    // Newer VB-CABLE packs name the playback side "Speakers (VB-Audio
    // Virtual Cable)" on some PCs instead of "CABLE Input (…)".
    ("VB-CABLE", &["cable input", "cable-a input", "cable-b input", "cable-c input", "cable-d input", "(vb-audio virtual cable)"]),
    ("Hi-Fi Cable", &["hi-fi cable input"]),
    ("Virtual Audio Cable", &["virtual audio cable", "virtual cable"]),
    ("Virtual Audio Driver", &["virtual audio driver", "virtual speaker"]),
    ("VoiceMeeter", &["voicemeeter input", "voicemeeter aux input", "voicemeeter vaio3 input"]),
];

/// "CABLE Input (VB-Audio Virtual Cable)" → "vb-audio virtual cable".
fn tag(name: &str) -> String {
    match (name.rfind('('), name.rfind(')')) {
        (Some(a), Some(b)) if b > a => name[a + 1..b].trim().to_lowercase(),
        _ => String::new(),
    }
}

/// The capture side that pairs with output `render` among `inputs`.
pub(crate) fn pair(render: &str, inputs: &[(String, String)]) -> Option<String> {
    let t = tag(render);
    let r = render.to_lowercase();
    let same: Vec<&String> = inputs.iter().map(|(_, n)| n).filter(|n| !t.is_empty() && tag(n) == t).collect();
    // "CABLE-A Input" ↔ "CABLE-A Output", "VoiceMeeter Aux Input" ↔ "… Aux Output".
    let mirrored = r.replace("input", "output");
    same.iter()
        .find(|n| n.to_lowercase() == mirrored)
        .or_else(|| same.iter().find(|n| { let l = n.to_lowercase(); l.contains("output") || l.contains("microphone") || l.contains("mic") }))
        .or_else(|| same.first())
        .map(|n| n.to_string())
        // Virtual Audio Cable names both sides "Line 1 (Virtual Audio Cable)".
        .or_else(|| inputs.iter().find(|(_, n)| n.eq_ignore_ascii_case(render)).map(|(_, n)| n.clone()))
}

pub(crate) fn classify(render: &str) -> Option<(usize, &'static str)> {
    let l = render.to_lowercase();
    CABLES.iter().enumerate().find(|(_, (_, pats))| pats.iter().any(|p| l.contains(p))).map(|(i, (p, _))| (i, *p))
}

pub fn virtual_cables() -> Result<Vec<crate::pcm::VirtualCable>> {
    let outs = endpoints(eRender)?;
    let ins = endpoints(eCapture)?;
    let mut v: Vec<(usize, crate::pcm::VirtualCable)> = outs
        .iter()
        .filter_map(|(id, n)| {
            let (rank, product) = classify(n)?;
            Some((rank, crate::pcm::VirtualCable { product: product.into(), render: n.clone(), render_id: id.clone(), capture: pair(n, &ins) }))
        })
        .collect();
    // VB-CABLE's extra "CABLE In 16ch" endpoint after its stereo one.
    v.sort_by_key(|(r, c)| (*r, c.render.to_lowercase().replace(' ', "").contains("16ch"), c.render.clone()));
    Ok(v.into_iter().map(|(_, c)| c).collect())
}

// ---- format conversion ---------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SampleKind {
    F32,
    I16,
    I24,
    I32,
}

/// Interleaved samples of any WASAPI mix format → s16le at another rate
/// and channel count (linear interpolation: fine for speech and monitoring).
pub(crate) struct Converter {
    kind: SampleKind,
    in_rate: u32,
    in_ch: usize,
    out_rate: u32,
    out_ch: usize,
    /// Read position (in input frames) relative to `prev`.
    pos: f64,
    /// The last input frame of the previous call (mapped to out_ch).
    prev: Option<Vec<f32>>,
}

impl Converter {
    pub(crate) fn new(kind: SampleKind, in_rate: u32, in_ch: u16, out_rate: u32, out_ch: u16) -> Self {
        Self { kind, in_rate, in_ch: in_ch.max(1) as usize, out_rate, out_ch: out_ch.max(1) as usize, pos: 0.0, prev: None }
    }

    fn sample(&self, b: &[u8], i: usize) -> f32 {
        match self.kind {
            SampleKind::F32 => f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()),
            SampleKind::I16 => i16::from_le_bytes(b[i * 2..i * 2 + 2].try_into().unwrap()) as f32 / 32768.0,
            SampleKind::I24 => {
                let s = &b[i * 3..i * 3 + 3];
                (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0
            }
            SampleKind::I32 => i32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()) as f32 / 2_147_483_648.0,
        }
    }

    fn width(&self) -> usize {
        match self.kind {
            SampleKind::I16 => 2,
            SampleKind::I24 => 3,
            _ => 4,
        }
    }

    /// Appends the converted `input` (whole frames) to `out` as s16le.
    pub(crate) fn push(&mut self, input: &[u8], out: &mut Vec<u8>) {
        let frames = input.len() / (self.width() * self.in_ch);
        let mut f: Vec<Vec<f32>> = Vec::with_capacity(frames + 1);
        if let Some(p) = self.prev.take() {
            f.push(p);
        }
        for i in 0..frames {
            let s = |c: usize| self.sample(input, i * self.in_ch + c.min(self.in_ch - 1));
            f.push(match (self.in_ch, self.out_ch) {
                (a, 1) if a >= 2 => vec![(s(0) + s(1)) * 0.5],
                (_, n) => (0..n).map(s).collect(),
            });
        }
        if f.is_empty() {
            return;
        }
        // Each output frame interpolates two neighbouring input frames; the
        // last input frame waits for the next call (as `prev`).
        let step = self.in_rate as f64 / self.out_rate as f64;
        let mut t = self.pos;
        while (t as usize) + 1 < f.len() {
            let i = t as usize;
            let frac = (t - i as f64) as f32;
            let (a, b) = (&f[i], &f[i + 1]);
            for c in 0..self.out_ch {
                let v = a[c] + (b[c] - a[c]) * frac;
                out.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
            }
            t += step;
        }
        self.pos = (t - (f.len() - 1) as f64).max(0.0);
        self.prev = f.pop();
    }
}

/// What a device's mix format is, as a [`Converter`] reads it.
unsafe fn mix_kind(fmt: *const WAVEFORMATEX) -> (SampleKind, u32, u16) {
    unsafe {
        // Packed structs: copy the fields out.
        let f: WAVEFORMATEX = std::ptr::read_unaligned(fmt);
        let tag = f.wFormatTag as u32;
        let sub = || std::ptr::read_unaligned(std::ptr::addr_of!((*(fmt as *const WAVEFORMATEXTENSIBLE)).SubFormat));
        let float = tag == WAVE_FORMAT_IEEE_FLOAT || (tag == WAVE_FORMAT_EXTENSIBLE && sub() == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT);
        let bits = f.wBitsPerSample;
        let kind = match (float, bits) {
            (true, _) => SampleKind::F32,
            (false, 16) => SampleKind::I16,
            (false, 24) => SampleKind::I24,
            _ => SampleKind::I32,
        };
        let (rate, ch) = (f.nSamplesPerSec, f.nChannels);
        (kind, rate, ch)
    }
}

// ---- capture --------------------------------------------------------------------

/// What to record.
pub enum From {
    /// What the default output plays.
    Loopback,
    /// A microphone by endpoint id; None = the default one.
    Input(Option<String>),
}

pub fn capture(
    from: From,
    rate: u32,
    channels: u16,
    stop: Arc<AtomicBool>,
    mut on_chunk: impl FnMut(&[u8]) + Send + 'static,
) -> Result<()> {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();
    super::com_thread("mira-pcm-capture", move || {
        let setup = || -> Result<(IAudioClient, IAudioCaptureClient, Option<Converter>)> {
            unsafe {
                let en = enumerator()?;
                let (dev, flags) = match &from {
                    From::Loopback => (en.GetDefaultAudioEndpoint(eRender, eConsole)?, AUDCLNT_STREAMFLAGS_LOOPBACK),
                    From::Input(None) => (en.GetDefaultAudioEndpoint(eCapture, eCommunications)?, 0),
                    From::Input(Some(id)) => {
                        let w: Vec<u16> = id.encode_utf16().chain([0]).collect();
                        (en.GetDevice(::windows::core::PCWSTR(w.as_ptr()))?, 0)
                    }
                };
                let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
                let fmt = format(rate, channels);
                let conv = match client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    flags | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    BUFFER_100NS,
                    0,
                    &fmt,
                    None,
                ) {
                    Ok(()) => None,
                    Err(e) => {
                        // Refused: a fresh client in the device's own format.
                        tracing::debug!(%e, "WASAPI won't convert; converting in Mira");
                        let client2: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
                        let mix = client2.GetMixFormat()?;
                        let (kind, r, c) = mix_kind(mix);
                        let res = client2.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER_100NS, 0, mix, None);
                        CoTaskMemFree(Some(mix as *const _));
                        res?;
                        let cap: IAudioCaptureClient = client2.GetService()?;
                        client2.Start()?;
                        return Ok((client2, cap, Some(Converter::new(kind, r, c, rate, channels))));
                    }
                };
                let cap: IAudioCaptureClient = client.GetService()?;
                client.Start()?;
                Ok((client, cap, conv))
            }
        };
        let (client, cap, mut conv) = match setup() {
            Ok(x) => {
                let _ = ready_tx.send(Ok(()));
                x
            }
            Err(e) => {
                let _ = ready_tx.send(Err(e));
                return;
            }
        };
        // Bytes per frame as delivered (the device's format when converting).
        let in_block = unsafe {
            match &conv {
                None => channels as usize * 2,
                Some(_) => client.GetMixFormat().map(|m| { let b = std::ptr::read_unaligned(m).nBlockAlign as usize; CoTaskMemFree(Some(m as *const _)); b }).unwrap_or(8),
            }
        };
        let block = channels as usize * 2;
        let chunk = rate as usize / 50 * block; // 20 ms
        let mut acc: Vec<u8> = Vec::with_capacity(chunk * 4);
        let mut silent: Vec<u8> = Vec::new();
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
            unsafe {
                while cap.GetNextPacketSize().unwrap_or(0) > 0 {
                    let mut data: *mut u8 = std::ptr::null_mut();
                    let (mut frames, mut flags) = (0u32, 0u32);
                    if cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None).is_err() {
                        break;
                    }
                    let n = frames as usize * in_block;
                    let bytes: &[u8] = if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null() {
                        silent.resize(n, 0);
                        &silent
                    } else {
                        std::slice::from_raw_parts(data, n)
                    };
                    match conv.as_mut() {
                        Some(c) => c.push(bytes, &mut acc),
                        None => acc.extend_from_slice(bytes),
                    }
                    let _ = cap.ReleaseBuffer(frames);
                }
            }
            while acc.len() >= chunk {
                on_chunk(&acc[..chunk]);
                acc.drain(..chunk);
            }
        }
        unsafe {
            let _ = client.Stop();
        }
    });
    ready_rx.recv().map_err(|_| PlatformError::Other("capture thread died".into()))?
}

// ---- playback -------------------------------------------------------------------

/// `live`: realtime audio (the phone mic) — a small device buffer and at
/// most ~60 ms queued, older audio dropped: every millisecond here is delay
/// in the call. Otherwise (clips) the sender is paced by
/// [`crate::pcm::Playback::send`] and nothing is dropped; when the sender
/// goes, what's queued still plays out.
pub fn play(hint: &str, rate: u32, channels: u16, live: bool) -> Result<crate::pcm::Playback> {
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(if live { 64 } else { 4 });
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<String>>();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let hint = hint.to_string();
    let cut = Arc::new(AtomicBool::new(false));
    let cut2 = cut.clone();
    super::com_thread("mira-pcm-play", move || {
        let setup = || -> Result<(IAudioClient, IAudioRenderClient, u32, String)> {
            unsafe {
                let (dev, n) = find_render(&hint)?;
                let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
                let fmt = format(rate, channels);
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    if live { LIVE_BUFFER_100NS } else { BUFFER_100NS },
                    0,
                    &fmt,
                    None,
                )?;
                let size = client.GetBufferSize()?;
                let render: IAudioRenderClient = client.GetService()?;
                client.Start()?;
                Ok((client, render, size, n))
            }
        };
        let (client, render, size, n) = match setup() {
            Ok(x) => x,
            Err(e) => {
                let _ = ready_tx.send(Err(e));
                return;
            }
        };
        let _ = ready_tx.send(Ok(n));
        let block = channels as usize * 2;
        // Live: ~60 ms (three phone packets) absorbs USB/Wi-Fi jitter;
        // clips: 200 ms between refills.
        let max_queue = if live { rate as usize * 60 / 1000 * block } else { rate as usize / 5 * block };
        let mut queue: VecDeque<u8> = VecDeque::new();
        let mut ended: Option<Instant> = None;
        loop {
            if cut2.load(Ordering::Relaxed) {
                unsafe {
                    let _ = client.Stop();
                }
                let _ = done_tx.send(());
                return;
            }
            if ended.is_none() {
                loop {
                    // Paced mode: take more only while little is queued.
                    if !live && queue.len() >= max_queue {
                        break;
                    }
                    match rx.try_recv() {
                        Ok(b) => queue.extend(b),
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            ended = Some(Instant::now());
                            break;
                        }
                    }
                }
            }
            if live && queue.len() > max_queue {
                let extra = (queue.len() - max_queue) / block * block;
                queue.drain(..extra);
            }
            unsafe {
                let padding = client.GetCurrentPadding().unwrap_or(size);
                let frames = ((size - padding) as usize).min(queue.len() / block);
                if frames > 0
                    && let Ok(buf) = render.GetBuffer(frames as u32)
                {
                    let out = std::slice::from_raw_parts_mut(buf, frames * block);
                    for (o, b) in out.iter_mut().zip(queue.drain(..frames * block)) {
                        *o = b;
                    }
                    let _ = render.ReleaseBuffer(frames as u32, 0);
                }
                if let Some(t) = ended {
                    // Live streams stop at once; clips play out what's queued
                    // and what the device still holds (bounded, in case the
                    // device stalls).
                    let drained = queue.len() < block && padding == 0;
                    if live || drained || t.elapsed() > Duration::from_secs(3) {
                        let _ = client.Stop();
                        let _ = done_tx.send(());
                        return;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    let device = ready_rx.recv().map_err(|_| PlatformError::Other("playback thread died".into()))??;
    Ok(crate::pcm::Playback { tx: Some(tx), device, done: Some(done_rx), cut })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_float_stereo_48k_to_s16() {
        let mut c = Converter::new(SampleKind::F32, 48_000, 2, 48_000, 2);
        let input: Vec<u8> = [0.5f32, -0.5, 0.25, -0.25].iter().flat_map(|f| f.to_le_bytes()).collect();
        let mut out = Vec::new();
        c.push(&input, &mut out);
        c.push(&input, &mut out);
        assert_eq!(out.len() % 4, 0);
        assert!(out.len() >= 8);
    }

    #[test]
    fn pairs_cables() {
        let ins = vec![("1".into(), "CABLE Output (VB-Audio Virtual Cable)".to_string()), ("2".into(), "Microphone (Realtek)".to_string())];
        assert_eq!(pair("CABLE Input (VB-Audio Virtual Cable)", &ins).as_deref(), Some("CABLE Output (VB-Audio Virtual Cable)"));
        assert_eq!(classify("CABLE Input (VB-Audio Virtual Cable)").map(|c| c.1), Some("VB-CABLE"));
        assert!(classify("Speakers (Realtek)").is_none());
        // VB-CABLE pack 46 as installed silently on Windows 11.
        assert_eq!(classify("Speakers (VB-Audio Virtual Cable)").map(|c| c.1), Some("VB-CABLE"));
        let ins46 = vec![("x".to_string(), "CABLE Output (VB-Audio Virtual Cable)".to_string())];
        assert_eq!(pair("Speakers (VB-Audio Virtual Cable)", &ins46).as_deref(), Some("CABLE Output (VB-Audio Virtual Cable)"));
    }
}
