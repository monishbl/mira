//! Audio files → 48 kHz s16le stereo with the Media Foundation Source
//! Reader (decodes to float in the file's own rate and channels; the Source
//! Reader doesn't resample, so [`Converter`] does).

use super::pcm::{Converter, SampleKind};
use crate::{PlatformError, Result};
use ::windows::Win32::Media::MediaFoundation::*;
use ::windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use ::windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use ::windows::Win32::System::Variant::{VT_I8, VT_UI8};
use ::windows::core::{GUID, HSTRING};

const STREAM: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

fn startup() -> Result<()> {
    static ONCE: std::sync::OnceLock<std::result::Result<(), String>> = std::sync::OnceLock::new();
    // SAFETY: COM on this thread (a second init is harmless), MF once per process.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    ONCE.get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE).map_err(|e| e.to_string()) })
        .clone()
        .map_err(PlatformError::Other)
}

pub struct Decoder {
    reader: IMFSourceReader,
    conv: Converter,
    /// Skip decoded audio before this (100 ns units; seeks land early).
    skip_until: i64,
    rate: u32,
    channels: u16,
    pub duration_ms: Option<u64>,
}

impl Decoder {
    pub fn open(path: &std::path::Path, start_ms: u64) -> Result<Self> {
        startup()?;
        // SAFETY: COM calls on this thread; everything is owned here.
        unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(STREAM, true)?;
            let want = MFCreateMediaType()?;
            want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            want.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            reader.SetCurrentMediaType(STREAM, None, &want)?;
            let got = reader.GetCurrentMediaType(STREAM)?;
            let rate = got.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
            let channels = got.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? as u16;
            let duration_ms = reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
                .ok()
                .and_then(|pv| {
                    let v = &pv.Anonymous.Anonymous;
                    (v.vt == VT_UI8).then(|| v.Anonymous.uhVal / 10_000)
                });
            let skip_until = start_ms as i64 * 10_000;
            if start_ms > 0 {
                let mut pv = PROPVARIANT::default();
                (*pv.Anonymous.Anonymous).vt = VT_I8;
                (*pv.Anonymous.Anonymous).Anonymous.hVal = skip_until;
                reader.SetCurrentPosition(&GUID::zeroed(), &pv)?;
            }
            Ok(Self { reader, conv: Converter::new(SampleKind::F32, rate, channels, 48_000, 2), skip_until, rate, channels, duration_ms })
        }
    }

    pub fn read(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            let (mut flags, mut ts) = (0u32, 0i64);
            let mut sample: Option<IMFSample> = None;
            // SAFETY: out-pointers to locals.
            unsafe { self.reader.ReadSample(STREAM, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample))? };
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return Err(PlatformError::Other("the file couldn't be decoded".into()));
            }
            let Some(sample) = sample else { continue };
            // SAFETY: the buffer is locked while read.
            let bytes = unsafe {
                let buf = sample.ConvertToContiguousBuffer()?;
                let (mut p, mut len) = (std::ptr::null_mut(), 0u32);
                buf.Lock(&mut p, None, Some(&mut len))?;
                let v = std::slice::from_raw_parts(p, len as usize).to_vec();
                let _ = buf.Unlock();
                v
            };
            let frame = self.channels as usize * 4;
            let mut data = &bytes[..bytes.len() / frame * frame];
            if ts < self.skip_until {
                let skip = ((self.skip_until - ts) as u128 * self.rate as u128 / 10_000_000) as usize * frame;
                data = &data[skip.min(data.len())..];
            }
            let mut out = Vec::with_capacity(data.len());
            self.conv.push(data, &mut out);
            if !out.is_empty() {
                return Ok(Some(out));
            }
        }
    }
}
