use crate::OBJECT_COUNT;
use crate::pipe_client::PipeFrameReader;
use crate::standby::{fill_standby_nv12, resize_nv12};
use std::ffi::c_void;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use windows::Win32::Foundation::{
    CLASS_E_NOAGGREGATION, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_POINTER, S_OK,
};
use windows::Win32::Media::KernelStreaming::{IKsControl, IKsControl_Impl, KSIDENTIFIER, PINNAME_VIDEO_CAPTURE};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFActivate_Impl, IMFAttributes, IMFAttributes_Impl, IMFGetService,
    IMFGetService_Impl, IMFMediaBuffer, IMFMediaEvent, IMFMediaEventGenerator,
    IMFMediaEventGenerator_Impl, IMFMediaEventQueue, IMFMediaSource, IMFMediaSource_Impl,
    IMFMediaSourceEx, IMFMediaSourceEx_Impl, IMFMediaStream, IMFMediaStream_Impl,
    IMFMediaStream2, IMFMediaStream2_Impl, IMFMediaType, IMFPresentationDescriptor, IMFSample,
    IMFStreamDescriptor, MF_DEVICESTREAM_STREAM_CATEGORY, MF_DEVICESTREAM_STREAM_ID,
    MF_DEVICESTREAM_TRANSFORM_STREAM_ID, MF_E_MEDIA_SOURCE_WRONGSTATE, MF_E_SHUTDOWN,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
    MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_STREAM_STATE,
    MF_STREAM_STATE_PAUSED, MF_STREAM_STATE_RUNNING, MF_STREAM_STATE_STOPPED, MFCreateAttributes,
    MFCreateEventQueue, MFCreateMediaType, MFCreateMemoryBuffer, MFCreatePresentationDescriptor,
    MFCreateSample, MFCreateStreamDescriptor, MFGetSystemTime, MFMEDIASOURCE_IS_LIVE,
    MFMediaType_Video, MFSampleExtension_Token, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
};
use windows::Win32::Media::MediaFoundation::{MEMediaSample, MENewStream, MESourcePaused, MESourceStarted, MESourceStopped, MEStreamPaused, MEStreamStarted, MEStreamStopped, MEUpdatedStream};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::core::{BOOL, ComObject, GUID, HRESULT, IUnknown, Interface, PCWSTR, PWSTR, Ref, Result, implement};

#[repr(transparent)]
struct SendSync<T>(T);
unsafe impl<T> Send for SendSync<T> {}
unsafe impl<T> Sync for SendSync<T> {}
impl<T> std::ops::Deref for SendSync<T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

const PROPERTY_NOT_FOUND: HRESULT = HRESULT(0x80070490u32 as i32); // HRESULT_FROM_WIN32(ERROR_NOT_FOUND)

#[inline]
fn pack_u32_pair(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | (lo as u64)
}

#[implement(IClassFactory)]
pub struct PocketCamClassFactory;

impl PocketCamClassFactory {
    pub fn new() -> Self {
        OBJECT_COUNT.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for PocketCamClassFactory {
    fn drop(&mut self) {
        OBJECT_COUNT.fetch_sub(1, Ordering::SeqCst);
    }
}

impl IClassFactory_Impl for PocketCamClassFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Ref<'_, IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> Result<()> {
        if ppvobject.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *ppvobject = std::ptr::null_mut() };
        if punkouter.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        if riid.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let iid = unsafe { *riid };
        if iid == IMFActivate::IID {
            let act: IMFActivate = PocketCamActivate::new()?.into();
            return unsafe { act.query(riid, ppvobject).ok() };
        }
        let src: IMFMediaSourceEx = PocketCamMediaSource::new()?.into();
        unsafe { src.query(riid, ppvobject).ok() }
    }

    fn LockServer(&self, flock: BOOL) -> Result<()> {
        if flock.as_bool() {
            OBJECT_COUNT.fetch_add(1, Ordering::SeqCst);
        } else {
            OBJECT_COUNT.fetch_sub(1, Ordering::SeqCst);
        }
        Ok(())
    }
}

#[implement(IMFActivate, IMFAttributes)]
pub struct PocketCamActivate {
    attrs: SendSync<IMFAttributes>,
}

impl PocketCamActivate {
    pub fn new() -> Result<Self> {
        OBJECT_COUNT.fetch_add(1, Ordering::SeqCst);
        let mut attrs = None;
        unsafe { MFCreateAttributes(&mut attrs, 4)? };
        Ok(Self {
            attrs: SendSync(attrs.unwrap()),
        })
    }
}

impl Drop for PocketCamActivate {
    fn drop(&mut self) {
        OBJECT_COUNT.fetch_sub(1, Ordering::SeqCst);
    }
}

impl IMFActivate_Impl for PocketCamActivate_Impl {
    fn ActivateObject(&self, riid: *const GUID, ppv: *mut *mut c_void) -> Result<()> {
        if ppv.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *ppv = std::ptr::null_mut() };
        if riid.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let src: IMFMediaSourceEx = PocketCamMediaSource::new()?.into();
        unsafe { src.query(riid, ppv).ok() }
    }

    fn ShutdownObject(&self) -> Result<()> {
        Ok(())
    }

    fn DetachObject(&self) -> Result<()> {
        Ok(())
    }
}

impl IMFAttributes_Impl for PocketCamActivate_Impl {
    fn GetItem(&self, guidkey: *const GUID, pvalue: *mut PROPVARIANT) -> Result<()> {
        unsafe { self.attrs.GetItem(guidkey, Some(pvalue)) }
    }
    fn GetItemType(
        &self,
        guidkey: *const GUID,
    ) -> Result<windows::Win32::Media::MediaFoundation::MF_ATTRIBUTE_TYPE> {
        unsafe { self.attrs.GetItemType(guidkey) }
    }
    fn CompareItem(
        &self,
        guidkey: *const GUID,
        value: *const PROPVARIANT,
    ) -> Result<BOOL> {
        unsafe { self.attrs.CompareItem(guidkey, value) }
    }
    fn Compare(
        &self,
        ptheirs: Ref<'_, IMFAttributes>,
        matchtype: windows::Win32::Media::MediaFoundation::MF_ATTRIBUTES_MATCH_TYPE,
    ) -> Result<BOOL> {
        unsafe { self.attrs.Compare(ptheirs.as_ref(), matchtype) }
    }
    fn GetUINT32(&self, guidkey: *const GUID) -> Result<u32> {
        unsafe { self.attrs.GetUINT32(guidkey) }
    }
    fn GetUINT64(&self, guidkey: *const GUID) -> Result<u64> {
        unsafe { self.attrs.GetUINT64(guidkey) }
    }
    fn GetDouble(&self, guidkey: *const GUID) -> Result<f64> {
        unsafe { self.attrs.GetDouble(guidkey) }
    }
    fn GetGUID(&self, guidkey: *const GUID) -> Result<GUID> {
        unsafe { self.attrs.GetGUID(guidkey) }
    }
    fn GetStringLength(&self, guidkey: *const GUID) -> Result<u32> {
        unsafe { self.attrs.GetStringLength(guidkey) }
    }
    fn GetString(
        &self,
        guidkey: *const GUID,
        pwszvalue: PWSTR,
        cchbufsize: u32,
        pcchlength: *mut u32,
    ) -> Result<()> {
        unsafe {
            let slice = std::slice::from_raw_parts_mut(pwszvalue.0, cchbufsize as usize);
            self.attrs.GetString(guidkey, slice, Some(pcchlength))
        }
    }
    fn GetAllocatedString(
        &self,
        guidkey: *const GUID,
        ppwszvalue: *mut PWSTR,
        pcchlength: *mut u32,
    ) -> Result<()> {
        unsafe { self.attrs.GetAllocatedString(guidkey, ppwszvalue, pcchlength) }
    }
    fn GetBlobSize(&self, guidkey: *const GUID) -> Result<u32> {
        unsafe { self.attrs.GetBlobSize(guidkey) }
    }
    fn GetBlob(
        &self,
        guidkey: *const GUID,
        pbuf: *mut u8,
        cbbufsize: u32,
        pcbblobsize: *mut u32,
    ) -> Result<()> {
        unsafe {
            let slice = std::slice::from_raw_parts_mut(pbuf, cbbufsize as usize);
            self.attrs.GetBlob(guidkey, slice, Some(pcbblobsize))
        }
    }
    fn GetAllocatedBlob(
        &self,
        guidkey: *const GUID,
        ppbuf: *mut *mut u8,
        pcbsize: *mut u32,
    ) -> Result<()> {
        unsafe { self.attrs.GetAllocatedBlob(guidkey, ppbuf, pcbsize) }
    }
    fn GetUnknown(
        &self,
        guidkey: *const GUID,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> Result<()> {
        unsafe {
            let unk: IUnknown = self.attrs.GetUnknown(guidkey)?;
            unk.query(riid, ppv).ok()
        }
    }
    fn SetItem(&self, guidkey: *const GUID, value: *const PROPVARIANT) -> Result<()> {
        unsafe { self.attrs.SetItem(guidkey, value) }
    }
    fn DeleteItem(&self, guidkey: *const GUID) -> Result<()> {
        unsafe { self.attrs.DeleteItem(guidkey) }
    }
    fn DeleteAllItems(&self) -> Result<()> {
        unsafe { self.attrs.DeleteAllItems() }
    }
    fn SetUINT32(&self, guidkey: *const GUID, unvalue: u32) -> Result<()> {
        unsafe { self.attrs.SetUINT32(guidkey, unvalue) }
    }
    fn SetUINT64(&self, guidkey: *const GUID, unvalue: u64) -> Result<()> {
        unsafe { self.attrs.SetUINT64(guidkey, unvalue) }
    }
    fn SetDouble(&self, guidkey: *const GUID, fvalue: f64) -> Result<()> {
        unsafe { self.attrs.SetDouble(guidkey, fvalue) }
    }
    fn SetGUID(&self, guidkey: *const GUID, guidvalue: *const GUID) -> Result<()> {
        unsafe { self.attrs.SetGUID(guidkey, guidvalue) }
    }
    fn SetString(&self, guidkey: *const GUID, wszvalue: &PCWSTR) -> Result<()> {
        unsafe { self.attrs.SetString(guidkey, *wszvalue) }
    }
    fn SetBlob(&self, guidkey: *const GUID, pbuf: *const u8, cbbufsize: u32) -> Result<()> {
        unsafe {
            let slice = std::slice::from_raw_parts(pbuf, cbbufsize as usize);
            self.attrs.SetBlob(guidkey, slice)
        }
    }
    fn SetUnknown(&self, guidkey: *const GUID, punknown: Ref<'_, IUnknown>) -> Result<()> {
        unsafe { self.attrs.SetUnknown(guidkey, punknown.as_ref()) }
    }
    fn LockStore(&self) -> Result<()> {
        unsafe { self.attrs.LockStore() }
    }
    fn UnlockStore(&self) -> Result<()> {
        unsafe { self.attrs.UnlockStore() }
    }
    fn GetCount(&self) -> Result<u32> {
        unsafe { self.attrs.GetCount() }
    }
    fn GetItemByIndex(
        &self,
        unindex: u32,
        pguidkey: *mut GUID,
        pvalue: *mut PROPVARIANT,
    ) -> Result<()> {
        unsafe { self.attrs.GetItemByIndex(unindex, pguidkey, Some(pvalue)) }
    }
    fn CopyAllItems(&self, pdest: Ref<'_, IMFAttributes>) -> Result<()> {
        unsafe { self.attrs.CopyAllItems(pdest.as_ref()) }
    }
}

struct StreamFormat {
    width: u32,
    height: u32,
    fps: u32,
}

const SUPPORTED_FORMATS: &[StreamFormat] = &[
    StreamFormat { width: 1920, height: 1080, fps: 30 },
    StreamFormat { width: 1920, height: 1080, fps: 60 },
    StreamFormat { width: 1280, height: 720, fps: 30 },
    StreamFormat { width: 1280, height: 720, fps: 60 },
];

fn create_nv12_media_type(width: u32, height: u32, fps: u32) -> Result<IMFMediaType> {
    unsafe {
        let mt = MFCreateMediaType()?;
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        mt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        mt.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(width, height))?;
        mt.SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(fps, 1))?;
        mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u32_pair(1, 1))?;
        mt.SetUINT32(&MF_MT_DEFAULT_STRIDE, width)?;
        Ok(mt)
    }
}

#[implement(IMFMediaSourceEx, IMFMediaSource, IMFMediaEventGenerator, IMFGetService, IKsControl)]
pub struct PocketCamMediaSource {
    event_queue: SendSync<IMFMediaEventQueue>,
    source_attrs: SendSync<IMFAttributes>,
    pres_desc: SendSync<IMFPresentationDescriptor>,
    stream: SendSync<ComObject<PocketCamMediaStream>>,
    state: Mutex<SourceState>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SourceState {
    Stopped,
    Running,
    Paused,
    Shutdown,
}

impl PocketCamMediaSource {
    pub fn new() -> Result<Self> {
        OBJECT_COUNT.fetch_add(1, Ordering::SeqCst);
        unsafe {
            let event_queue = MFCreateEventQueue()?;
            let mut source_attrs = None;
            MFCreateAttributes(&mut source_attrs, 4)?;
            let source_attrs = source_attrs.unwrap();

            let mut media_types = Vec::with_capacity(SUPPORTED_FORMATS.len());
            for fmt in SUPPORTED_FORMATS {
                media_types.push(Some(create_nv12_media_type(fmt.width, fmt.height, fmt.fps)?));
            }
            let raw_types: Vec<Option<IMFMediaType>> = media_types;
            let stream_desc = MFCreateStreamDescriptor(0, &raw_types)?;
            stream_desc.SetUINT32(&MF_DEVICESTREAM_STREAM_ID, 0)?;
            stream_desc.SetGUID(&MF_DEVICESTREAM_STREAM_CATEGORY, &PINNAME_VIDEO_CAPTURE)?;
            stream_desc.SetUINT32(&MF_DEVICESTREAM_TRANSFORM_STREAM_ID, 0)?;

            let handler = stream_desc.GetMediaTypeHandler()?;
            if let Some(Some(first)) = raw_types.first() {
                handler.SetCurrentMediaType(first)?;
            }

            let stream_descs = [Some(stream_desc.clone())];
            let pres_desc = MFCreatePresentationDescriptor(Some(&stream_descs))?;
            pres_desc.SelectStream(0)?;

            let stream = ComObject::new(PocketCamMediaStream::new(stream_desc)?);
            Ok(Self {
                event_queue: SendSync(event_queue),
                source_attrs: SendSync(source_attrs),
                pres_desc: SendSync(pres_desc),
                stream: SendSync(stream),
                state: Mutex::new(SourceState::Stopped),
            })
        }
    }
}

impl Drop for PocketCamMediaSource {
    fn drop(&mut self) {
        OBJECT_COUNT.fetch_sub(1, Ordering::SeqCst);
    }
}

impl IMFMediaEventGenerator_Impl for PocketCamMediaSource_Impl {
    fn GetEvent(
        &self,
        dwflags: windows::Win32::Media::MediaFoundation::MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS,
    ) -> Result<IMFMediaEvent> {
        unsafe { self.event_queue.GetEvent(dwflags.0) }
    }

    fn BeginGetEvent(
        &self,
        pcallback: Ref<'_, windows::Win32::Media::MediaFoundation::IMFAsyncCallback>,
        punkstate: Ref<'_, IUnknown>,
    ) -> Result<()> {
        unsafe { self.event_queue.BeginGetEvent(pcallback.as_ref(), punkstate.as_ref()) }
    }

    fn EndGetEvent(
        &self,
        presult: Ref<'_, windows::Win32::Media::MediaFoundation::IMFAsyncResult>,
    ) -> Result<IMFMediaEvent> {
        unsafe { self.event_queue.EndGetEvent(presult.as_ref()) }
    }

    fn QueueEvent(
        &self,
        met: u32,
        guidextendedtype: *const GUID,
        hrstatus: HRESULT,
        pvvalue: *const PROPVARIANT,
    ) -> Result<()> {
        unsafe {
            self.event_queue
                .QueueEventParamVar(met, guidextendedtype, hrstatus, pvvalue)
        }
    }
}

impl IMFMediaSource_Impl for PocketCamMediaSource_Impl {
    fn GetCharacteristics(&self) -> Result<u32> {
        let state = *self.state.lock().unwrap();
        if state == SourceState::Shutdown {
            return Err(MF_E_SHUTDOWN.into());
        }
        Ok(MFMEDIASOURCE_IS_LIVE.0 as u32)
    }

    fn CreatePresentationDescriptor(&self) -> Result<IMFPresentationDescriptor> {
        let state = *self.state.lock().unwrap();
        if state == SourceState::Shutdown {
            return Err(MF_E_SHUTDOWN.into());
        }
        unsafe { self.pres_desc.Clone() }
    }

    fn Start(
        &self,
        ppresentationdescriptor: Ref<'_, IMFPresentationDescriptor>,
        pguidtimeformat: *const GUID,
        pvarstartposition: *const PROPVARIANT,
    ) -> Result<()> {
        let _ = pguidtimeformat;
        let _ = pvarstartposition;
        let mut state = self.state.lock().unwrap();
        if *state == SourceState::Shutdown {
            return Err(MF_E_SHUTDOWN.into());
        }

        if let Some(pd) = ppresentationdescriptor.as_ref() {
            let mut selected = BOOL(0);
            let mut sd = None;
            unsafe {
                if pd.GetStreamDescriptorByIndex(0, &mut selected, &mut sd).is_ok() {
                    if let Some(sd) = sd {
                        if let Ok(handler) = sd.GetMediaTypeHandler() {
                            if let Ok(mt) = handler.GetCurrentMediaType() {
                                self.stream.apply_media_type(&mt);
                            }
                        }
                    }
                }
            }
        }

        let was_stopped = *state == SourceState::Stopped;
        *state = SourceState::Running;
        drop(state);

        unsafe {
            let stream_unk: IUnknown = self.stream.to_interface();
            let ev_type = if was_stopped {
                MENewStream.0 as u32
            } else {
                MEUpdatedStream.0 as u32
            };
            self.event_queue
                .QueueEventParamUnk(ev_type, &GUID::zeroed(), S_OK, &stream_unk)?;
            self.stream.start()?;

            let var = PROPVARIANT::default();
            self.event_queue
                .QueueEventParamVar(MESourceStarted.0 as u32, &GUID::zeroed(), S_OK, &var)?;
        }
        Ok(())
    }

    fn Stop(&self) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        if *state == SourceState::Shutdown {
            return Err(MF_E_SHUTDOWN.into());
        }
        *state = SourceState::Stopped;
        drop(state);
        unsafe {
            self.stream.stop()?;
            let var = PROPVARIANT::default();
            self.event_queue
                .QueueEventParamVar(MESourceStopped.0 as u32, &GUID::zeroed(), S_OK, &var)?;
        }
        Ok(())
    }

    fn Pause(&self) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        if *state == SourceState::Shutdown {
            return Err(MF_E_SHUTDOWN.into());
        }
        if *state != SourceState::Running {
            return Err(MF_E_MEDIA_SOURCE_WRONGSTATE.into());
        }
        *state = SourceState::Paused;
        drop(state);
        unsafe {
            self.stream.pause()?;
            let var = PROPVARIANT::default();
            self.event_queue
                .QueueEventParamVar(MESourcePaused.0 as u32, &GUID::zeroed(), S_OK, &var)?;
        }
        Ok(())
    }

    fn Shutdown(&self) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        if *state == SourceState::Shutdown {
            return Ok(());
        }
        *state = SourceState::Shutdown;
        drop(state);
        self.stream.shutdown();
        unsafe {
            let _ = self.event_queue.Shutdown();
        }
        Ok(())
    }
}

impl IMFMediaSourceEx_Impl for PocketCamMediaSource_Impl {
    fn GetSourceAttributes(&self) -> Result<IMFAttributes> {
        Ok(self.source_attrs.0.clone())
    }

    fn GetStreamAttributes(&self, dwstreamidentifier: u32) -> Result<IMFAttributes> {
        if dwstreamidentifier != 0 {
            return Err(E_INVALIDARG.into());
        }
        self.stream.get_attributes()
    }

    fn SetD3DManager(&self, _pmanager: Ref<'_, IUnknown>) -> Result<()> {
        Ok(())
    }
}

impl IMFGetService_Impl for PocketCamMediaSource_Impl {
    fn GetService(
        &self,
        _guidservice: *const GUID,
        _riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> Result<()> {
        if ppvobject.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *ppvobject = std::ptr::null_mut() };
        Err(E_NOINTERFACE.into())
    }
}

impl IKsControl_Impl for PocketCamMediaSource_Impl {
    fn KsProperty(
        &self,
        _property: *const KSIDENTIFIER,
        _propertylength: u32,
        _propertydata: *mut c_void,
        _datalength: u32,
        bytesreturned: *mut u32,
    ) -> Result<()> {
        if !bytesreturned.is_null() {
            unsafe { *bytesreturned = 0 };
        }
        Err(PROPERTY_NOT_FOUND.into())
    }

    fn KsMethod(
        &self,
        _method: *const KSIDENTIFIER,
        _methodlength: u32,
        _methoddata: *mut c_void,
        _datalength: u32,
        bytesreturned: *mut u32,
    ) -> Result<()> {
        if !bytesreturned.is_null() {
            unsafe { *bytesreturned = 0 };
        }
        Err(E_NOTIMPL.into())
    }

    fn KsEvent(
        &self,
        _event: *const KSIDENTIFIER,
        _eventlength: u32,
        _eventdata: *mut c_void,
        _datalength: u32,
        bytesreturned: *mut u32,
    ) -> Result<()> {
        if !bytesreturned.is_null() {
            unsafe { *bytesreturned = 0 };
        }
        Err(E_NOTIMPL.into())
    }
}

struct StreamInner {
    state: MF_STREAM_STATE,
    shutdown: bool,
    width: u32,
    height: u32,
    fps: u32,
    tick: u64,
    reader: PipeFrameReader,
    nv12_out: Vec<u8>,
}

#[implement(IMFMediaStream2, IMFMediaStream, IMFMediaEventGenerator, IMFGetService, IKsControl)]
pub struct PocketCamMediaStream {
    event_queue: SendSync<IMFMediaEventQueue>,
    stream_desc: SendSync<IMFStreamDescriptor>,
    attrs: SendSync<IMFAttributes>,
    inner: Mutex<StreamInner>,
}

impl PocketCamMediaStream {
    pub fn new(stream_desc: IMFStreamDescriptor) -> Result<Self> {
        OBJECT_COUNT.fetch_add(1, Ordering::SeqCst);
        unsafe {
            let event_queue = MFCreateEventQueue()?;
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 4)?;
            let attrs = attrs.unwrap();
            attrs.SetUINT32(&MF_DEVICESTREAM_STREAM_ID, 0)?;
            attrs.SetGUID(&MF_DEVICESTREAM_STREAM_CATEGORY, &PINNAME_VIDEO_CAPTURE)?;
            attrs.SetUINT32(&MF_DEVICESTREAM_TRANSFORM_STREAM_ID, 0)?;

            Ok(Self {
                event_queue: SendSync(event_queue),
                stream_desc: SendSync(stream_desc),
                attrs: SendSync(attrs),
                inner: Mutex::new(StreamInner {
                    state: MF_STREAM_STATE_STOPPED,
                    shutdown: false,
                    width: 1920,
                    height: 1080,
                    fps: 30,
                    tick: 0,
                    reader: PipeFrameReader::new(),
                    nv12_out: Vec::new(),
                }),
            })
        }
    }

    pub fn apply_media_type(&self, mt: &IMFMediaType) {
        unsafe {
            if let Ok(size) = mt.GetUINT64(&MF_MT_FRAME_SIZE) {
                let w = (size >> 32) as u32;
                let h = (size & 0xFFFF_FFFF) as u32;
                if w > 0 && h > 0 {
                    let mut inner = self.inner.lock().unwrap();
                    inner.width = w;
                    inner.height = h;
                }
            }
            if let Ok(rate) = mt.GetUINT64(&MF_MT_FRAME_RATE) {
                let num = (rate >> 32) as u32;
                let den = (rate & 0xFFFF_FFFF) as u32;
                if num > 0 && den > 0 {
                    let mut inner = self.inner.lock().unwrap();
                    inner.fps = (num / den).max(1);
                }
            }
        }
    }

    pub fn get_attributes(&self) -> Result<IMFAttributes> {
        Ok(self.attrs.0.clone())
    }

    pub fn start(&self) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.shutdown {
            return Err(MF_E_SHUTDOWN.into());
        }
        inner.state = MF_STREAM_STATE_RUNNING;
        drop(inner);
        unsafe {
            let var = PROPVARIANT::default();
            self.event_queue
                .QueueEventParamVar(MEStreamStarted.0 as u32, &GUID::zeroed(), S_OK, &var)
        }
    }

    pub fn stop(&self) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.shutdown {
            return Err(MF_E_SHUTDOWN.into());
        }
        inner.state = MF_STREAM_STATE_STOPPED;
        drop(inner);
        unsafe {
            let var = PROPVARIANT::default();
            self.event_queue
                .QueueEventParamVar(MEStreamStopped.0 as u32, &GUID::zeroed(), S_OK, &var)
        }
    }

    pub fn pause(&self) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.shutdown {
            return Err(MF_E_SHUTDOWN.into());
        }
        inner.state = MF_STREAM_STATE_PAUSED;
        drop(inner);
        unsafe {
            let var = PROPVARIANT::default();
            self.event_queue
                .QueueEventParamVar(MEStreamPaused.0 as u32, &GUID::zeroed(), S_OK, &var)
        }
    }

    pub fn shutdown(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.shutdown = true;
        drop(inner);
        unsafe {
            let _ = self.event_queue.Shutdown();
        }
    }
}

impl Drop for PocketCamMediaStream {
    fn drop(&mut self) {
        OBJECT_COUNT.fetch_sub(1, Ordering::SeqCst);
    }
}

impl IMFMediaEventGenerator_Impl for PocketCamMediaStream_Impl {
    fn GetEvent(
        &self,
        dwflags: windows::Win32::Media::MediaFoundation::MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS,
    ) -> Result<IMFMediaEvent> {
        unsafe { self.event_queue.GetEvent(dwflags.0) }
    }

    fn BeginGetEvent(
        &self,
        pcallback: Ref<'_, windows::Win32::Media::MediaFoundation::IMFAsyncCallback>,
        punkstate: Ref<'_, IUnknown>,
    ) -> Result<()> {
        unsafe { self.event_queue.BeginGetEvent(pcallback.as_ref(), punkstate.as_ref()) }
    }

    fn EndGetEvent(
        &self,
        presult: Ref<'_, windows::Win32::Media::MediaFoundation::IMFAsyncResult>,
    ) -> Result<IMFMediaEvent> {
        unsafe { self.event_queue.EndGetEvent(presult.as_ref()) }
    }

    fn QueueEvent(
        &self,
        met: u32,
        guidextendedtype: *const GUID,
        hrstatus: HRESULT,
        pvvalue: *const PROPVARIANT,
    ) -> Result<()> {
        unsafe {
            self.event_queue
                .QueueEventParamVar(met, guidextendedtype, hrstatus, pvvalue)
        }
    }
}

impl IMFMediaStream_Impl for PocketCamMediaStream_Impl {
    fn GetMediaSource(&self) -> Result<IMFMediaSource> {
        Err(E_NOTIMPL.into())
    }

    fn GetStreamDescriptor(&self) -> Result<IMFStreamDescriptor> {
        Ok(self.stream_desc.0.clone())
    }

    fn RequestSample(&self, ptoken: Ref<'_, IUnknown>) -> Result<()> {
        let (w, h, fps, frame_bytes) = {
            let mut inner = self.inner.lock().unwrap();
            if inner.shutdown {
                return Err(MF_E_SHUTDOWN.into());
            }
            let w = inner.width;
            let h = inner.height;
            let fps = inner.fps.max(1);
            inner.tick = inner.tick.wrapping_add(1);
            let tick = inner.tick;

            let got_frame = inner.reader.poll(w, h);
            let StreamInner {
                reader,
                nv12_out,
                ..
            } = &mut *inner;

            if got_frame && reader.src_width > 0 && reader.src_height > 0 {
                resize_nv12(
                    &reader.raw_nv12,
                    reader.src_width,
                    reader.src_height,
                    nv12_out,
                    w,
                    h,
                );
            } else {
                fill_standby_nv12(nv12_out, w, h, tick);
            }
            (w, h, fps, nv12_out.clone())
        };

        unsafe {
            let buf: IMFMediaBuffer = MFCreateMemoryBuffer(frame_bytes.len() as u32)?;
            let mut dst_ptr = std::ptr::null_mut();
            buf.Lock(&mut dst_ptr, None, None)?;
            std::ptr::copy_nonoverlapping(frame_bytes.as_ptr(), dst_ptr, frame_bytes.len());
            buf.Unlock()?;
            buf.SetCurrentLength(frame_bytes.len() as u32)?;

            let sample: IMFSample = MFCreateSample()?;
            sample.AddBuffer(&buf)?;
            sample.SetSampleTime(MFGetSystemTime())?;
            sample.SetSampleDuration(10_000_000i64 / fps as i64)?;
            let _ = (w, h);

            if let Some(tok) = ptoken.as_ref() {
                sample.SetUnknown(&MFSampleExtension_Token, tok)?;
            }

            let sample_unk: IUnknown = sample.cast()?;
            self.event_queue.QueueEventParamUnk(
                MEMediaSample.0 as u32,
                &GUID::zeroed(),
                S_OK,
                &sample_unk,
            )?;
        }
        Ok(())
    }
}

impl IMFMediaStream2_Impl for PocketCamMediaStream_Impl {
    fn SetStreamState(&self, value: MF_STREAM_STATE) -> Result<()> {
        match value {
            MF_STREAM_STATE_RUNNING => self.start(),
            MF_STREAM_STATE_STOPPED => self.stop(),
            MF_STREAM_STATE_PAUSED => self.pause(),
            _ => Err(E_INVALIDARG.into()),
        }
    }

    fn GetStreamState(&self) -> Result<MF_STREAM_STATE> {
        let inner = self.inner.lock().unwrap();
        Ok(inner.state)
    }
}

impl IMFGetService_Impl for PocketCamMediaStream_Impl {
    fn GetService(
        &self,
        _guidservice: *const GUID,
        _riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> Result<()> {
        if ppvobject.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *ppvobject = std::ptr::null_mut() };
        Err(E_NOINTERFACE.into())
    }
}

impl IKsControl_Impl for PocketCamMediaStream_Impl {
    fn KsProperty(
        &self,
        _property: *const KSIDENTIFIER,
        _propertylength: u32,
        _propertydata: *mut c_void,
        _datalength: u32,
        bytesreturned: *mut u32,
    ) -> Result<()> {
        if !bytesreturned.is_null() {
            unsafe { *bytesreturned = 0 };
        }
        Err(PROPERTY_NOT_FOUND.into())
    }

    fn KsMethod(
        &self,
        _method: *const KSIDENTIFIER,
        _methodlength: u32,
        _methoddata: *mut c_void,
        _datalength: u32,
        bytesreturned: *mut u32,
    ) -> Result<()> {
        if !bytesreturned.is_null() {
            unsafe { *bytesreturned = 0 };
        }
        Err(E_NOTIMPL.into())
    }

    fn KsEvent(
        &self,
        _event: *const KSIDENTIFIER,
        _eventlength: u32,
        _eventdata: *mut c_void,
        _datalength: u32,
        bytesreturned: *mut u32,
    ) -> Result<()> {
        if !bytesreturned.is_null() {
            unsafe { *bytesreturned = 0 };
        }
        Err(E_NOTIMPL.into())
    }
}
