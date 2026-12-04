//! The COM server: class factory → `IMFActivate` → media source → one
//! NV12 stream. Modelled on Microsoft's VirtualCamera sample
//! (SimpleMediaSource) and smourier/VCamSample, CPU path only.

#![allow(non_snake_case)]

use crate::*;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicPtr, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_INVALIDARG, E_POINTER, ERROR_SUCCESS, HANDLE, HINSTANCE, HLOCAL,
    HMODULE, INVALID_HANDLE_VALUE, LocalFree, S_FALSE, S_OK,
};
use windows::Win32::Media::KernelStreaming::{IKsControl, IKsControl_Impl, KSIDENTIFIER, PINNAME_VIDEO_CAPTURE};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW, PAGE_READWRITE,
};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, REG_SZ, RegDeleteTreeW, RegSetKeyValueW};
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::core::{BOOL, GUID, HRESULT, IUnknown, Interface, PCWSTR, Ref, Result, implement};

const CLSID_GUID: GUID = GUID::from_u128(CLSID);
/// HRESULT_FROM_WIN32(ERROR_SET_NOT_FOUND): "no such property set".
const SET_NOT_FOUND: HRESULT = HRESULT(0x8007_0492_u32 as i32);

static MODULE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

// ---- exports ----------------------------------------------------------------

#[unsafe(no_mangle)]
extern "system" fn DllMain(module: HINSTANCE, reason: u32, _: *mut c_void) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        MODULE.store(module.0, Ordering::Relaxed);
    }
    BOOL(1)
}

/// # Safety
/// COM calls it with valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(clsid: *const GUID, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if clsid.is_null() || iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: checked above.
    unsafe {
        *out = std::ptr::null_mut();
        if *clsid != CLSID_GUID {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let f: IClassFactory = Factory.into();
        f.query(iid, out)
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    // The Frame Server keeps sources around; staying loaded is the safe answer.
    S_FALSE
}

/// Writes `HKLM\SOFTWARE\Classes\CLSID\{…}\InprocServer32` (needs an
/// elevated `regsvr32`).
#[unsafe(no_mangle)]
pub extern "system" fn DllRegisterServer() -> HRESULT {
    let mut buf = [0u16; 1024];
    // SAFETY: MODULE is this DLL's handle (set in DllMain).
    let n = unsafe { GetModuleFileNameW(Some(HMODULE(MODULE.load(Ordering::Relaxed))), &mut buf) } as usize;
    if n == 0 || n >= buf.len() {
        return E_FAIL;
    }
    let path = String::from_utf16_lossy(&buf[..n]);
    let key = format!("SOFTWARE\\Classes\\CLSID\\{CLSID_STR}");
    let set = |sub: &str, name: Option<&str>, value: &str| -> HRESULT {
        let (sub, value) = (wide(sub), wide(value));
        let name = name.map(wide);
        // SAFETY: NUL-terminated buffers that outlive the call.
        let r = unsafe {
            RegSetKeyValueW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(sub.as_ptr()),
                name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr())),
                REG_SZ.0,
                Some(value.as_ptr().cast()),
                (value.len() * 2) as u32,
            )
        };
        if r == ERROR_SUCCESS { S_OK } else { r.to_hresult() }
    };
    let inproc = format!("{key}\\InprocServer32");
    for hr in [set(&key, None, "Mira Phone Camera"), set(&inproc, None, &path), set(&inproc, Some("ThreadingModel"), "Both")] {
        if hr.is_err() {
            return hr;
        }
    }
    S_OK
}

#[unsafe(no_mangle)]
pub extern "system" fn DllUnregisterServer() -> HRESULT {
    let key = wide(&format!("SOFTWARE\\Classes\\CLSID\\{CLSID_STR}"));
    // SAFETY: NUL-terminated.
    let r = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, PCWSTR(key.as_ptr())) };
    if r == ERROR_SUCCESS || r.0 == 2 { S_OK } else { r.to_hresult() }
}

// ---- class factory ----------------------------------------------------------

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, iid: *const GUID, out: *mut *mut c_void) -> Result<()> {
        if out.is_null() || iid.is_null() {
            return Err(E_POINTER.into());
        }
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let a: IMFActivate = Activate::new()?.into();
        // SAFETY: checked above.
        unsafe { a.query(iid, out).ok() }
    }

    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

// ---- activate -----------------------------------------------------------------

#[implement(IMFActivate)]
struct Activate {
    attrs: IMFAttributes,
    source: Mutex<Option<IMFMediaSource>>,
}

impl Activate {
    fn new() -> Result<Self> {
        let mut attrs = None;
        // SAFETY: out pointer on the stack.
        unsafe { MFCreateAttributes(&mut attrs, 4)? };
        let attrs = attrs.ok_or(windows::core::Error::from(E_FAIL))?;
        // SAFETY: plain attribute calls.
        unsafe { attrs.SetGUID(&MFT_TRANSFORM_CLSID_Attribute, &CLSID_GUID)? };
        Ok(Self { attrs, source: Mutex::new(None) })
    }
}

/// Forwards an `IMFAttributes` method to the inner store through its vtable
/// (the arguments are already in ABI form).
macro_rules! fwd {
    ($s:ident, $m:ident $(, $a:expr)*) => {
        // SAFETY: same arguments the caller gave us, to the same method.
        unsafe { (Interface::vtable(&$s.attrs).$m)(Interface::as_raw(&$s.attrs) $(, $a)*).ok() }
    };
}
macro_rules! fwd_out {
    ($s:ident, $m:ident $(, $a:expr)*) => {{
        let mut out = Default::default();
        // SAFETY: as above, plus an out value on the stack.
        unsafe { (Interface::vtable(&$s.attrs).$m)(Interface::as_raw(&$s.attrs) $(, $a)*, &mut out).ok()? };
        Ok(out)
    }};
}

fn raw<T: Interface>(r: &Ref<T>) -> *mut c_void {
    r.as_ref().map_or(std::ptr::null_mut(), |i| i.as_raw())
}

impl IMFAttributes_Impl for Activate_Impl {
    fn GetItem(&self, k: *const GUID, v: *mut PROPVARIANT) -> Result<()> {
        fwd!(self, GetItem, k, v)
    }
    fn GetItemType(&self, k: *const GUID) -> Result<MF_ATTRIBUTE_TYPE> {
        fwd_out!(self, GetItemType, k)
    }
    fn CompareItem(&self, k: *const GUID, v: *const PROPVARIANT) -> Result<BOOL> {
        fwd_out!(self, CompareItem, k, v)
    }
    fn Compare(&self, theirs: Ref<IMFAttributes>, t: MF_ATTRIBUTES_MATCH_TYPE) -> Result<BOOL> {
        fwd_out!(self, Compare, raw(&theirs), t)
    }
    fn GetUINT32(&self, k: *const GUID) -> Result<u32> {
        fwd_out!(self, GetUINT32, k)
    }
    fn GetUINT64(&self, k: *const GUID) -> Result<u64> {
        fwd_out!(self, GetUINT64, k)
    }
    fn GetDouble(&self, k: *const GUID) -> Result<f64> {
        fwd_out!(self, GetDouble, k)
    }
    fn GetGUID(&self, k: *const GUID) -> Result<GUID> {
        fwd_out!(self, GetGUID, k)
    }
    fn GetStringLength(&self, k: *const GUID) -> Result<u32> {
        fwd_out!(self, GetStringLength, k)
    }
    fn GetString(&self, k: *const GUID, buf: windows::core::PWSTR, size: u32, len: *mut u32) -> Result<()> {
        fwd!(self, GetString, k, buf, size, len)
    }
    fn GetAllocatedString(&self, k: *const GUID, v: *mut windows::core::PWSTR, len: *mut u32) -> Result<()> {
        fwd!(self, GetAllocatedString, k, v, len)
    }
    fn GetBlobSize(&self, k: *const GUID) -> Result<u32> {
        fwd_out!(self, GetBlobSize, k)
    }
    fn GetBlob(&self, k: *const GUID, buf: *mut u8, size: u32, len: *mut u32) -> Result<()> {
        fwd!(self, GetBlob, k, buf, size, len)
    }
    fn GetAllocatedBlob(&self, k: *const GUID, buf: *mut *mut u8, size: *mut u32) -> Result<()> {
        fwd!(self, GetAllocatedBlob, k, buf, size)
    }
    fn GetUnknown(&self, k: *const GUID, iid: *const GUID, out: *mut *mut c_void) -> Result<()> {
        fwd!(self, GetUnknown, k, iid, out)
    }
    fn SetItem(&self, k: *const GUID, v: *const PROPVARIANT) -> Result<()> {
        fwd!(self, SetItem, k, v)
    }
    fn DeleteItem(&self, k: *const GUID) -> Result<()> {
        fwd!(self, DeleteItem, k)
    }
    fn DeleteAllItems(&self) -> Result<()> {
        fwd!(self, DeleteAllItems)
    }
    fn SetUINT32(&self, k: *const GUID, v: u32) -> Result<()> {
        fwd!(self, SetUINT32, k, v)
    }
    fn SetUINT64(&self, k: *const GUID, v: u64) -> Result<()> {
        fwd!(self, SetUINT64, k, v)
    }
    fn SetDouble(&self, k: *const GUID, v: f64) -> Result<()> {
        fwd!(self, SetDouble, k, v)
    }
    fn SetGUID(&self, k: *const GUID, v: *const GUID) -> Result<()> {
        fwd!(self, SetGUID, k, v)
    }
    fn SetString(&self, k: *const GUID, v: &PCWSTR) -> Result<()> {
        fwd!(self, SetString, k, *v)
    }
    fn SetBlob(&self, k: *const GUID, buf: *const u8, size: u32) -> Result<()> {
        fwd!(self, SetBlob, k, buf, size)
    }
    fn SetUnknown(&self, k: *const GUID, v: Ref<IUnknown>) -> Result<()> {
        fwd!(self, SetUnknown, k, raw(&v))
    }
    fn LockStore(&self) -> Result<()> {
        fwd!(self, LockStore)
    }
    fn UnlockStore(&self) -> Result<()> {
        fwd!(self, UnlockStore)
    }
    fn GetCount(&self) -> Result<u32> {
        fwd_out!(self, GetCount)
    }
    fn GetItemByIndex(&self, i: u32, k: *mut GUID, v: *mut PROPVARIANT) -> Result<()> {
        fwd!(self, GetItemByIndex, i, k, v)
    }
    fn CopyAllItems(&self, dest: Ref<IMFAttributes>) -> Result<()> {
        fwd!(self, CopyAllItems, raw(&dest))
    }
}

impl IMFActivate_Impl for Activate_Impl {
    fn ActivateObject(&self, iid: *const GUID, out: *mut *mut c_void) -> Result<()> {
        if iid.is_null() || out.is_null() {
            return Err(E_POINTER.into());
        }
        let mut slot = self.source.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(Source::create(&self.attrs)?);
        }
        let src = slot.as_ref().expect("just set");
        // SAFETY: checked above.
        unsafe { src.query(iid, out).ok() }
    }

    fn ShutdownObject(&self) -> Result<()> {
        if let Some(s) = self.source.lock().unwrap_or_else(|e| e.into_inner()).take() {
            // SAFETY: plain call.
            let _ = unsafe { s.Shutdown() };
        }
        Ok(())
    }

    fn DetachObject(&self) -> Result<()> {
        self.source.lock().unwrap_or_else(|e| e.into_inner()).take();
        Ok(())
    }
}

// ---- media types --------------------------------------------------------------

fn nv12_type() -> Result<IMFMediaType> {
    // SAFETY: attribute calls on a fresh object.
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, ((WIDTH as u64) << 32) | HEIGHT as u64)?;
        t.SetUINT64(&MF_MT_FRAME_RATE, ((FPS as u64) << 32) | 1)?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        t.SetUINT32(&MF_MT_DEFAULT_STRIDE, WIDTH)?;
        t.SetUINT32(&MF_MT_AVG_BITRATE, (FRAME as u32) * 8 * FPS)?;
        Ok(t)
    }
}

// ---- media source -------------------------------------------------------------

#[implement(IMFMediaSourceEx, IMFGetService, IKsControl, IMFSampleAllocatorControl)]
struct Source {
    st: Mutex<SrcState>,
}

struct SrcState {
    queue: Option<IMFMediaEventQueue>,
    pd: Option<IMFPresentationDescriptor>,
    attrs: Option<IMFAttributes>,
    stream: Option<windows::core::ComObject<Stream>>,
}

impl Source {
    fn create(activate_attrs: &IMFAttributes) -> Result<IMFMediaSource> {
        // SAFETY: MF object creation and attribute calls.
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 4)?;
            let attrs = attrs.ok_or(windows::core::Error::from(E_FAIL))?;
            activate_attrs.CopyAllItems(&attrs)?;
            let sd = MFCreateStreamDescriptor(0, &[Some(nv12_type()?)])?;
            sd.SetGUID(&MF_DEVICESTREAM_STREAM_CATEGORY, &PINNAME_VIDEO_CAPTURE)?;
            sd.SetUINT32(&MF_DEVICESTREAM_STREAM_ID, 0)?;
            sd.SetUINT32(&MF_DEVICESTREAM_FRAMESERVER_SHARED, 1)?;
            sd.SetUINT32(&MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES, MFFrameSourceTypes_Color.0 as u32)?;
            let handler = sd.GetMediaTypeHandler()?;
            handler.SetCurrentMediaType(&handler.GetMediaTypeByIndex(0)?)?;
            let pd = MFCreatePresentationDescriptor(Some(&[Some(sd.clone())]))?;
            pd.SelectStream(0)?;
            let src = windows::core::ComObject::new(Source {
                st: Mutex::new(SrcState { queue: Some(MFCreateEventQueue()?), pd: Some(pd), attrs: Some(attrs), stream: None }),
            });
            let me: IMFMediaSource = src.to_interface::<IMFMediaSourceEx>().cast()?;
            let stream = windows::core::ComObject::new(Stream::new(me.clone(), sd)?);
            src.st.lock().unwrap_or_else(|e| e.into_inner()).stream = Some(stream);
            Ok(me)
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SrcState> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn queue(&self) -> Result<IMFMediaEventQueue> {
        self.lock().queue.clone().ok_or_else(|| MF_E_SHUTDOWN.into())
    }
}

fn now_var() -> PROPVARIANT {
    // SAFETY: plain call.
    PROPVARIANT::from(unsafe { MFGetSystemTime() })
}

impl IMFMediaEventGenerator_Impl for Source_Impl {
    fn GetEvent(&self, flags: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS) -> Result<IMFMediaEvent> {
        // Outside the lock: this may block.
        let q = self.queue()?;
        // SAFETY: plain call.
        unsafe { q.GetEvent(flags.0) }
    }
    fn BeginGetEvent(&self, cb: Ref<IMFAsyncCallback>, state: Ref<IUnknown>) -> Result<()> {
        // SAFETY: plain call.
        unsafe { self.queue()?.BeginGetEvent(cb.as_ref(), state.as_ref()) }
    }
    fn EndGetEvent(&self, r: Ref<IMFAsyncResult>) -> Result<IMFMediaEvent> {
        // SAFETY: plain call.
        unsafe { self.queue()?.EndGetEvent(r.as_ref()) }
    }
    fn QueueEvent(&self, met: u32, ext: *const GUID, hr: HRESULT, v: *const PROPVARIANT) -> Result<()> {
        // SAFETY: arguments passed through.
        unsafe { self.queue()?.QueueEventParamVar(met, ext, hr, v) }
    }
}

impl IMFMediaSource_Impl for Source_Impl {
    fn GetCharacteristics(&self) -> Result<u32> {
        self.queue()?;
        Ok(MFMEDIASOURCE_IS_LIVE.0 as u32)
    }

    fn CreatePresentationDescriptor(&self) -> Result<IMFPresentationDescriptor> {
        let pd = self.lock().pd.clone().ok_or(windows::core::Error::from(MF_E_SHUTDOWN))?;
        // SAFETY: plain call.
        unsafe { pd.Clone() }
    }

    fn Start(&self, pd: Ref<IMFPresentationDescriptor>, fmt: *const GUID, start: *const PROPVARIANT) -> Result<()> {
        let pd = pd.ok()?;
        if start.is_null() {
            return Err(E_INVALIDARG.into());
        }
        // SAFETY: checked for null.
        if !fmt.is_null() && unsafe { *fmt } != GUID::zeroed() {
            return Err(MF_E_UNSUPPORTED_TIME_FORMAT.into());
        }
        let (queue, ours, stream) = {
            let st = self.lock();
            (st.queue.clone(), st.pd.clone(), st.stream.clone())
        };
        let (Some(queue), Some(ours), Some(stream)) = (queue, ours, stream) else {
            return Err(MF_E_SHUTDOWN.into());
        };
        // SAFETY: MF calls on objects we hold.
        unsafe {
            let mut selected = BOOL(0);
            let mut sd = None;
            pd.GetStreamDescriptorByIndex(0, &mut selected, &mut sd)?;
            if selected.as_bool() {
                ours.SelectStream(0)?;
                let unk: IUnknown = stream.to_interface();
                queue.QueueEventParamUnk(MENewStream.0 as u32, &GUID::zeroed(), S_OK, &unk)?;
                let mt = sd.ok_or(windows::core::Error::from(E_INVALIDARG))?.GetMediaTypeHandler()?.GetCurrentMediaType()?;
                stream.start(&mt)?;
            } else {
                ours.DeselectStream(0)?;
                stream.stop()?;
            }
            queue.QueueEventParamVar(MESourceStarted.0 as u32, &GUID::zeroed(), S_OK, &now_var())
        }
    }

    fn Stop(&self) -> Result<()> {
        let (queue, ours, stream) = {
            let st = self.lock();
            (st.queue.clone(), st.pd.clone(), st.stream.clone())
        };
        let (Some(queue), Some(ours), Some(stream)) = (queue, ours, stream) else {
            return Err(MF_E_SHUTDOWN.into());
        };
        stream.stop()?;
        // SAFETY: MF calls on objects we hold.
        unsafe {
            ours.DeselectStream(0)?;
            queue.QueueEventParamVar(MESourceStopped.0 as u32, &GUID::zeroed(), S_OK, &now_var())
        }
    }

    fn Pause(&self) -> Result<()> {
        // A live camera can't pause.
        Err(MF_E_INVALID_STATE_TRANSITION.into())
    }

    fn Shutdown(&self) -> Result<()> {
        let (queue, stream) = {
            let mut st = self.lock();
            st.pd = None;
            st.attrs = None;
            (st.queue.take(), st.stream.take())
        };
        let queue = queue.ok_or(windows::core::Error::from(MF_E_SHUTDOWN))?;
        if let Some(s) = stream {
            s.shutdown();
        }
        // SAFETY: plain call.
        unsafe { queue.Shutdown() }
    }
}

impl IMFMediaSourceEx_Impl for Source_Impl {
    fn GetSourceAttributes(&self) -> Result<IMFAttributes> {
        self.lock().attrs.clone().ok_or_else(|| MF_E_SHUTDOWN.into())
    }

    fn GetStreamAttributes(&self, id: u32) -> Result<IMFAttributes> {
        let stream = self.lock().stream.clone().ok_or(windows::core::Error::from(MF_E_SHUTDOWN))?;
        if id != 0 {
            return Err(E_FAIL.into());
        }
        stream.lock().sd.cast()
    }

    fn SetD3DManager(&self, _: Ref<IUnknown>) -> Result<()> {
        // CPU frames only: samples come from system memory.
        Ok(())
    }
}

impl IMFGetService_Impl for Source_Impl {
    fn GetService(&self, _: *const GUID, _: *const GUID, _: *mut *mut c_void) -> Result<()> {
        Err(MF_E_UNSUPPORTED_SERVICE.into())
    }
}

impl IKsControl_Impl for Source_Impl {
    fn KsProperty(&self, _: *const KSIDENTIFIER, _: u32, _: *mut c_void, _: u32, _: *mut u32) -> Result<()> {
        Err(SET_NOT_FOUND.into())
    }
    fn KsMethod(&self, _: *const KSIDENTIFIER, _: u32, _: *mut c_void, _: u32, _: *mut u32) -> Result<()> {
        Err(SET_NOT_FOUND.into())
    }
    fn KsEvent(&self, _: *const KSIDENTIFIER, _: u32, _: *mut c_void, _: u32, _: *mut u32) -> Result<()> {
        Err(SET_NOT_FOUND.into())
    }
}

impl IMFSampleAllocatorControl_Impl for Source_Impl {
    fn SetDefaultAllocator(&self, id: u32, alloc: Ref<IUnknown>) -> Result<()> {
        let stream = self.lock().stream.clone().ok_or(windows::core::Error::from(MF_E_SHUTDOWN))?;
        if id != 0 {
            return Err(E_FAIL.into());
        }
        let mut st = stream.lock();
        st.alloc = alloc.as_ref().and_then(|a| a.cast::<IMFVideoSampleAllocator>().ok());
        // Handed over while already running: set it up now.
        if st.state == MF_STREAM_STATE_RUNNING
            && let Some(a) = &st.alloc
        {
            // SAFETY: plain calls.
            unsafe { a.InitializeSampleAllocator(10, &st.sd.GetMediaTypeHandler()?.GetCurrentMediaType()?)? };
        }
        Ok(())
    }

    fn GetAllocatorUsage(&self, id: u32, input: *mut u32, usage: *mut MFSampleAllocatorUsage) -> Result<()> {
        if input.is_null() || usage.is_null() {
            return Err(E_POINTER.into());
        }
        if id != 0 {
            return Err(E_FAIL.into());
        }
        // SAFETY: checked for null.
        unsafe {
            *input = id;
            *usage = MFSampleAllocatorUsage_UsesProvidedAllocator;
        }
        Ok(())
    }
}

// ---- stream -------------------------------------------------------------------

#[implement(IMFMediaStream2)]
struct Stream {
    st: Mutex<StState>,
}

struct StState {
    source: Option<IMFMediaSource>,
    queue: Option<IMFMediaEventQueue>,
    sd: IMFStreamDescriptor,
    alloc: Option<IMFVideoSampleAllocator>,
    state: MF_STREAM_STATE,
    frames: Frames,
    last: Option<Instant>,
}

impl Stream {
    fn new(source: IMFMediaSource, sd: IMFStreamDescriptor) -> Result<Self> {
        Ok(Self {
            st: Mutex::new(StState {
                source: Some(source),
                // SAFETY: plain call.
                queue: Some(unsafe { MFCreateEventQueue()? }),
                sd,
                alloc: None,
                state: MF_STREAM_STATE_STOPPED,
                frames: Frames::default(),
                last: None,
            }),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, StState> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn queue(&self) -> Result<IMFMediaEventQueue> {
        self.lock().queue.clone().ok_or_else(|| MF_E_SHUTDOWN.into())
    }

    fn start(&self, mt: &IMFMediaType) -> Result<()> {
        let mut st = self.lock();
        let q = st.queue.clone().ok_or(windows::core::Error::from(MF_E_SHUTDOWN))?;
        if let Some(a) = &st.alloc {
            // SAFETY: plain call.
            unsafe { a.InitializeSampleAllocator(10, mt)? };
        }
        st.state = MF_STREAM_STATE_RUNNING;
        st.frames.open();
        // SAFETY: plain call.
        unsafe { q.QueueEventParamVar(MEStreamStarted.0 as u32, &GUID::zeroed(), S_OK, std::ptr::null()) }
    }

    fn stop(&self) -> Result<()> {
        let mut st = self.lock();
        let q = st.queue.clone().ok_or(windows::core::Error::from(MF_E_SHUTDOWN))?;
        if st.state == MF_STREAM_STATE_STOPPED {
            return Ok(());
        }
        if let Some(a) = &st.alloc {
            // SAFETY: plain call.
            let _ = unsafe { a.UninitializeSampleAllocator() };
        }
        st.state = MF_STREAM_STATE_STOPPED;
        // SAFETY: plain call.
        unsafe { q.QueueEventParamVar(MEStreamStopped.0 as u32, &GUID::zeroed(), S_OK, std::ptr::null()) }
    }

    fn shutdown(&self) {
        let mut st = self.lock();
        if let Some(q) = st.queue.take() {
            // SAFETY: plain call.
            let _ = unsafe { q.Shutdown() };
        }
        if let Some(a) = st.alloc.take() {
            // SAFETY: plain call.
            let _ = unsafe { a.UninitializeSampleAllocator() };
        }
        // Breaks the source <-> stream reference cycle.
        st.source = None;
    }
}

impl IMFMediaEventGenerator_Impl for Stream_Impl {
    fn GetEvent(&self, flags: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS) -> Result<IMFMediaEvent> {
        let q = self.queue()?;
        // SAFETY: plain call.
        unsafe { q.GetEvent(flags.0) }
    }
    fn BeginGetEvent(&self, cb: Ref<IMFAsyncCallback>, state: Ref<IUnknown>) -> Result<()> {
        // SAFETY: plain call.
        unsafe { self.queue()?.BeginGetEvent(cb.as_ref(), state.as_ref()) }
    }
    fn EndGetEvent(&self, r: Ref<IMFAsyncResult>) -> Result<IMFMediaEvent> {
        // SAFETY: plain call.
        unsafe { self.queue()?.EndGetEvent(r.as_ref()) }
    }
    fn QueueEvent(&self, met: u32, ext: *const GUID, hr: HRESULT, v: *const PROPVARIANT) -> Result<()> {
        // SAFETY: arguments passed through.
        unsafe { self.queue()?.QueueEventParamVar(met, ext, hr, v) }
    }
}

impl IMFMediaStream_Impl for Stream_Impl {
    fn GetMediaSource(&self) -> Result<IMFMediaSource> {
        self.lock().source.clone().ok_or_else(|| MF_E_SHUTDOWN.into())
    }

    fn GetStreamDescriptor(&self) -> Result<IMFStreamDescriptor> {
        let st = self.lock();
        st.queue.as_ref().ok_or(windows::core::Error::from(MF_E_SHUTDOWN))?;
        Ok(st.sd.clone())
    }

    fn RequestSample(&self, token: Ref<IUnknown>) -> Result<()> {
        let mut st = self.lock();
        let q = st.queue.clone().ok_or(windows::core::Error::from(MF_E_SHUTDOWN))?;
        if st.state != MF_STREAM_STATE_RUNNING {
            return Err(MF_E_MEDIA_SOURCE_WRONGSTATE.into());
        }
        // Pace to the advertised rate: consumers may ask again at once.
        let period = Duration::from_micros(1_000_000 / FPS as u64);
        if let Some(due) = st.last.map(|l| l + period) {
            let now = Instant::now();
            if due > now {
                std::thread::sleep(due - now);
            }
        }
        st.last = Some(Instant::now());
        // SAFETY: MF sample and buffer calls; the locked buffer is written
        // within its reported pitch and FRAME bytes.
        unsafe {
            let sample = match &st.alloc {
                Some(a) => a.AllocateSample()?,
                None => {
                    let s = MFCreateSample()?;
                    let b = MFCreateMemoryBuffer(FRAME as u32)?;
                    b.SetCurrentLength(FRAME as u32)?;
                    s.AddBuffer(&b)?;
                    s
                }
            };
            let buf = sample.GetBufferByIndex(0)?;
            if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
                let (mut p, mut pitch) = (std::ptr::null_mut(), 0i32);
                b2.Lock2D(&mut p, &mut pitch)?;
                st.frames.fill(p, pitch.unsigned_abs() as usize);
                b2.Unlock2D()?;
            } else {
                let mut p = std::ptr::null_mut();
                let mut max = 0u32;
                buf.Lock(&mut p, Some(&mut max), None)?;
                if (max as usize) >= FRAME {
                    st.frames.fill(p, WIDTH as usize);
                }
                buf.Unlock()?;
                buf.SetCurrentLength(FRAME as u32)?;
            }
            sample.SetSampleTime(MFGetSystemTime())?;
            sample.SetSampleDuration(10_000_000 / FPS as i64)?;
            if let Some(t) = token.as_ref() {
                sample.SetUnknown(&MFSampleExtension_Token, t)?;
            }
            drop(st);
            q.QueueEventParamUnk(MEMediaSample.0 as u32, &GUID::zeroed(), S_OK, &sample)
        }
    }
}

impl IMFMediaStream2_Impl for Stream_Impl {
    fn SetStreamState(&self, v: MF_STREAM_STATE) -> Result<()> {
        if v == self.lock().state {
            return Ok(());
        }
        if v == MF_STREAM_STATE_RUNNING {
            // SAFETY: plain calls.
            let mt = unsafe { self.lock().sd.GetMediaTypeHandler()?.GetCurrentMediaType()? };
            self.start(&mt)
        } else if v == MF_STREAM_STATE_STOPPED {
            self.stop()
        } else if v == MF_STREAM_STATE_PAUSED {
            self.lock().state = v;
            Ok(())
        } else {
            Err(E_INVALIDARG.into())
        }
    }

    fn GetStreamState(&self) -> Result<MF_STREAM_STATE> {
        Ok(self.lock().state)
    }
}

// ---- frames from mirad --------------------------------------------------------

/// The shared frame section, opened (or created) on first use.
#[derive(Default)]
struct Frames {
    view: Option<*mut u8>,
    tried: Option<Instant>,
}

// SAFETY: the view is a process-wide mapping, valid until the process ends
// (never unmapped); access is serialised by the stream's mutex.
unsafe impl Send for Frames {}

impl Frames {
    fn open(&mut self) {
        if self.view.is_some() || self.tried.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.tried = Some(Instant::now());
        let name = wide(MAPPING);
        // System, LocalService and admins: full; signed-in users: read and
        // write (mirad writes frames). Low integrity label so a medium
        // integrity mirad may write to an object made by a service.
        let sddl = wide("D:P(A;;GA;;;SY)(A;;GA;;;LS)(A;;GA;;;BA)(A;;GRGW;;;IU)(A;;GRGW;;;AU)S:(ML;;NW;;;LW)");
        // SAFETY: NUL-terminated strings; the descriptor is freed below and
        // the handle is kept open for the process' life (the view needs it).
        unsafe {
            let mut sd = PSECURITY_DESCRIPTOR::default();
            let have_sd = ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(sddl.as_ptr()), SDDL_REVISION_1, &mut sd, None).is_ok();
            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0,
                bInheritHandle: BOOL(0),
            };
            let h: Option<HANDLE> = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                have_sd.then_some(&sa as *const _),
                PAGE_READWRITE,
                0,
                SIZE as u32,
                PCWSTR(name.as_ptr()),
            )
            .ok()
            .or_else(|| OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, PCWSTR(name.as_ptr())).ok());
            if have_sd {
                let _ = LocalFree(Some(HLOCAL(sd.0)));
            }
            let Some(h) = h else { return };
            let v: MEMORY_MAPPED_VIEW_ADDRESS = MapViewOfFile(h, FILE_MAP_ALL_ACCESS, 0, 0, SIZE);
            if !v.Value.is_null() {
                self.view = Some(v.Value.cast());
            }
        }
    }

    /// Copies the newest frame (or the idle picture) into an NV12 surface
    /// at `dst` whose rows are `pitch` bytes apart.
    ///
    /// # Safety
    /// `dst` must hold HEIGHT * 3 / 2 rows of `pitch` >= WIDTH bytes.
    unsafe fn fill(&mut self, dst: *mut u8, pitch: usize) {
        self.open();
        let (w, h) = (WIDTH as usize, HEIGHT as usize);
        if let Some(v) = self.view
            // SAFETY: the view is SIZE bytes; offsets are within the header.
            && let Some(()) = unsafe { copy_frame(v, dst, pitch) }
        {
            return;
        }
        // Idle: black (Y 16, UV 128).
        for row in 0..h * 3 / 2 {
            let fill = if row < h { 16 } else { 128 };
            // SAFETY: within the caller's surface.
            unsafe { std::ptr::write_bytes(dst.add(row * pitch), fill, w) };
        }
    }
}

/// Seqlock read of the shared frame. None when there's no fresh one.
///
/// # Safety
/// `v` is a SIZE-byte view; `dst` as in [`Frames::fill`].
unsafe fn copy_frame(v: *mut u8, dst: *mut u8, pitch: usize) -> Option<()> {
    // SAFETY: header fields at their aligned offsets inside the view.
    unsafe {
        let rd = |off: usize| (v.add(off) as *const u32).read_volatile();
        if rd(OFF_MAGIC) != MAGIC || rd(OFF_WIDTH) != WIDTH || rd(OFF_HEIGHT) != HEIGHT {
            return None;
        }
        let seq = &*(v.add(OFF_SEQ) as *const AtomicU64);
        let time = &*(v.add(OFF_TIME) as *const AtomicU64);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        if now.saturating_sub(time.load(Ordering::Acquire)) > STALE_MS {
            return None;
        }
        let w = WIDTH as usize;
        let src = v.add(HEADER);
        for _ in 0..3 {
            let before = seq.load(Ordering::Acquire);
            if before % 2 == 1 {
                std::thread::yield_now();
                continue;
            }
            for row in 0..(HEIGHT as usize) * 3 / 2 {
                std::ptr::copy_nonoverlapping(src.add(row * w), dst.add(row * pitch), w);
            }
            if seq.load(Ordering::Acquire) == before {
                return Some(());
            }
        }
        // Still being written after three tries: a torn frame beats a stall.
        Some(())
    }
}
