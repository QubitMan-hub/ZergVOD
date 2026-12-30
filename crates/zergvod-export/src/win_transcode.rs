//! Encodes with Media Foundation, so nothing has to be installed on Windows.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::sync::OnceLock;

use windows::core::{Interface, GUID, PCWSTR};
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
    ID3D11VideoContext, ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    D3D11_BIND_RENDER_TARGET, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Media::MediaFoundation::{
    eAVEncCommonRateControlMode_CBR, eAVEncH264VProfile_High, CODECAPI_AVEncCommonMeanBitRate,
    CODECAPI_AVEncCommonQualityVsSpeed, CODECAPI_AVEncCommonRateControlMode, ICodecAPI,
    IMF2DBuffer, IMF2DBuffer2, IMFDXGIBuffer, IMFDXGIDeviceManager, IMFMediaType, IMFSample,
    IMFSinkWriter, IMFSourceReader, IMFVideoSampleAllocatorEx, MF2DBuffer_LockFlags_Read,
    MFAudioFormat_AAC, MFAudioFormat_PCM, MFCreateAttributes, MFCreateDXGIDeviceManager,
    MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL,
    MFCreateSourceReaderFromURL, MFCreateVideoSampleAllocatorEx, MFMediaType_Audio,
    MFMediaType_Video, MFNominalRange_16_235, MFStartup, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFVideoFormat_P010, MFVideoInterlace_Progressive, MFVideoPrimaries_BT709, MFVideoTransFunc_709,
    MFVideoTransferMatrix_BT709, MFSTARTUP_NOSOCKET, MF_E_SAMPLEALLOCATOR_EMPTY,
    MF_MT_AAC_PAYLOAD_TYPE, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION,
    MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SA_D3D11_BINDFLAGS, MF_SINK_WRITER_D3D_MANAGER,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_D3D_MANAGER,
    MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
};
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::Variant::VARIANT;

use crate::desktop::normalize_windows_shell_path;
use crate::gif_enc::GifEncoder;
use crate::overlay::Overlay;
use crate::share::{
    frame_step, gif_size, Encode, Frame, Gif, GifPlan, LevelMeter, SizePlan, FREEZE_SECS,
};
use crate::{ExportError, ExportJob, ExportResult};

const VIDEO_STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const HNS_PER_SEC: i64 = 10_000_000;
const AUDIO_RATE: u32 = 48_000;

static MF_EXPORT_INIT: OnceLock<Result<(), String>> = OnceLock::new();

fn ensure_mf_started() -> ExportResult<()> {
    // Both last until ZergVOD quits, for all threads: each request runs on a new one.
    let res = MF_EXPORT_INIT.get_or_init(|| unsafe {
        let _ = CoIncrementMTAUsage();
        zergvod_core::check_media_parts()?;
        MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).map_err(|e| format!("MFStartup failed: {e}"))
    });
    match res {
        Ok(()) => Ok(()),
        Err(msg) => Err(ExportError::Failed(msg.clone())),
    }
}

/// Labels a Media Foundation error with the step that failed.
fn mf(step: &'static str) -> impl FnOnce(windows::core::Error) -> ExportError {
    move |e| ExportError::Failed(format!("{step}: {e}"))
}

fn wide_clean_path(p: &Path) -> Vec<u16> {
    let clean = normalize_windows_shell_path(&p.to_string_lossy());
    clean.encode_utf16().chain(std::iter::once(0)).collect()
}

fn pack_u32_pair(hi: u32, lo: u32) -> u64 {
    (u64::from(hi) << 32) | u64::from(lo)
}

fn new_media_type(major: &GUID, subtype: &GUID) -> ExportResult<IMFMediaType> {
    unsafe {
        let mt = MFCreateMediaType().map_err(mf("MFCreateMediaType"))?;
        mt.SetGUID(&MF_MT_MAJOR_TYPE, major)
            .map_err(mf("major type"))?;
        mt.SetGUID(&MF_MT_SUBTYPE, subtype).map_err(mf("subtype"))?;
        Ok(mt)
    }
}

fn video_media_type(subtype: &GUID, w: u32, h: u32, fps: u32) -> ExportResult<IMFMediaType> {
    let mt = new_media_type(&MFMediaType_Video, subtype)?;
    unsafe {
        mt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .and_then(|()| mt.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(w, h)))
            .and_then(|()| mt.SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(fps, 1)))
            .and_then(|()| mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u32_pair(1, 1)))
            // Players guess the colours of untagged clips, and get them wrong below 720p.
            .and_then(|()| mt.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32))
            .and_then(|()| mt.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32))
            .and_then(|()| mt.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32))
            .and_then(|()| mt.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32))
            .map_err(mf("video media type"))?;
    }
    Ok(mt)
}

/// 48 kHz 16-bit stereo, the only PCM layout this module uses.
fn audio_media_type(subtype: &GUID, bytes_per_sec: u32) -> ExportResult<IMFMediaType> {
    let mt = new_media_type(&MFMediaType_Audio, subtype)?;
    unsafe {
        mt.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
            .and_then(|()| mt.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, AUDIO_RATE))
            .and_then(|()| mt.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2))
            .and_then(|()| mt.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_sec))
            .map_err(mf("audio media type"))?;
    }
    Ok(mt)
}

fn pcm_media_type() -> ExportResult<IMFMediaType> {
    let mt = audio_media_type(&MFAudioFormat_PCM, AUDIO_RATE * 4)?;
    unsafe { mt.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4) }.map_err(mf("PCM block align"))?;
    Ok(mt)
}

fn new_sample(bytes: &[u8], time_hns: i64, duration_hns: i64) -> ExportResult<IMFSample> {
    unsafe {
        let buf = MFCreateMemoryBuffer(bytes.len() as u32).map_err(mf("MFCreateMemoryBuffer"))?;
        let mut ptr: *mut u8 = std::ptr::null_mut();
        buf.Lock(&mut ptr, None, None).map_err(mf("Lock(out)"))?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        buf.Unlock().map_err(mf("Unlock(out)"))?;
        buf.SetCurrentLength(bytes.len() as u32)
            .map_err(mf("SetCurrentLength"))?;
        let sample = MFCreateSample().map_err(mf("MFCreateSample"))?;
        sample.AddBuffer(&buf).map_err(mf("AddBuffer"))?;
        sample
            .SetSampleTime(time_hns)
            .map_err(mf("SetSampleTime"))?;
        sample
            .SetSampleDuration(duration_hns)
            .map_err(mf("SetSampleDuration"))?;
        Ok(sample)
    }
}

/// Runs `f` on the bytes of a decoded sample.
fn with_sample_bytes<R>(sample: &IMFSample, f: impl FnOnce(&[u8]) -> R) -> ExportResult<R> {
    unsafe {
        let buf = sample
            .ConvertToContiguousBuffer()
            .map_err(mf("ConvertToContiguousBuffer"))?;
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut len = 0u32;
        buf.Lock(&mut ptr, None, Some(&mut len))
            .map_err(mf("Lock(decoded)"))?;
        let out = if ptr.is_null() {
            None
        } else {
            Some(f(std::slice::from_raw_parts(ptr, len as usize)))
        };
        let _ = buf.Unlock();
        out.ok_or_else(|| ExportError::Failed("decoder returned an empty buffer".into()))
    }
}

/// Runs `f` on the bytes of a decoded picture and the length of its rows in memory.
fn with_picture_bytes<R>(
    sample: &IMFSample,
    row_bytes: usize,
    f: impl FnOnce(&[u8], usize) -> R,
) -> ExportResult<R> {
    let picture = unsafe { sample.GetBufferByIndex(0) }.and_then(|b| b.cast::<IMF2DBuffer2>());
    let Ok(picture) = picture else {
        return with_sample_bytes(sample, |bytes| f(bytes, row_bytes));
    };
    let (mut first_row, mut start) = (std::ptr::null_mut(), std::ptr::null_mut());
    let (mut stride, mut len) = (0i32, 0u32);
    unsafe {
        picture
            .Lock2DSize(
                MF2DBuffer_LockFlags_Read,
                &mut first_row,
                &mut stride,
                &mut start,
                &mut len,
            )
            .map_err(mf("Lock(picture)"))?;
        let out = (!start.is_null()).then(|| {
            f(
                std::slice::from_raw_parts(start, len as usize),
                stride.unsigned_abs() as usize,
            )
        });
        let _ = picture.Unlock2D();
        out.ok_or_else(|| ExportError::Failed("decoder returned an empty picture".into()))
    }
}

/// Graphics device for exports that never leave the GPU.
struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    manager: IMFDXGIDeviceManager,
}

impl Gpu {
    fn new() -> ExportResult<Self> {
        ensure_mf_started()?;
        let null = || ExportError::Failed("no graphics device".into());
        let (mut device, mut context) = (None, None);
        let (mut token, mut manager) = (0u32, None);
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(mf("D3D11CreateDevice"))?;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)
                .map_err(mf("MFCreateDXGIDeviceManager"))?;
        }
        let device: ID3D11Device = device.ok_or_else(null)?;
        let context: ID3D11DeviceContext = context.ok_or_else(null)?;
        let manager = manager.ok_or_else(null)?;
        unsafe {
            // The decoder and the encoder use the device from their own threads.
            let threads: ID3D11Multithread = context.cast().map_err(mf("ID3D11Multithread"))?;
            let _ = threads.SetMultithreadProtected(true);
            manager
                .ResetDevice(&device, token)
                .map_err(mf("ResetDevice"))?;
        }
        Ok(Self {
            device,
            context,
            manager,
        })
    }
}

/// Crops and scales decoded frames on the GPU.
struct GpuScaler {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    info: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    allocator: IMFVideoSampleAllocatorEx,
}

impl GpuScaler {
    fn new(
        gpu: &Gpu,
        src: (u32, u32),
        crop: RECT,
        out: (u32, u32),
        fps: u32,
    ) -> ExportResult<Self> {
        let video_device: ID3D11VideoDevice = gpu.device.cast().map_err(mf("video device"))?;
        let video_context: ID3D11VideoContext = gpu.context.cast().map_err(mf("video context"))?;
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputWidth: src.0,
            InputHeight: src.1,
            OutputWidth: out.0,
            OutputHeight: out.1,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            ..Default::default()
        };
        let whole = RECT {
            left: 0,
            top: 0,
            right: out.0 as i32,
            bottom: out.1 as i32,
        };
        // Bits: 2 = BT.709 matrix, 4 = 16-235 range. The same on both sides, so colours stay.
        let bt709 = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
            _bitfield: (1 << 2) | (1 << 4),
        };
        let frame = video_media_type(&MFVideoFormat_NV12, out.0, out.1, fps)?;
        let mut attrs = None;
        unsafe {
            let info = video_device
                .CreateVideoProcessorEnumerator(&desc)
                .map_err(mf("CreateVideoProcessorEnumerator"))?;
            let processor = video_device
                .CreateVideoProcessor(&info, 0)
                .map_err(mf("CreateVideoProcessor"))?;
            video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&crop));
            video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&whole));
            video_context.VideoProcessorSetStreamColorSpace(&processor, 0, &bt709);
            video_context.VideoProcessorSetOutputColorSpace(&processor, &bt709);
            // Drivers may add denoising or sharpening of their own.
            video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);

            MFCreateAttributes(&mut attrs, 1).map_err(mf("MFCreateAttributes(frames)"))?;
            let attrs = attrs.ok_or_else(|| ExportError::Failed("null attributes".into()))?;
            attrs
                .SetUINT32(&MF_SA_D3D11_BINDFLAGS, D3D11_BIND_RENDER_TARGET.0 as u32)
                .map_err(mf("bind flags"))?;
            let mut raw = std::ptr::null_mut();
            MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut raw)
                .map_err(mf("MFCreateVideoSampleAllocatorEx"))?;
            let allocator = IMFVideoSampleAllocatorEx::from_raw(raw);
            allocator
                .SetDirectXManager(&gpu.manager)
                .and_then(|()| allocator.InitializeSampleAllocatorEx(4, 16, &attrs, &frame))
                .map_err(mf("frame pool"))?;
            Ok(Self {
                video_device,
                video_context,
                info,
                processor,
                allocator,
            })
        }
    }

    /// A free frame from the pool. The encoder gives frames back once it has read them.
    fn free_frame(&self, job: &ExportJob) -> ExportResult<IMFSample> {
        for _ in 0..5_000 {
            match unsafe { self.allocator.AllocateSample() } {
                Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY => {
                    job.check_cancelled()?;
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                other => return other.map_err(mf("AllocateSample")),
            }
        }
        Err(ExportError::Failed("the video encoder is stuck".into()))
    }

    fn scale(&self, decoded: &IMFSample, job: &ExportJob) -> ExportResult<IMFSample> {
        let out = self.free_frame(job)?;
        let (src_tex, src_index) = texture_of(decoded)?;
        let (out_tex, out_index) = texture_of(&out)?;
        let mut in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        in_desc.Anonymous.Texture2D.ArraySlice = src_index;
        let out_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        if out_index != 0 {
            return Err(ExportError::Failed("unexpected frame layout".into()));
        }
        let (mut in_view, mut out_view) = (None, None);
        unsafe {
            self.video_device
                .CreateVideoProcessorInputView(&src_tex, &self.info, &in_desc, Some(&mut in_view))
                .map_err(mf("input view"))?;
            self.video_device
                .CreateVideoProcessorOutputView(
                    &out_tex,
                    &self.info,
                    &out_desc,
                    Some(&mut out_view),
                )
                .map_err(mf("output view"))?;
            let out_view = out_view.ok_or_else(|| ExportError::Failed("null view".into()))?;
            let streams = [D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: std::mem::ManuallyDrop::new(in_view),
                ..Default::default()
            }];
            let res = self
                .video_context
                .VideoProcessorBlt(&self.processor, &out_view, 0, &streams);
            let [stream] = streams;
            drop(std::mem::ManuallyDrop::into_inner(stream.pInputSurface));
            res.map_err(mf("VideoProcessorBlt"))?;
            // The pool hands out frames that say they are empty, and encoders refuse those.
            let buffer = out.GetBufferByIndex(0).map_err(mf("frame buffer"))?;
            buffer
                .cast::<IMF2DBuffer>()
                .and_then(|b| b.GetContiguousLength())
                .and_then(|len| buffer.SetCurrentLength(len))
                .map_err(mf("frame length"))?;
        }
        Ok(out)
    }
}

/// The GPU texture behind a sample, and its index in a texture array.
fn texture_of(sample: &IMFSample) -> ExportResult<(ID3D11Texture2D, u32)> {
    unsafe {
        let buffer: IMFDXGIBuffer = sample
            .GetBufferByIndex(0)
            .and_then(|b| b.cast())
            .map_err(mf("frame is not on the GPU"))?;
        let mut raw = std::ptr::null_mut();
        buffer
            .GetResource(&ID3D11Texture2D::IID, &mut raw)
            .map_err(mf("GetResource"))?;
        let texture = ID3D11Texture2D::from_raw(raw);
        let index = buffer.GetSubresourceIndex().map_err(mf("frame index"))?;
        Ok((texture, index))
    }
}

/// Reads one file, with its audio tracks as 48 kHz stereo PCM.
struct Source {
    reader: IMFSourceReader,
    audio_streams: Vec<u32>,
}

/// The same with the video as SDR NV12.
struct ClipReader {
    source: Source,
    width: usize,
    height: usize,
    hdr: Option<HdrToSdr>,
}

impl Source {
    /// `audio_tracks` by position. Other streams are not read, because what nobody takes would
    /// pile up in memory.
    fn open(input: &Path, audio_tracks: &[usize], gpu: Option<&Gpu>) -> ExportResult<Self> {
        ensure_mf_started()?;
        let path_w = wide_clean_path(input);
        let mut attrs = None;
        unsafe { MFCreateAttributes(&mut attrs, 1) }.map_err(mf("MFCreateAttributes(reader)"))?;
        let attrs = attrs.ok_or_else(|| ExportError::Failed("null MF attributes".into()))?;
        let pcm = pcm_media_type()?;
        let mut audio_streams = Vec::new();
        let mut audio_seen = 0usize;
        unsafe {
            match gpu {
                Some(gpu) => attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &gpu.manager),
                None => attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1),
            }
            .map_err(mf("reader attributes"))?;
            let reader = MFCreateSourceReaderFromURL(PCWSTR(path_w.as_ptr()), &attrs)
                .map_err(mf("open clip"))?;
            reader
                .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
                .map_err(mf("select streams"))?;
            for idx in 0u32.. {
                let Ok(mt) = reader.GetNativeMediaType(idx, 0) else {
                    break;
                };
                if mt.GetGUID(&MF_MT_MAJOR_TYPE).ok() != Some(MFMediaType_Audio) {
                    continue;
                }
                if audio_tracks.contains(&audio_seen) {
                    reader
                        .SetStreamSelection(idx, true)
                        .and_then(|()| reader.SetCurrentMediaType(idx, None, &pcm))
                        .map_err(mf("decode audio track"))?;
                    audio_streams.push(idx);
                }
                audio_seen += 1;
            }
            Ok(Self {
                reader,
                audio_streams,
            })
        }
    }

    /// Next decoded sample of a stream, or `None` at the end. A decode error is an error, never
    /// a silent early end that would ship a cut-off file.
    fn read(&self, stream: u32) -> ExportResult<Option<(i64, IMFSample)>> {
        loop {
            let (mut flags, mut ts, mut sample) = (0u32, 0i64, None);
            unsafe {
                self.reader
                    .ReadSample(
                        stream,
                        0,
                        None,
                        Some(&mut flags),
                        Some(&mut ts),
                        Some(&mut sample),
                    )
                    .map_err(mf("decode clip"))?;
            }
            if let Some(s) = sample {
                return Ok(Some((ts, s)));
            }
            if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                return Ok(None);
            }
        }
    }
}

impl ClipReader {
    fn open(
        input: &Path,
        is_hdr: bool,
        audio_tracks: &[usize],
        gpu: Option<&Gpu>,
    ) -> ExportResult<Self> {
        let source = Source::open(input, audio_tracks, gpu)?;
        let reader = &source.reader;
        // Decoders of 10-bit HDR clips only offer P010. Everything else decodes to NV12.
        let format = if is_hdr {
            &MFVideoFormat_P010
        } else {
            &MFVideoFormat_NV12
        };
        let video_type = new_media_type(&MFMediaType_Video, format)?;
        unsafe {
            reader
                .SetStreamSelection(VIDEO_STREAM, true)
                .map_err(mf("select video"))?;
            reader
                .SetCurrentMediaType(VIDEO_STREAM, None, &video_type)
                .map_err(|e| {
                    ExportError::Failed(format!(
                        "Windows cannot decode this clip's video codec ({e}). For HEVC or AV1 clips, install the codec extension from the Microsoft Store."
                    ))
                })?;
        }

        let cur = unsafe { reader.GetCurrentMediaType(VIDEO_STREAM) }.map_err(mf("video type"))?;
        let size = unsafe { cur.GetUINT64(&MF_MT_FRAME_SIZE) }.map_err(mf("frame size"))?;
        let (width, height) = ((size >> 32) as usize, (size & 0xFFFF_FFFF) as usize);
        if width < 2 || height < 2 {
            return Err(ExportError::Failed("clip has no video size".into()));
        }
        Ok(Self {
            width,
            height,
            hdr: is_hdr.then(HdrToSdr::new),
            source,
        })
    }

    /// Runs `f` with the frame as SDR NV12: bytes, stride, and offset of the UV plane.
    fn with_nv12<R>(
        &mut self,
        sample: &IMFSample,
        f: impl FnOnce(&[u8], usize, usize) -> R,
    ) -> ExportResult<R> {
        let (w, h) = (self.width, self.height);
        let hdr = self.hdr.as_mut();
        let row_bytes = if hdr.is_some() { w * 2 } else { w };
        with_picture_bytes(sample, row_bytes, |src, stride| {
            let uv = uv_plane_offset(src.len(), stride, row_bytes, h)
                .ok_or_else(|| ExportError::Failed("unknown decoded frame layout".into()))?;
            Ok(match hdr {
                Some(hdr) => f(hdr.convert(src, w, h, stride, uv), w, w * h),
                None => f(src, stride, uv),
            })
        })?
    }
}

/// Where the UV plane of a decoded NV12 or P010 frame starts.
///
/// Decoders add rows below the picture (1080 become 1088 or 1152), and nothing says how many. The
/// buffer is always 1.5 planes, so its length tells.
fn uv_plane_offset(len: usize, stride: usize, row_bytes: usize, height: usize) -> Option<usize> {
    let rows = (len * 2 / 3).checked_div(stride)?;
    (stride >= row_bytes && rows >= height).then_some(rows * stride)
}

/// Adds the PCM of several tracks into one, aligned by time stamp.
struct AudioMixer {
    /// Mixed samples from `start_frame` on, stereo interleaved.
    pending: Vec<i32>,
    start_frame: i64,
    /// How far each stream has been read, in frames. `i64::MAX` once it ended.
    read_to: Vec<i64>,
    /// Sound after this frame is left out.
    end: Option<i64>,
}

impl AudioMixer {
    fn new(streams: usize) -> Self {
        Self {
            pending: Vec::new(),
            start_frame: 0,
            read_to: vec![0; streams],
            end: None,
        }
    }

    /// Adds stereo samples that begin at frame `at`.
    fn add(&mut self, stream: usize, at: i64, frames: &[[u8; 4]]) {
        // Timestamps round to slightly less or more than the previous end. Keep it gapless.
        let expected = self.read_to[stream];
        let at = if (at - expected).abs() <= 64 {
            expected
        } else {
            at
        };
        // Sound from before the start, or that this stream already gave, is left out.
        let skip = ((expected - at).max(0) as usize).min(frames.len());
        let (at, frames) = (at + skip as i64, &frames[skip..]);
        if frames.is_empty() {
            return;
        }
        let base = ((at - self.start_frame).max(0) * 2) as usize;
        let samples = frames.len() * 2;
        if self.pending.len() < base + samples {
            self.pending.resize(base + samples, 0);
        }
        let new = frames.as_flattened().as_chunks::<2>().0;
        for (dst, s) in self.pending[base..].iter_mut().zip(new) {
            *dst += i32::from(i16::from_le_bytes(*s));
        }
        self.read_to[stream] = at + frames.len() as i64;
    }

    /// Goes on with silence when all sound ended before `frame`. The MP4 writer waits for sound
    /// before it takes more video, which made such an export take minutes.
    fn fill_to(&mut self, frame: i64) {
        let samples = ((frame - self.start_frame).max(0) * 2) as usize;
        if self.pending.len() < samples {
            self.pending.resize(samples, 0);
        }
    }

    /// Takes everything that all streams have already contributed to.
    fn take_ready(&mut self) -> Option<(i64, Vec<u8>)> {
        let have = self.start_frame + (self.pending.len() / 2) as i64;
        let ready = self.read_to.iter().copied().min().unwrap_or(0).min(have);
        let ready = self.end.map_or(ready, |end| ready.min(end));
        let n = ((ready - self.start_frame) * 2) as usize;
        if ready <= self.start_frame {
            return None;
        }
        let bytes = self
            .pending
            .drain(..n)
            .flat_map(|s| (s.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16).to_le_bytes())
            .collect();
        let at = self.start_frame;
        self.start_frame = ready;
        Some((at, bytes))
    }
}

/// An MP4 file with H.264 video, AAC sound, or both.
struct Mp4Sink {
    writer: IMFSinkWriter,
    video: Option<u32>,
    audio: Option<u32>,
}

/// Size, frame rate and bitrate of the video in a file.
struct VideoFormat {
    width: u32,
    height: u32,
    fps: u32,
    kbps: u32,
}

impl Mp4Sink {
    fn create(
        path: &Path,
        video: Option<&VideoFormat>,
        audio_kbps: Option<u32>,
        gpu: Option<&Gpu>,
    ) -> ExportResult<Self> {
        let path_w = wide_clean_path(path);
        let mut attrs = None;
        unsafe { MFCreateAttributes(&mut attrs, 2) }.map_err(mf("MFCreateAttributes(writer)"))?;
        let attrs = attrs.ok_or_else(|| ExportError::Failed("null writer attributes".into()))?;
        // Throttling stays on: it stops decoded frames from piling up in memory.
        let writer = unsafe {
            let _ = attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
            if let Some(gpu) = gpu {
                attrs
                    .SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &gpu.manager)
                    .map_err(mf("writer device"))?;
            }
            MFCreateSinkWriterFromURL(PCWSTR(path_w.as_ptr()), None, &attrs)
                .map_err(mf("MFCreateSinkWriterFromURL"))?
        };

        let add_video = |format: &VideoFormat| unsafe {
            let VideoFormat {
                width, height, fps, ..
            } = *format;
            let bitrate = format.kbps * 1_000;
            let out = video_media_type(&MFVideoFormat_H264, width, height, fps)?;
            let input = video_media_type(&MFVideoFormat_NV12, width, height, fps)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)
                .and_then(|()| {
                    out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)
                })
                .map_err(mf("video bitrate"))?;
            let idx = writer.AddStream(&out).map_err(mf("AddStream(video)"))?;
            writer
                .SetInputMediaType(idx, &input, None)
                .map_err(mf("SetInputMediaType(video)"))?;
            // Encoders treat the media type's bitrate as a hint. Ask for it explicitly.
            let mut api: *mut core::ffi::c_void = std::ptr::null_mut();
            if writer
                .GetServiceForStream(idx, &GUID::zeroed(), &ICodecAPI::IID, &mut api)
                .is_ok()
                && !api.is_null()
            {
                let api = ICodecAPI::from_raw(api);
                let cbr = VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32);
                let _ = api.SetValue(&CODECAPI_AVEncCommonRateControlMode, &cbr);
                let _ = api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bitrate));
                // Small clips need every bit. The graphics card has the time to look longer.
                if width * height * fps <= 1_280 * 720 * 60 {
                    let slow = VARIANT::from(100u32);
                    let _ = api.SetValue(&CODECAPI_AVEncCommonQualityVsSpeed, &slow);
                }
            }
            Ok::<u32, ExportError>(idx)
        };
        let video = video.map(add_video).transpose()?;

        let add_audio = |kbps: u32| {
            let bytes_per_sec = aac_kbps(kbps) * 1_000 / 8;
            let out = audio_media_type(&MFAudioFormat_AAC, bytes_per_sec)?;
            let pcm = pcm_media_type()?;
            unsafe {
                let _ = out.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0);
                let idx = writer.AddStream(&out).map_err(mf("AddStream(audio)"))?;
                writer
                    .SetInputMediaType(idx, &pcm, None)
                    .map_err(mf("SetInputMediaType(audio)"))?;
                Ok::<u32, ExportError>(idx)
            }
        };
        let audio = audio_kbps.map(add_audio).transpose()?;
        unsafe { writer.BeginWriting() }.map_err(mf("BeginWriting"))?;
        Ok(Self {
            writer,
            video,
            audio,
        })
    }

    fn write(&self, stream: u32, bytes: &[u8], time: i64, duration: i64) -> ExportResult<()> {
        self.write_sample(stream, &new_sample(bytes, time, duration)?)
    }

    fn write_sample(&self, stream: u32, sample: &IMFSample) -> ExportResult<()> {
        unsafe { self.writer.WriteSample(stream, sample) }.map_err(mf("WriteSample"))
    }

    fn finish(self) -> ExportResult<()> {
        unsafe { self.writer.Finalize() }.map_err(mf("Finalize"))
    }
}

/// The bitrate that the AAC encoder of Windows has closest to this one.
fn aac_kbps(kbps: u32) -> u32 {
    match kbps {
        0..=112 => 96,
        113..=144 => 128,
        145..=176 => 160,
        _ => 192,
    }
}

/// Encodes a part to H.264 and AAC.
pub(crate) fn encode_video(encode: &Encode, plan: &SizePlan, job: &ExportJob) -> ExportResult<()> {
    // The tone curve for HDR clips only exists for the CPU.
    if !encode.info.is_hdr {
        match Gpu::new().and_then(|gpu| encode_pass(encode, plan, job, Some(&gpu))) {
            Err(ExportError::Failed(reason)) => {
                tracing::warn!(%reason, "Export on the GPU failed; using the CPU");
            }
            done => return done,
        }
    }
    encode_pass(encode, plan, job, None)
}

fn to_hns(secs: f64) -> i64 {
    (secs * HNS_PER_SEC as f64).round() as i64
}

fn encode_pass(
    encode: &Encode,
    plan: &SizePlan,
    job: &ExportJob,
    gpu: Option<&Gpu>,
) -> ExportResult<()> {
    let mut clip = ClipReader::open(encode.input, encode.info.is_hdr, encode.tracks, gpu)?;
    let source_size = (clip.width as u32, clip.height as u32);
    let frame = Frame::new(source_size, plan.height, encode.vertical);
    let (step, fps) = frame_step(encode.info.fps, plan.fps);
    let frame_hns = HNS_PER_SEC / i64::from(fps);

    let overlay = |png: &[u8]| Overlay::new(png, source_size, frame);
    let stamp = encode.stamp.map(overlay).transpose()?;
    let stops = encode.freezes.iter().map(|(t, _)| to_hns(*t)).collect();
    let mut shots = encode.freezes.iter().copied().peekable();

    let has_audio = !clip.source.audio_streams.is_empty();
    // Windows has no AAC below 96 kbps, so the picture gives up the difference.
    let extra_audio = aac_kbps(plan.audio_kbps).saturating_sub(plan.audio_kbps);
    let format = VideoFormat {
        width: frame.width,
        height: frame.height,
        fps,
        kbps: plan.video_kbps.saturating_sub(extra_audio).max(100),
    };
    // Pictures to draw on come back to main memory, and are small by then.
    let draws = stamp.is_some() || !encode.freezes.is_empty();
    let sink = Mp4Sink::create(
        encode.output,
        Some(&format),
        has_audio.then_some(plan.audio_kbps),
        gpu.filter(|_| !draws),
    )?;
    let video = sink.video.unwrap_or_default();
    let mut canvas = Canvas::new(source_size, frame, fps, gpu)?;
    let mut sound = Sound::new(clip.source.audio_streams.len(), to_hns(encode.start), stops);
    let (start_hns, length_hns) = (to_hns(encode.start), to_hns(encode.seconds));
    let stop_hns = to_hns(FREEZE_SECS);
    let total_hns = length_hns + stop_hns * encode.freezes.len() as i64;

    // How much the stops have added so far.
    let mut added_hns = 0;
    let (mut last_hns, mut last_slot) = (None, None);
    while let Some((ts, sample)) = clip.source.read(VIDEO_STREAM)? {
        job.check_cancelled()?;
        let ts = ts - start_hns;
        // Half a picture of tolerance: time stamps are rounded.
        if ts < -frame_hns / 4 {
            continue;
        }
        if ts >= length_hns - frame_hns / 4 {
            break;
        }
        // Every time slot of the export takes the first picture in it.
        let slot = (ts + frame_hns / 4) / frame_hns;
        if step > 1 && last_slot.replace(slot) == Some(slot) {
            continue;
        }
        let mut at = ts.max(0) + added_hns;
        if let Some(last) = last_hns {
            at = at.max(last + 1);
        }
        if !draws {
            canvas.write(&mut clip, &sample, &sink, at, frame_hns, job)?;
        } else {
            canvas.load(&mut clip, &sample, job)?;
            while let Some((_, png)) = shots.next_if(|(t, _)| to_hns(*t) <= ts.max(0)) {
                let clean = canvas.picture.clone();
                overlay(png)?.draw(&mut canvas.picture, canvas.width, canvas.height);
                if let Some(stamp) = &stamp {
                    stamp.draw(&mut canvas.picture, canvas.width, canvas.height);
                }
                for shown in 0..stop_hns / frame_hns {
                    job.check_cancelled()?;
                    let at = at + shown * frame_hns;
                    sink.write(video, &canvas.picture, at, frame_hns)?;
                    sound.pump(&clip.source, &sink, at, job)?;
                }
                canvas.picture = clean;
                added_hns += stop_hns;
                at += stop_hns;
            }
            if let Some(stamp) = &stamp {
                stamp.draw(&mut canvas.picture, canvas.width, canvas.height);
            }
            sink.write(video, &canvas.picture, at, frame_hns)?;
        }
        last_hns = Some(at);
        // Audio goes in step with the video. The MP4 writer would hold all video in memory
        // while it waits for the first audio sample.
        sound.pump(&clip.source, &sink, at, job)?;
        job.set_progress(at as f64, total_hns as f64);
    }
    let Some(last) = last_hns else {
        return Err(ExportError::Failed(
            "There is no picture in this part".into(),
        ));
    };
    sound.finish(&clip.source, &sink, last + frame_hns, job)?;
    sink.finish()?;
    job.check_cancelled()
}

/// Brings decoded pictures into the shape of the export.
struct Canvas {
    gpu: Option<GpuScaler>,
    cpu: Nv12Scaler,
    /// The picture as tightly packed NV12, after `load`.
    picture: Vec<u8>,
    width: usize,
    height: usize,
}

impl Canvas {
    fn new(source: (u32, u32), frame: Frame, fps: u32, gpu: Option<&Gpu>) -> ExportResult<Self> {
        let crop = RECT {
            left: frame.crop_x as i32,
            top: 0,
            right: (frame.crop_x + frame.crop_w) as i32,
            bottom: source.1 as i32,
        };
        let size = (frame.width, frame.height);
        let gpu = gpu.map(|gpu| GpuScaler::new(gpu, source, crop, size, fps));
        let [src_w, src_h, crop_x, crop_w, width, height] = [
            source.0,
            source.1,
            frame.crop_x,
            frame.crop_w,
            size.0,
            size.1,
        ]
        .map(|v| v as usize);
        Ok(Self {
            gpu: gpu.transpose()?,
            cpu: Nv12Scaler::new(src_w, src_h, crop_x, crop_w, width, height),
            picture: Vec::new(),
            width,
            height,
        })
    }

    /// Writes a picture without looking at it. On the GPU it never leaves there.
    fn write(
        &mut self,
        clip: &mut ClipReader,
        sample: &IMFSample,
        sink: &Mp4Sink,
        time: i64,
        duration: i64,
        job: &ExportJob,
    ) -> ExportResult<()> {
        let video = sink.video.unwrap_or_default();
        let Some(gpu) = &self.gpu else {
            clip.with_nv12(sample, |src, stride, uv| self.cpu.scale(src, stride, uv))?;
            return sink.write(video, &self.cpu.out, time, duration);
        };
        let scaled = gpu.scale(sample, job)?;
        unsafe {
            scaled
                .SetSampleTime(time)
                .and_then(|()| scaled.SetSampleDuration(duration))
                .map_err(mf("frame time"))?;
        }
        sink.write_sample(video, &scaled)
    }

    /// Puts a picture into `self.picture`.
    fn load(
        &mut self,
        clip: &mut ClipReader,
        sample: &IMFSample,
        job: &ExportJob,
    ) -> ExportResult<()> {
        let Some(gpu) = &self.gpu else {
            clip.with_nv12(sample, |src, stride, uv| self.cpu.scale(src, stride, uv))?;
            self.picture.clone_from(&self.cpu.out);
            return Ok(());
        };
        let (width, height) = (self.width, self.height);
        let scaled = gpu.scale(sample, job)?;
        self.picture.clear();
        with_picture_bytes(&scaled, width, |src, stride| {
            let uv = uv_plane_offset(src.len(), stride, width, height)
                .ok_or_else(|| ExportError::Failed("unknown frame layout".into()))?;
            for (plane, rows) in [(&src[..uv], height), (&src[uv..], height / 2)] {
                for row in plane.chunks(stride).take(rows) {
                    self.picture.extend_from_slice(&row[..width]);
                }
            }
            Ok(())
        })?
    }
}

/// The mixed sound of an export.
struct Sound {
    mixer: AudioMixer,
    start_hns: i64,
    /// Where the picture stops, from the start of the part. The sound stops with it.
    stops: Vec<i64>,
}

impl Sound {
    fn new(streams: usize, start_hns: i64, stops: Vec<i64>) -> Self {
        Self {
            mixer: AudioMixer::new(streams),
            start_hns,
            stops,
        }
    }

    /// Adds sound from the source, with a gap for every stop.
    fn add(&mut self, stream: usize, time_hns: i64, pcm: &[u8]) {
        let frames_of = |hns: i64| hns * i64::from(AUDIO_RATE) / HNS_PER_SEC;
        let mut at = frames_of(time_hns - self.start_hns);
        let mut rest = pcm.as_chunks::<4>().0;
        let mut gap = 0;
        for &stop in &self.stops {
            let before = (frames_of(stop) - at).clamp(0, rest.len() as i64) as usize;
            let (head, tail) = rest.split_at(before);
            self.mixer.add(stream, at + gap, head);
            (at, rest) = (at + before as i64, tail);
            gap += frames_of(to_hns(FREEZE_SECS));
        }
        // After the last stop, but only what comes after it.
        self.mixer.add(stream, at + gap, rest);
    }

    /// Reads every track up to `until_hns` of the export and writes the finished part of the mix.
    fn pump(
        &mut self,
        source: &Source,
        sink: &Mp4Sink,
        until_hns: i64,
        job: &ExportJob,
    ) -> ExportResult<()> {
        let Some(out) = sink.audio else {
            return Ok(());
        };
        let until = until_hns / (HNS_PER_SEC / 1_000) * 48;
        for (i, &stream) in source.audio_streams.iter().enumerate() {
            while self.mixer.read_to[i] < until {
                job.check_cancelled()?;
                match source.read(stream)? {
                    Some((ts, sample)) => with_sample_bytes(&sample, |pcm| self.add(i, ts, pcm))?,
                    None => self.mixer.read_to[i] = i64::MAX,
                }
            }
        }
        self.mixer.fill_to(until);
        if let Some((frame, pcm)) = self.mixer.take_ready() {
            let hns = |frames: i64| frames * HNS_PER_SEC / i64::from(AUDIO_RATE);
            sink.write(out, &pcm, hns(frame), hns((pcm.len() / 4) as i64))?;
        }
        Ok(())
    }

    /// The sound ends where the picture does.
    fn finish(
        &mut self,
        source: &Source,
        sink: &Mp4Sink,
        end_hns: i64,
        job: &ExportJob,
    ) -> ExportResult<()> {
        self.mixer.end = Some(end_hns / (HNS_PER_SEC / 1_000) * 48);
        self.pump(source, sink, end_hns, job)
    }
}

/// Mixes the tracks of a file into one AAC track.
pub(crate) fn mix_sound(encode: &Encode, kbps: u32, job: &ExportJob) -> ExportResult<()> {
    let source = Source::open(encode.input, encode.tracks, None)?;
    let sink = Mp4Sink::create(encode.output, None, Some(kbps), None)?;
    let mut sound = Sound::new(source.audio_streams.len(), 0, Vec::new());
    let end = to_hns(encode.seconds);
    for until in (0..end).step_by(HNS_PER_SEC as usize) {
        sound.pump(&source, &sink, until, job)?;
        job.set_progress(until as f64, end as f64);
    }
    sound.finish(&source, &sink, end, job)?;
    sink.finish()
}

/// Loudness of one audio track, a value for every 100 ms.
pub(crate) fn sound_levels(
    input: &Path,
    track: usize,
    duration_ms: u64,
    job: &ExportJob,
) -> ExportResult<Vec<f32>> {
    let source = Source::open(input, &[track], None)?;
    let mut meter = LevelMeter::new(AUDIO_RATE / 10 * 2);
    let Some(&stream) = source.audio_streams.first() else {
        return Ok(Vec::new());
    };
    while let Some((ts, sample)) = source.read(stream)? {
        job.check_cancelled()?;
        job.set_progress(ts as f64 / 10_000.0, duration_ms as f64);
        with_sample_bytes(&sample, |pcm| meter.add(pcm))?;
    }
    Ok(meter.levels)
}

/// Makes a GIF and returns its size.
pub(crate) fn encode_gif(encode: &Encode, plan: GifPlan, job: &ExportJob) -> ExportResult<Gif> {
    // 12.5 fps: 80 ms, or 8 centiseconds, per frame.
    const STEP_HNS: i64 = 800_000;
    let mut clip = ClipReader::open(encode.input, encode.info.is_hdr, &[], None)?;
    let (width, height) = gif_size(clip.width as u32, clip.height as u32, plan.width);
    let (out_w, out_h) = (width as usize, height as usize);

    let io = |e: std::io::Error| ExportError::Failed(format!("write GIF: {e}"));
    let file = File::create(encode.output).map_err(io)?;
    let mut enc = GifEncoder::new(BufWriter::new(file), out_w as u16, out_h as u16).map_err(io)?;
    let mut scaler = Nv12Scaler::new(clip.width, clip.height, 0, clip.width, out_w, out_h);
    let mut rgb = vec![0u8; out_w * out_h * 3];

    let (start_hns, length_hns) = (to_hns(encode.start), to_hns(encode.seconds));
    // Every picture stays up until the next one, whatever the frame rate of the clip.
    let centis = |hns: i64| (hns + 50_000) / 100_000;
    let delay = |from: i64, to: i64| (centis(to) - centis(from)).clamp(2, 6_000) as u16;
    let mut next_ts = 0i64;
    // When the picture in `rgb` is shown.
    let mut shown_at: Option<i64> = None;
    while let Some((ts, sample)) = clip.source.read(VIDEO_STREAM)? {
        job.check_cancelled()?;
        let ts = ts - start_hns;
        if ts >= length_hns {
            break;
        }
        // Time stamps are rounded, so the first picture may seem a little early.
        if ts < next_ts.max(0) - 10_000 {
            continue;
        }
        next_ts = next_ts.max(ts - STEP_HNS / 2) + STEP_HNS;
        // The first picture may come a moment late. It is shown from the start.
        let at = if shown_at.is_some() { ts } else { 0 };
        if let Some(last) = shown_at.replace(at) {
            enc.write_rgb_frame(&rgb, delay(last, ts)).map_err(io)?;
            // The rest is like the first seconds, so there is no need to wait for all of it.
            let whole = (enc.bytes as f64 * length_hns as f64 / ts.max(1) as f64) as u64;
            if ts > 2 * 10_000_000 && whole / 6 > plan.max_bytes / 5 {
                return Ok(Gif {
                    width,
                    height,
                    bytes: whole,
                });
            }
        }
        clip.with_nv12(&sample, |src, stride, uv| scaler.scale(src, stride, uv))?;
        nv12_to_rgb24(&scaler.out, out_w, out_h, &mut rgb);
        job.set_progress(ts as f64, length_hns as f64);
    }
    let Some(last) = shown_at else {
        return Err(ExportError::Failed(
            "There is no picture in this part".into(),
        ));
    };
    let end = length_hns.max(last + STEP_HNS);
    enc.write_rgb_frame(&rgb, delay(last, end)).map_err(io)?;
    let bytes = enc.bytes + 1;
    enc.finish().map_err(io)?;
    Ok(Gif {
        width,
        height,
        bytes,
    })
}

/// For one output axis: which source pixels feed each output pixel, and how much.
struct AxisFilter {
    first: Vec<usize>,
    taps: usize,
    /// `taps` weights per output pixel. They add up to 256.
    weights: Vec<u16>,
}

impl AxisFilter {
    /// Triangle filter: bilinear when enlarging, area average when shrinking.
    fn new(offset: usize, src_len: usize, dst_len: usize) -> Self {
        if src_len == dst_len {
            return Self {
                first: (offset..offset + src_len).collect(),
                taps: 1,
                weights: vec![256; dst_len],
            };
        }
        let scale = src_len as f64 / dst_len as f64;
        let radius = scale.max(1.0);
        let taps = ((radius.ceil() as usize) * 2).min(src_len);
        let mut first = Vec::with_capacity(dst_len);
        let mut weights = Vec::with_capacity(dst_len * taps);
        for d in 0..dst_len {
            let center = (d as f64 + 0.5) * scale - 0.5;
            let lo = (center - radius).ceil() as i64;
            let start = lo.clamp(0, (src_len - taps) as i64);
            let mut w = vec![0f64; taps];
            for i in lo..=(center + radius).floor() as i64 {
                // Pixels past the edge repeat the edge pixel.
                let slot = (i.clamp(0, src_len as i64 - 1) - start).clamp(0, taps as i64 - 1);
                w[slot as usize] += (1.0 - (i as f64 - center).abs() / radius).max(0.0);
            }
            let sum: f64 = w.iter().sum();
            let mut fixed: Vec<u16> = w.iter().map(|v| (v / sum * 256.0).round() as u16).collect();
            // Rounding must not change the brightness, so the largest weight takes the rest.
            let total: i32 = fixed.iter().map(|&v| i32::from(v)).sum();
            if let Some(max) = fixed.iter_mut().max() {
                *max = (i32::from(*max) + 256 - total) as u16;
            }
            first.push(offset + start as usize);
            weights.extend(fixed);
        }
        Self {
            first,
            taps,
            weights,
        }
    }
}

/// Crops and scales NV12 frames of one fixed size.
struct Nv12Scaler {
    y: (AxisFilter, AxisFilter),
    uv: (AxisFilter, AxisFilter),
    out_w: usize,
    out_h: usize,
    /// Tightly packed output frame.
    out: Vec<u8>,
}

impl Nv12Scaler {
    fn new(
        src_w: usize,
        src_h: usize,
        crop_x: usize,
        crop_w: usize,
        out_w: usize,
        out_h: usize,
    ) -> Self {
        debug_assert!(crop_x + crop_w <= src_w);
        Self {
            y: (
                AxisFilter::new(crop_x, crop_w, out_w),
                AxisFilter::new(0, src_h, out_h),
            ),
            uv: (
                AxisFilter::new(crop_x / 2, crop_w / 2, out_w / 2),
                AxisFilter::new(0, src_h / 2, out_h / 2),
            ),
            out_w,
            out_h,
            out: vec![0; out_w * out_h * 3 / 2],
        }
    }

    fn scale(&mut self, src: &[u8], stride: usize, uv_offset: usize) {
        let (dst_y, dst_uv) = self.out.split_at_mut(self.out_w * self.out_h);
        scale_plane::<1>(src, stride, &self.y, dst_y);
        scale_plane::<2>(&src[uv_offset..], stride, &self.uv, dst_uv);
    }
}

/// Scales one plane with `CH` interleaved channels, in four bands on four threads.
fn scale_plane<const CH: usize>(
    src: &[u8],
    stride: usize,
    filters: &(AxisFilter, AxisFilter),
    dst: &mut [u8],
) {
    let row_len = filters.0.first.len() * CH;
    let rows = (dst.len() / row_len).div_ceil(4).max(1);
    std::thread::scope(|scope| {
        for (band, out) in dst.chunks_mut(rows * row_len).enumerate() {
            scope.spawn(move || scale_rows::<CH>(src, stride, filters, band * rows, out));
        }
    });
}

/// Scales the output rows from `first_row` on: columns first, then rows.
fn scale_rows<const CH: usize>(
    src: &[u8],
    stride: usize,
    (fx, fy): &(AxisFilter, AxisFilter),
    first_row: usize,
    dst: &mut [u8],
) {
    let from = fx.first.first().map_or(0, |f| f * CH);
    let to = fx.first.last().map_or(0, |f| (f + fx.taps) * CH);
    // Weights add up to 256, so the sum of 8-bit samples always fits.
    let mut acc = vec![0u16; to - from];
    for (y, out) in (first_row..).zip(dst.chunks_exact_mut(fx.first.len() * CH)) {
        acc.fill(0);
        for t in 0..fy.taps {
            let w = fy.weights[y * fy.taps + t];
            if w == 0 {
                continue;
            }
            let row = &src[(fy.first[y] + t) * stride..][from..to];
            for (a, &s) in acc.iter_mut().zip(row) {
                *a += w * u16::from(s);
            }
        }
        for ((px, &first), weights) in out
            .as_chunks_mut::<CH>()
            .0
            .iter_mut()
            .zip(&fx.first)
            .zip(fx.weights.chunks_exact(fx.taps))
        {
            let mut sum = [1u32 << 15; CH];
            let taps = acc[first * CH - from..].as_chunks::<CH>().0;
            for (&w, tap) in weights.iter().zip(taps) {
                for c in 0..CH {
                    sum[c] += u32::from(w) * u32::from(tap[c]);
                }
            }
            for c in 0..CH {
                px[c] = (sum[c] >> 16) as u8;
            }
        }
    }
}

/// Converts tightly packed NV12 (BT.709 studio range) to RGB24.
fn nv12_to_rgb24(src: &[u8], w: usize, h: usize, rgb: &mut [u8]) {
    let (luma, chroma) = src.split_at(w * h);
    for (y, row) in rgb.chunks_exact_mut(w * 3).enumerate() {
        for (x, px) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let c = 298 * (i32::from(luma[y * w + x]) - 16).max(0);
            let uv = (y / 2) * w + (x & !1);
            let d = i32::from(chroma[uv]) - 128;
            let e = i32::from(chroma[uv + 1]) - 128;
            px[0] = ((c + 459 * e + 128) >> 8).clamp(0, 255) as u8;
            px[1] = ((c - 55 * d - 136 * e + 128) >> 8).clamp(0, 255) as u8;
            px[2] = ((c + 541 * d + 128) >> 8).clamp(0, 255) as u8;
        }
    }
}

/// Turns 10-bit HDR10 frames (PQ, BT.2020) into SDR BT.709 with the same ACES curve that live
/// recording uses.
struct HdrToSdr {
    /// PQ code value to light, where 1.0 is SDR white (203 nits).
    pq_to_linear: Vec<f32>,
    /// Light after tone mapping (0..1) to a gamma-coded value (0..1).
    to_srgb: Vec<f32>,
    out: Vec<u8>,
}

impl HdrToSdr {
    fn new() -> Self {
        let pq = |i: i32| {
            let p = (f64::from(i) / 1023.0).powf(1.0 / 78.84375);
            let y =
                ((p - 0.8359375).max(0.0) / (18.8515625 - 18.6875 * p)).powf(1.0 / 0.1593017578125);
            (y * 10_000.0 / 203.0) as f32
        };
        let srgb = |i: i32| {
            let c = f64::from(i) / 4095.0;
            (if c <= 0.0031308 {
                c * 12.92
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            }) as f32
        };
        Self {
            pq_to_linear: (0..1024).map(pq).collect(),
            to_srgb: (0..4096).map(srgb).collect(),
            out: Vec::new(),
        }
    }

    /// Converts one P010 frame into tightly packed 8-bit NV12.
    fn convert(&mut self, src: &[u8], w: usize, h: usize, stride: usize, uv: usize) -> &[u8] {
        self.out.resize(w * h * 3 / 2, 128);
        let (pq_to_linear, to_srgb) = (&self.pq_to_linear, &self.to_srgb);
        let (luma, chroma) = self.out.split_at_mut(w * h);
        // Four bands of whole 2x2 blocks, one thread each. A single core is too slow for 1080p60.
        let blocks = (h / 2).div_ceil(4).max(1);
        std::thread::scope(|scope| {
            for (band, (luma, chroma)) in luma
                .chunks_mut(blocks * 2 * w)
                .zip(chroma.chunks_mut(blocks * w))
                .enumerate()
            {
                scope.spawn(move || {
                    let sample =
                        |at: usize| f32::from(u16::from_le_bytes([src[at], src[at + 1]]) >> 6);
                    for (row, chroma_row) in chroma.chunks_exact_mut(w).enumerate() {
                        let block_y = band * blocks + row;
                        for x in (0..w & !1).step_by(2) {
                            let uv_at = uv + block_y * stride + x * 2;
                            let cb = (sample(uv_at) - 512.0) / 896.0;
                            let cr = (sample(uv_at + 2) - 512.0) / 896.0;
                            let (mut sum_cb, mut sum_cr) = (0.0f32, 0.0f32);
                            for (dy, dx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                                let at = (block_y * 2 + dy) * stride + (x + dx) * 2;
                                let y = (sample(at) - 64.0) / 876.0;
                                let lin =
                                    |v: f32| pq_to_linear[(v * 1023.0).clamp(0.0, 1023.0) as usize];
                                let r = lin(y + 1.4746 * cr);
                                let g = lin(y - 0.16455 * cb - 0.57135 * cr);
                                let b = lin(y + 1.8814 * cb);
                                let map = |v: f32| {
                                    let v = v.max(0.0);
                                    let t =
                                        (v * (2.51 * v + 0.03)) / (v * (2.43 * v + 0.59) + 0.14);
                                    to_srgb[(t.clamp(0.0, 1.0) * 4095.0) as usize]
                                };
                                // BT.2020 to BT.709 primaries, then the tone curve.
                                let r7 = map(1.6605 * r - 0.5876 * g - 0.0728 * b);
                                let g7 = map(-0.1246 * r + 1.1329 * g - 0.0083 * b);
                                let b7 = map(-0.0182 * r - 0.1006 * g + 1.1187 * b);
                                let y7 = 0.2126 * r7 + 0.7152 * g7 + 0.0722 * b7;
                                luma[(row * 2 + dy) * w + x + dx] = (16.5 + 219.0 * y7) as u8;
                                sum_cb += (b7 - y7) / 1.8556;
                                sum_cr += (r7 - y7) / 1.5748;
                            }
                            chroma_row[x] = (128.5 + 224.0 * sum_cb / 4.0) as u8;
                            chroma_row[x + 1] = (128.5 + 224.0 * sum_cr / 4.0) as u8;
                        }
                    }
                });
            }
        });
        &self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trim::probe_mp4;

    const RED: [u8; 3] = [63, 102, 240];
    const BLUE: [u8; 3] = [32, 240, 118];

    /// 30 pictures, red on the left half and blue on the right half, with a quiet tone.
    fn write_clip(path: &Path, w: usize, h: usize, frame_hns: i64) {
        ensure_mf_started().expect("MF");
        let format = VideoFormat {
            width: w as u32,
            height: h as u32,
            fps: 30,
            kbps: 4_000,
        };
        let sink = Mp4Sink::create(path, Some(&format), Some(128), None).expect("sink");
        let mut frame = Vec::new();
        for y in 0..h * 3 / 2 {
            for x in 0..w {
                let color = if x < w / 2 { RED } else { BLUE };
                frame.push(if y < h { color[0] } else { color[1 + (x & 1)] });
            }
        }
        let sound = (frame_hns * i64::from(AUDIO_RATE) + HNS_PER_SEC / 2) / HNS_PER_SEC;
        for i in 0..30i64 {
            let video = sink.video.expect("video");
            sink.write(video, &frame, i * frame_hns, frame_hns)
                .expect("video");
            let tone: Vec<u8> = (0..sound)
                .flat_map(|n| {
                    let t = (i * sound + n) as f32 / AUDIO_RATE as f32;
                    let s = ((t * 440.0 * std::f32::consts::TAU).sin() * 8_000.0) as i16;
                    [s.to_le_bytes(), s.to_le_bytes()].concat()
                })
                .collect();
            sink.write(sink.audio.expect("audio"), &tone, i * frame_hns, frame_hns)
                .expect("audio");
        }
        sink.finish().expect("finish");
    }

    fn encode<'a>(input: &'a Path, output: &'a Path, info: &'a crate::ClipInfo) -> Encode<'a> {
        Encode {
            input,
            output,
            info,
            start: 0.0,
            seconds: info.duration_ms as f64 / 1_000.0,
            tracks: &[0],
            vertical: false,
            stamp: None,
            freezes: &[],
        }
    }

    #[test]
    fn export_keeps_colors_when_the_decoder_pads_the_frame() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (src, dst) = (dir.path().join("in.mp4"), dir.path().join("out.mp4"));
        // Neither side is a multiple of 16, so the decoder adds padding on both.
        write_clip(&src, 854, 360, 333_333);
        let info = probe_mp4(&src).expect("probe");
        assert_eq!((info.width, info.height), (854, 360));
        let plan = SizePlan {
            video_kbps: 1_500,
            audio_kbps: 96,
            height: 240,
            fps: 60,
        };
        for gpu in [None, Gpu::new().ok()] {
            let job = ExportJob::default();
            let done = encode_pass(&encode(&src, &dst, &info), &plan, &job, gpu.as_ref());
            // CI machines have a display adapter that can do nothing with video.
            if gpu.is_some() && std::env::var_os("CI").is_some() && done.is_err() {
                continue;
            }
            done.expect("transcode");
            assert!(job.percent() > 90);
            check_exported_clip(&dst);
        }

        let job = ExportJob::default();
        job.cancel();
        assert!(matches!(
            encode_video(&encode(&src, &dst, &info), &plan, &job),
            Err(ExportError::Cancelled)
        ));
    }

    #[test]
    fn a_gif_runs_as_long_as_its_clip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (src, dst) = (dir.path().join("in.mp4"), dir.path().join("out.gif"));
        for frame_hns in [333_333i64, 2_000_000] {
            write_clip(&src, 320, 180, frame_hns);
            let info = probe_mp4(&src).expect("probe");
            let mut part = encode(&src, &dst, &info);
            part.seconds = frame_hns as f64 * 30.0 / HNS_PER_SEC as f64;
            let plan = GifPlan {
                width: 480,
                max_bytes: u64::MAX,
            };
            let made = encode_gif(&part, plan, &ExportJob::default()).expect("gif");
            assert_eq!((made.width, made.height), (320, 180));
            let gif = std::fs::read(&dst).expect("read");
            let shown_cs: u32 = gif
                .windows(13)
                .filter(|w| w[..4] == [0x21, 0xF9, 4, 5] && w[6..] == [255, 0, 0x2C, 0, 0, 0, 0])
                .map(|w| u32::from(u16::from_le_bytes([w[4], w[5]])))
                .sum();
            let want = (part.seconds * 100.0).round() as u32;
            assert!(shown_cs.abs_diff(want) <= 8, "{shown_cs} instead of {want}");
        }
    }

    /// 12 seconds that get brighter every second, with a tone on two tracks.
    fn write_steps(dir: &Path) -> std::path::PathBuf {
        let (plain, path) = (dir.join("plain.mp4"), dir.join("steps.mp4"));
        ensure_mf_started().expect("MF");
        let format = VideoFormat {
            width: 640,
            height: 360,
            fps: 60,
            kbps: 3_000,
        };
        let sink = Mp4Sink::create(&plain, Some(&format), Some(128), None).expect("sink");
        let (video, audio) = (sink.video.expect("video"), sink.audio.expect("audio"));
        for i in 0..720i64 {
            let mut picture = vec![(40 + i / 60 * 12) as u8; 640 * 360];
            picture.resize(640 * 540, 128);
            // Something that needs data, in the lower half.
            let mut noise = i as u32 + 1;
            for px in &mut picture[640 * 200..640 * 360] {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *px = 100 + (noise >> 27) as u8;
            }
            let (at, len) = (i * 166_667, 166_667);
            sink.write(video, &picture, at, len).expect("picture");
            let tone: Vec<u8> = (i * 800..(i + 1) * 800)
                .flat_map(|n| {
                    let t = n as f32 / AUDIO_RATE as f32;
                    let s = ((t * 330.0 * std::f32::consts::TAU).sin() * 6_000.0) as i16;
                    [s.to_le_bytes(), s.to_le_bytes()].concat()
                })
                .collect();
            sink.write(audio, &tone, at, len).expect("sound");
        }
        sink.finish().expect("finish");

        // The same sound as a second track.
        let source = crate::trim::SourceClip::open(&plain).expect("plain");
        let plan = crate::trim::CopyPlan {
            sound: crate::trim::Sound::Tracks(&[0, 0]),
            ..Default::default()
        };
        source
            .copy(&path, plan, &ExportJob::default())
            .expect("steps");
        path
    }

    /// A PNG without compression, with a rectangle of one colour on nothing.
    fn png(w: u32, h: u32, color: [u8; 4], area: std::ops::Range<u32>) -> Vec<u8> {
        let crc = |data: &[u8]| {
            !data.iter().fold(u32::MAX, |crc, &byte| {
                (0..8).fold(crc ^ u32::from(byte), |c, _| {
                    c >> 1 ^ if c & 1 == 1 { 0xEDB8_8320 } else { 0 }
                })
            })
        };
        let mut raw = Vec::new();
        for y in 0..h {
            raw.push(0);
            for x in 0..w {
                let inside = area.contains(&x) && y < h / 4;
                raw.extend(if inside { color } else { [0; 4] });
            }
        }
        let mut zlib = vec![0x78, 0x01];
        for (i, block) in raw.chunks(65_535).enumerate() {
            zlib.push(u8::from((i + 1) * 65_535 >= raw.len()));
            zlib.extend((block.len() as u16).to_le_bytes());
            zlib.extend((!(block.len() as u16)).to_le_bytes());
            zlib.extend(block);
        }
        let (a, b) = raw.iter().fold((1u32, 0u32), |(a, b), &v| {
            let a = (a + u32::from(v)) % 65_521;
            (a, (b + a) % 65_521)
        });
        zlib.extend((b << 16 | a).to_be_bytes());
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let head = [&w.to_be_bytes()[..], &h.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
        for (name, data) in [(b"IHDR", head), (b"IDAT", zlib), (b"IEND", Vec::new())] {
            out.extend((data.len() as u32).to_be_bytes());
            let body = [&name[..], &data].concat();
            out.extend(&body);
            out.extend(crc(&body).to_be_bytes());
        }
        out
    }

    /// Brightness of two spots in every picture: top left and top right.
    fn brightness(path: &Path) -> Vec<(f64, u8, u8)> {
        let mut clip = ClipReader::open(path, false, &[], None).expect("open");
        let (w, h) = (clip.width, clip.height);
        let mut seen = Vec::new();
        while let Some((ts, sample)) = clip.source.read(VIDEO_STREAM).expect("read") {
            let spots = clip.with_nv12(&sample, |px, stride, _| {
                let row = h / 8 * stride;
                (px[row + w / 8], px[row + w * 7 / 8])
            });
            let (left, right) = spots.expect("picture");
            seen.push((ts as f64 / 1e7, left, right));
        }
        seen
    }

    /// From 3.5 s to 9.5 s, with a stop at 6.2 s, a drawing on the left and a stamp on the right.
    fn check_drawings(path: &Path, fps: usize) {
        let info = probe_mp4(path).expect("probe");
        assert!((8_950..=9_080).contains(&info.duration_ms), "{info:?}");
        let seen = brightness(path);
        assert!(seen.len().abs_diff(9 * fps) <= 2, "{} pictures", seen.len());
        for &(t, left, right) in &seen {
            assert!(right.abs_diff(235) <= 4, "stamp at {t}: {right}");
            let stopped = (2.7..5.7).contains(&t);
            let source = 3.5 + if t < 2.7 { t } else { (t - 3.0).max(2.7) };
            // Not right on a change.
            let edge = |at: f64, of: f64| (at - of).abs() < 0.06;
            if edge(t, 2.7) || edge(t, 5.7) || edge(source, source.round()) {
                continue;
            }
            let want = if stopped { 16 } else { 40 + source as u8 * 12 };
            assert!(left.abs_diff(want) <= 5, "at {t}: {left} instead of {want}");
        }
        let job = ExportJob::default();
        let levels = sound_levels(path, 0, info.duration_ms, &job).expect("sound");
        assert!((88..=92).contains(&levels.len()), "{}", levels.len());
        for (i, level) in levels.iter().enumerate() {
            // AAC smears a change over some milliseconds.
            match i {
                0 | 25..=28 | 55..=58 | 88.. => {}
                29..=54 => assert!(*level < 0.01, "stop at {i}: {level}"),
                _ => assert!((0.2..0.32).contains(level), "tone at {i}: {level}"),
            }
        }
    }

    #[test]
    fn drawings_stop_the_picture_and_the_sound() {
        let dir = tempfile::tempdir().expect("tempdir");
        let steps = write_steps(dir.path());
        let info = probe_mp4(&steps).expect("probe");
        assert_eq!(info.audio_track_names.len(), 2);
        let stamp = png(640, 360, [255; 4], 480..640);
        let black = png(640, 360, [0, 0, 0, 255], 0..160);
        let output = dir.path().join("out.mp4");
        let part = Encode {
            start: 3.5,
            seconds: 6.0,
            // Twice the same tone is twice as loud.
            tracks: &[0, 1],
            stamp: Some(&stamp),
            freezes: &[(2.7, &black)],
            ..encode(&steps, &output, &info)
        };
        let plan = crate::plan_size(9.0, 10.0, 360).expect("plan");
        let job = ExportJob::default();
        for gpu in [None, Gpu::new().ok()] {
            let done = encode_pass(&part, &plan, &job, gpu.as_ref());
            if gpu.is_some() && std::env::var_os("CI").is_some() && done.is_err() {
                continue;
            }
            done.expect("encode");
            check_drawings(&output, 60);
        }
        // Linux and macOS leave this to FFmpeg, and the result has to be the same.
        let installed = std::process::Command::new("ffmpeg")
            .arg("-version")
            .output();
        if installed.is_ok() {
            crate::ffmpeg::encode_video(&part, &plan, &job).expect("ffmpeg");
            check_drawings(&output, 60);
            let plan = GifPlan {
                width: 480,
                max_bytes: u64::MAX,
            };
            let gif = crate::ffmpeg::encode_gif(&part, plan, &job).expect("gif");
            assert_eq!((gif.width, gif.height), (480, 270));
            crate::ffmpeg::mix_sound(&part, 160, &job).expect("mix");
            let native = sound_levels(&output, 0, 1, &job).expect("levels");
            let other = crate::ffmpeg::sound_levels(&output, 0, 1, &job).expect("levels");
            assert!(native.len().abs_diff(other.len()) <= 1);
            assert!((native[20] - other[20]).abs() < 0.02);
        }
    }

    #[test]
    fn sessions_of_version_4_can_be_measured_and_shared_whole() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("old.mp4");
        write_clip(&path, 640, 360, 1_000_000);
        // Version 4 wrote no decoder setup for the sound. Its tag is the 5 in front of 48 kHz stereo.
        let mut bytes = std::fs::read(&path).expect("read");
        let setup = (0..bytes.len()).filter(|&i| {
            let after = &bytes[i + 1..bytes.len().min(i + 9)];
            bytes[i] == 5 && after.windows(2).take(5).any(|w| w == [0x11, 0x90])
        });
        let esds = bytes.windows(4).position(|w| w == b"esds").expect("esds");
        let at = setup.filter(|&i| i > esds).min().expect("setup");
        // The part around it ends before it, too: 13 bytes, and in front of them that number.
        (bytes[at], bytes[at - 14]) = (6, 13);
        std::fs::write(&path, bytes).expect("write");
        let job = ExportJob::default();
        assert!(
            sound_levels(&path, 0, 1, &job).is_err(),
            "Windows can read it"
        );

        let peaks = crate::measure_peaks(&path, &job).expect("measured");
        assert!(peaks.is_some_and(|p| p.bars.len() > 5));
        let req = crate::ShareRequest {
            input: path,
            out_dir: dir.path().join("Shared"),
            end: 3.0,
            limit_mb: 10.0,
            tracks: vec![0],
            format: crate::ShareFormat::Vertical,
            ..Default::default()
        };
        let made = crate::share(&req, &job).expect("shared");
        let levels = sound_levels(&made.path, 0, 1, &job).expect("sound");
        assert!((0.1..0.32).contains(&levels[10]), "{}", levels[10]);
    }

    #[test]
    fn shared_clips_are_cut_or_encoded_and_stay_below_the_limit() {
        let dir = tempfile::tempdir().expect("tempdir");
        let steps = write_steps(dir.path());
        let out_dir = dir.path().join("Shared");
        let job = ExportJob::default();
        let mut req = crate::ShareRequest {
            input: steps,
            out_dir: out_dir.clone(),
            start: 3.0,
            end: 11.0,
            limit_mb: 10.0,
            tracks: vec![1, 0, 7],
            label: "Regear QubitMan".into(),
            ..Default::default()
        };
        let made = crate::share(&req, &job).expect("cut");
        assert_eq!(
            made.path.file_name().and_then(|n| n.to_str()),
            Some("Regear_QubitMan_00m03-00m11.mp4")
        );
        // Small enough already, so the pictures are the ones of the recording.
        assert_eq!((made.width, made.height, made.fps), (640, 360, 60));
        let info = probe_mp4(&made.path).expect("probe");
        assert_eq!(info.audio_track_names, ["Mix"]);
        assert!((8_000..13_000).contains(&info.duration_ms), "{info:?}");
        let levels = sound_levels(&made.path, 0, 1, &job).expect("sound");
        assert!((0.2..0.32).contains(&levels[20]), "{}", levels[20]);

        // The same name again replaces the file.
        req.limit_mb = 0.6;
        let made = crate::share(&req, &job).expect("small");
        assert!(made.bytes <= (0.6 * 1_048_576.0) as u64, "{made:?}");
        assert!(made.fps <= 30, "{made:?}");
        let bytes = std::fs::read(&made.path).expect("read");
        let file = zergvod_core::inspect_mp4(&bytes).expect("inspect");
        assert!(file.fast_start);

        req.limit_mb = 50.0;
        req.format = crate::ShareFormat::Vertical;
        let made = crate::share(&req, &job).expect("vertical");
        assert_eq!((made.width, made.height), (1_080, 1_920));
        req.format = crate::ShareFormat::Gif;
        req.end = 5.0;
        let made = crate::share(&req, &job).expect("gif");
        assert_eq!((made.width, made.height), (480, 270));

        req.end = 3.5;
        let error = crate::share(&req, &job).expect_err("too short");
        assert_eq!(error.to_string(), "Pick at least one second.");
        // Nothing but the results is left.
        let mut names: Vec<_> = std::fs::read_dir(&out_dir)
            .expect("list")
            .map(|e| e.expect("entry").file_name().into_string().expect("name"))
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "Regear_QubitMan_00m03-00m05.gif",
                "Regear_QubitMan_00m03-00m11.mp4",
                "Regear_QubitMan_00m03-00m11_9x16.mp4"
            ]
        );
    }

    fn check_exported_clip(dst: &Path) {
        let out = probe_mp4(dst).expect("probe out");
        assert_eq!(out.height, 240);
        assert_eq!(out.audio_track_names.len(), 1);
        assert!((950..=1_100).contains(&out.duration_ms), "{out:?}");

        let mut clip = ClipReader::open(dst, false, &[], None).expect("open");
        let (w, h) = (clip.width, clip.height);
        let mut frames = 0;
        while let Some((_, sample)) = clip.source.read(VIDEO_STREAM).expect("read") {
            frames += 1;
            clip.with_nv12(&sample, |px, stride, uv| {
                for y in [8, h / 2, h - 8] {
                    for (x, want) in [(w / 4, RED), (w * 3 / 4, BLUE)] {
                        let at = uv + y / 2 * stride + (x & !1);
                        for (got, want) in [px[y * stride + x], px[at], px[at + 1]].iter().zip(want)
                        {
                            assert!(got.abs_diff(want) <= 6, "at {x},{y}: {got} != {want}");
                        }
                    }
                }
            })
            .expect("frame");
        }
        assert_eq!(frames, 30);
    }

    #[test]
    fn the_uv_plane_is_found_for_every_padding() {
        let layout = |w: usize, h: usize, stride: usize, rows: usize| {
            uv_plane_offset(stride * rows * 3 / 2, stride, w, h) == Some(stride * rows)
        };
        assert!(layout(1920, 1080, 1920, 1080));
        assert!(layout(1920, 1080, 1920, 1088));
        assert!(layout(1920, 1080, 1920, 1152));
        assert!(layout(1920 * 2, 1080, 1920 * 2, 1152), "10-bit 1080p");
        assert!(layout(3840 * 2, 2160, 8192, 2176), "10-bit 4K");
        assert!(!layout(1920, 1080, 1920, 1000), "too small");
        assert_eq!(uv_plane_offset(100, 0, 10, 10), None);
    }

    #[test]
    fn mixer_adds_tracks_by_time_and_clips_instead_of_wrapping() {
        let pcm = |v: i16, frames: usize| v.to_le_bytes().repeat(frames * 2);
        let frames = |v: i16, n: usize| {
            vec![
                [v.to_le_bytes(), v.to_le_bytes()]
                    .concat()
                    .try_into()
                    .expect("4 bytes");
                n
            ]
        };
        let mut mixer = AudioMixer::new(2);
        mixer.add(0, 0, &frames(30_000, 480));
        assert!(mixer.take_ready().is_none(), "track 2 has not arrived yet");
        // The second track starts 5 ms later.
        mixer.add(1, 240, &frames(10_000, 480));
        let (at, out) = mixer.take_ready().expect("mix");
        let sample = |frame: usize| i16::from_le_bytes([out[frame * 4], out[frame * 4 + 1]]);
        assert_eq!((at, out.len()), (0, 480 * 4));
        assert_eq!((sample(0), sample(300)), (30_000, i16::MAX));
        // Once the first track ends, the rest of the second one still comes out.
        mixer.read_to[0] = i64::MAX;
        let (at, out) = mixer.take_ready().expect("tail");
        assert_eq!((at, out.len()), (480, 240 * 4));
        // The video is longer than both.
        mixer.read_to[1] = i64::MAX;
        mixer.fill_to(1_000);
        assert_eq!(mixer.take_ready(), Some((720, pcm(0, 280))));

        // Sound from before the start, and sound that comes twice, is not added on top.
        let mut mixer = AudioMixer::new(1);
        mixer.add(0, -480, &frames(9, 480));
        mixer.add(0, -240, &frames(100, 480));
        mixer.add(0, 0, &frames(100, 480));
        let (at, out) = mixer.take_ready().expect("mix");
        assert_eq!((at, out), (0, pcm(100, 480)));
    }

    #[test]
    fn scaler_keeps_flat_brightness_at_every_ratio() {
        for (src, dst) in [(1920, 1280), (640, 1080), (100, 100), (7, 64)] {
            let f = AxisFilter::new(0, src, dst);
            assert!(f.first.iter().all(|&s| s + f.taps <= src));
            assert!(f
                .weights
                .chunks(f.taps)
                .all(|w| w.iter().map(|&v| u32::from(v)).sum::<u32>() == 256));
        }
    }

    #[test]
    fn hdr_white_and_black_map_to_sdr_levels() {
        // PQ codes for 0, 203 (SDR white) and 1000 nits, on a 2x2 gray frame.
        let mut hdr = HdrToSdr::new();
        let mut luma = |nits_code: f64| {
            let y = ((64.0 + 876.0 * nits_code) as u16) << 6;
            let gray = 512u16 << 6;
            let p010: Vec<u8> = [y, y, y, y, gray, gray]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            let out = hdr.convert(&p010, 2, 2, 4, 8).to_vec();
            assert!(out[4].abs_diff(128) <= 1 && out[5].abs_diff(128) <= 1);
            out[0]
        };
        let (black, white, bright) = (luma(0.0), luma(0.5807), luma(0.7518));
        assert!(black <= 17, "{black}");
        assert!((205..=220).contains(&white), "{white}");
        assert!(bright > white && bright <= 235, "{bright}");
    }
}
