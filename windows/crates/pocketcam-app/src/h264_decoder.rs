use std::sync::Arc;
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFMediaBuffer, IMFSample, IMFTransform, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
    MF_MT_SUBTYPE, MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT, MFT_OUTPUT_DATA_BUFFER, MFT_REGISTER_TYPE_INFO, MFCreateMemoryBuffer,
    MFCreateMediaType, MFCreateSample, MFTEnumEx, MFMediaType_Video, MFStartup, MFShutdown,
    MFVideoFormat_H264, MFVideoFormat_NV12, MF_VERSION,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
use windows::core::GUID;

pub struct DecodedFrame {
    pub width: u32,
    pub height: u32,
    pub nv12: Vec<u8>,
    pub rgba: Vec<u8>,
}

pub struct H264Decoder {
    mft: Option<IMFTransform>,
    width: u32,
    height: u32,
    stride: u32,
    output_buf_size: u32,
    com_init: bool,
}

impl H264Decoder {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            let com_init = hr.is_ok();
            MFStartup(MF_VERSION, 0).map_err(|e| format!("MFStartup failed: {e}"))?;

            let in_type = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Video,
                guidSubtype: MFVideoFormat_H264,
            };
            let out_type = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Video,
                guidSubtype: MFVideoFormat_NV12,
            };

            let mut activates_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count = 0u32;
            MFTEnumEx(
                windows::Win32::Media::MediaFoundation::MFT_CATEGORY_VIDEO_DECODER,
                MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
                Some(&in_type),
                Some(&out_type),
                &mut activates_ptr,
                &mut count,
            )
            .map_err(|e| format!("MFTEnumEx H264 decoder failed: {e}"))?;

            if count == 0 || activates_ptr.is_null() {
                let _ = MFShutdown();
                return Err("No Media Foundation H.264 decoder MFT found".into());
            }

            let activates = std::slice::from_raw_parts_mut(activates_ptr, count as usize);
            let mut selected_mft: Option<IMFTransform> = None;
            for act_opt in activates.iter_mut() {
                if let Some(act) = act_opt.take() {
                    if selected_mft.is_none() {
                        if let Ok(mft) = act.ActivateObject::<IMFTransform>() {
                            selected_mft = Some(mft);
                        }
                    }
                    drop(act);
                }
            }
            CoTaskMemFree(Some(activates_ptr as *const _));

            let mft = selected_mft.ok_or_else(|| "Failed to activate H.264 MFT".to_string())?;

            // Enable low-latency decoding if supported
            if let Ok(attrs) = mft.GetAttributes() {
                let mf_low_latency = GUID::from_u128(0x9c27891a_ed7a_40e1_88e8_b22727a024ee);
                let _ = attrs.SetUINT32(&mf_low_latency, 1);
            }

            let input_mt = MFCreateMediaType().map_err(|e| format!("MFCreateMediaType: {e}"))?;
            input_mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(|e| e.to_string())?;
            input_mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264).map_err(|e| e.to_string())?;
            mft.SetInputType(0, &input_mt, 0).map_err(|e| format!("SetInputType H264: {e}"))?;

            Self::negotiate_nv12_output(&mft)?;

            let (w, h, stride) = Self::read_output_geometry(&mft, 1920, 1080);
            let info = mft.GetOutputStreamInfo(0).map_err(|e| format!("GetOutputStreamInfo: {e}"))?;

            let _ = mft.ProcessMessage(
                windows::Win32::Media::MediaFoundation::MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
                0,
            );
            let _ = mft.ProcessMessage(
                windows::Win32::Media::MediaFoundation::MFT_MESSAGE_NOTIFY_START_OF_STREAM,
                0,
            );

            Ok(Self {
                mft: Some(mft),
                width: w,
                height: h,
                stride,
                output_buf_size: info.cbSize.max(w * h * 3 / 2),
                com_init,
            })
        }
    }

    unsafe fn negotiate_nv12_output(mft: &IMFTransform) -> Result<(), String> {
        let mut idx = 0u32;
        loop {
            match unsafe { mft.GetOutputAvailableType(0, idx) } {
                Ok(mt) => {
                    if let Ok(sub) = unsafe { mt.GetGUID(&MF_MT_SUBTYPE) } {
                        if sub == MFVideoFormat_NV12 {
                            unsafe {
                                mft.SetOutputType(0, &mt, 0)
                                    .map_err(|e| format!("SetOutputType NV12: {e}"))?;
                            }
                            return Ok(());
                        }
                    }
                    idx += 1;
                }
                Err(e) => {
                    return Err(format!("No NV12 output type on H.264 MFT: {e}"));
                }
            }
        }
    }

    unsafe fn read_output_geometry(mft: &IMFTransform, fallback_w: u32, fallback_h: u32) -> (u32, u32, u32) {
        if let Ok(mt) = unsafe { mft.GetOutputCurrentType(0) } {
            let (w, h) = match unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE) } {
                Ok(sz) => (((sz >> 32) as u32).max(2), ((sz & 0xFFFF_FFFF) as u32).max(2)),
                Err(_) => (fallback_w, fallback_h),
            };
            let stride = unsafe { mt.GetUINT32(&MF_MT_DEFAULT_STRIDE) }.unwrap_or(w);
            (w, h, stride.max(w))
        } else {
            (fallback_w, fallback_h, fallback_w)
        }
    }

    pub fn decode_annex_b(&mut self, pts_us: u64, hint_w: u16, hint_h: u16, annex_b: &[u8]) -> Result<Option<Arc<DecodedFrame>>, String> {
        if annex_b.is_empty() {
            return Ok(None);
        }
        unsafe {
            let buf: IMFMediaBuffer = MFCreateMemoryBuffer(annex_b.len() as u32).map_err(|e| e.to_string())?;
            let mut ptr = std::ptr::null_mut();
            buf.Lock(&mut ptr, None, None).map_err(|e| e.to_string())?;
            std::ptr::copy_nonoverlapping(annex_b.as_ptr(), ptr, annex_b.len());
            buf.Unlock().map_err(|e| e.to_string())?;
            buf.SetCurrentLength(annex_b.len() as u32).map_err(|e| e.to_string())?;

            let sample: IMFSample = MFCreateSample().map_err(|e| e.to_string())?;
            sample.AddBuffer(&buf).map_err(|e| e.to_string())?;
            sample.SetSampleTime((pts_us * 10) as i64).map_err(|e| e.to_string())?;

            let mft = self.mft.as_ref().ok_or("decoder released")?;
            mft.ProcessInput(0, &sample, 0).map_err(|e| format!("ProcessInput: {e}"))?;

            let mut latest: Option<Arc<DecodedFrame>> = None;
            loop {
                let out_buf: IMFMediaBuffer = MFCreateMemoryBuffer(self.output_buf_size.max(self.stride * self.height * 2))
                    .map_err(|e| e.to_string())?;
                let out_sample: IMFSample = MFCreateSample().map_err(|e| e.to_string())?;
                out_sample.AddBuffer(&out_buf).map_err(|e| e.to_string())?;

                let mut out_data = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: std::mem::ManuallyDrop::new(Some(out_sample.clone())),
                    dwStatus: 0,
                    pEvents: std::mem::ManuallyDrop::new(None),
                }];
                let mut status = 0u32;
                let res = mft.ProcessOutput(0, &mut out_data, &mut status);
                std::mem::ManuallyDrop::drop(&mut out_data[0].pSample);
                std::mem::ManuallyDrop::drop(&mut out_data[0].pEvents);

                match res {
                    Ok(()) => {
                        if let Some(frame) = self.extract_frame(&out_sample, hint_w, hint_h)? {
                            latest = Some(Arc::new(frame));
                        }
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                        break;
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                        Self::negotiate_nv12_output(mft)?;
                        let (w, h, stride) = Self::read_output_geometry(mft, hint_w as u32, hint_h as u32);
                        self.width = w;
                        self.height = h;
                        self.stride = stride;
                        if let Ok(info) = mft.GetOutputStreamInfo(0) {
                            self.output_buf_size = info.cbSize.max(stride * h * 3 / 2);
                        }
                    }
                    Err(e) => {
                        return Err(format!("ProcessOutput: {e}"));
                    }
                }
            }
            Ok(latest)
        }
    }

    unsafe fn extract_frame(&self, sample: &IMFSample, hint_w: u16, hint_h: u16) -> Result<Option<DecodedFrame>, String> {
        let w = if hint_w > 0 && hint_w as u32 <= self.width { hint_w as u32 } else { self.width };
        let h = if hint_h > 0 && hint_h as u32 <= self.height { hint_h as u32 } else { self.height };
        let stride = self.stride.max(self.width);

        let buf = unsafe { sample.ConvertToContiguousBuffer().map_err(|e| e.to_string())? };
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        unsafe { buf.Lock(&mut ptr, None, Some(&mut len)).map_err(|e| e.to_string())? };
        let raw = unsafe { std::slice::from_raw_parts(ptr, len as usize) };

        let needed_src = (stride * self.height + stride * (self.height / 2)) as usize;
        if raw.len() < needed_src {
            unsafe { let _ = buf.Unlock(); }
            return Ok(None);
        }

        // Pack into tight w*h NV12 (no alignment padding) for virtual camera IPC
        let y_len = (w * h) as usize;
        let uv_len = y_len / 2;
        let mut nv12 = vec![0u8; y_len + uv_len];
        for row in 0..h as usize {
            let src_off = row * stride as usize;
            let dst_off = row * w as usize;
            nv12[dst_off..dst_off + w as usize].copy_from_slice(&raw[src_off..src_off + w as usize]);
        }
        let src_uv_base = (stride * self.height) as usize;
        for row in 0..(h / 2) as usize {
            let src_off = src_uv_base + row * stride as usize;
            let dst_off = y_len + row * w as usize;
            nv12[dst_off..dst_off + w as usize].copy_from_slice(&raw[src_off..src_off + w as usize]);
        }
        unsafe { let _ = buf.Unlock(); }

        let rgba = nv12_to_rgba(&nv12, w, h);
        Ok(Some(DecodedFrame { width: w, height: h, nv12, rgba }))
    }
}

impl Drop for H264Decoder {
    fn drop(&mut self) {
        // Release the COM transform BEFORE shutting down Media Foundation and COM.
        drop(self.mft.take());
        unsafe {
            let _ = MFShutdown();
            if self.com_init {
                windows::Win32::System::Com::CoUninitialize();
            }
        }
    }
}

pub fn nv12_to_rgba(nv12: &[u8], width: u32, height: u32) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let y_plane = &nv12[..w * h];
    let uv_plane = &nv12[w * h..];
    let mut rgba = vec![255u8; w * h * 4];

    for y in 0..h {
        let y_row = y * w;
        let uv_row = (y / 2) * w;
        for x in 0..w {
            let y_val = y_plane[y_row + x] as i32;
            let uv_idx = uv_row + (x & !1);
            let u = uv_plane[uv_idx] as i32 - 128;
            let v = uv_plane[uv_idx + 1] as i32 - 128;

            // Full-range / BT.601 YUV -> RGB
            let r = (y_val + ((359 * v) >> 8)).clamp(0, 255) as u8;
            let g = (y_val - ((88 * u + 183 * v) >> 8)).clamp(0, 255) as u8;
            let b = (y_val + ((454 * u) >> 8)).clamp(0, 255) as u8;

            let out = (y_row + x) * 4;
            rgba[out] = r;
            rgba[out + 1] = g;
            rgba[out + 2] = b;
            rgba[out + 3] = 255;
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mf_h264_decoder_initializes() {
        let dec = H264Decoder::new();
        assert!(dec.is_ok(), "Expected Media Foundation H.264 decoder: {:?}", dec.err());
    }

    #[test]
    fn nv12_to_rgba_converts_neutral_gray() {
        // 4x4 NV12: Y=128, U=128, V=128 -> R=G=B=128
        let mut nv12 = vec![128u8; 4 * 4];
        nv12.extend(vec![128u8; 4 * 2]);
        let rgba = nv12_to_rgba(&nv12, 4, 4);
        assert_eq!(rgba.len(), 4 * 4 * 4);
        assert_eq!(&rgba[0..4], &[128, 128, 128, 255]);
    }
}
