//! WASAPI shared-mode streams with automatic format conversion.

use crate::{PlatformError, Result};
use ::windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use ::windows::Win32::Media::Audio::*;
use ::windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use ::windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, STGM_READ};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const BUFFER_100NS: i64 = 1_000_000; // 100 ms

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

fn name(dev: &IMMDevice) -> String {
    unsafe {
        dev.OpenPropertyStore(STGM_READ)
            .and_then(|s| s.GetValue(&PKEY_Device_FriendlyName))
            .ok()
            .and_then(|pv| super::audio::take_pwstr(PropVariantToStringAlloc(&pv).ok()?))
            .unwrap_or_default()
    }
}

fn find_render(hint: &str) -> Result<(IMMDevice, String)> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let coll = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let want = hint.to_lowercase();
        let mut names = Vec::new();
        for i in 0..coll.GetCount()? {
            let dev = coll.Item(i)?;
            let n = name(&dev);
            if n.to_lowercase().contains(&want) {
                return Ok((dev, n));
            }
            names.push(n);
        }
        Err(PlatformError::Other(format!(
            "no output device matching “{hint}” (have: {}). Install a virtual audio driver, e.g. VirtualDrivers/Virtual-Audio-Driver",
            names.join(", ")
        )))
    }
}

pub fn capture(
    rate: u32,
    channels: u16,
    stop: Arc<AtomicBool>,
    mut on_chunk: impl FnMut(&[u8]) + Send + 'static,
) -> Result<()> {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();
    super::com_thread("mira-pcm-capture", move || {
        let setup = || -> Result<(IAudioClient, IAudioCaptureClient)> {
            unsafe {
                let en: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
                let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
                let fmt = format(rate, channels);
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    BUFFER_100NS,
                    0,
                    &fmt,
                    None,
                )?;
                let cap: IAudioCaptureClient = client.GetService()?;
                client.Start()?;
                Ok((client, cap))
            }
        };
        let (client, cap) = match setup() {
            Ok(x) => {
                let _ = ready_tx.send(Ok(()));
                x
            }
            Err(e) => {
                let _ = ready_tx.send(Err(e));
                return;
            }
        };
        let block = channels as usize * 2;
        let chunk = rate as usize / 50 * block; // 20 ms
        let mut acc: Vec<u8> = Vec::with_capacity(chunk * 4);
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
            unsafe {
                while cap.GetNextPacketSize().unwrap_or(0) > 0 {
                    let mut data: *mut u8 = std::ptr::null_mut();
                    let (mut frames, mut flags) = (0u32, 0u32);
                    if cap
                        .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                        .is_err()
                    {
                        break;
                    }
                    let n = frames as usize * block;
                    if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null() {
                        acc.resize(acc.len() + n, 0);
                    } else {
                        acc.extend_from_slice(std::slice::from_raw_parts(data, n));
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
    ready_rx
        .recv()
        .map_err(|_| PlatformError::Other("capture thread died".into()))?
}

pub fn play(hint: &str, rate: u32, channels: u16) -> Result<crate::pcm::Playback> {
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(64);
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<String>>();
    let hint = hint.to_string();
    super::com_thread("mira-pcm-play", move || {
        let setup = || -> Result<(IAudioClient, IAudioRenderClient, u32, String)> {
            unsafe {
                let (dev, n) = find_render(&hint)?;
                let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
                let fmt = format(rate, channels);
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    BUFFER_100NS,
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
        let max_queue = rate as usize / 5 * block; // 200 ms: drop older audio
        let mut queue: VecDeque<u8> = VecDeque::new();
        loop {
            // Collect what arrived; stop when the sender is gone.
            loop {
                match rx.try_recv() {
                    Ok(b) => queue.extend(b),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        unsafe {
                            let _ = client.Stop();
                        }
                        return;
                    }
                }
            }
            if queue.len() > max_queue {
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
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    let device = ready_rx
        .recv()
        .map_err(|_| PlatformError::Other("playback thread died".into()))??;
    Ok(crate::pcm::Playback { tx, device })
}
