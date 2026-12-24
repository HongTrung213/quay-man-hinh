//! Nén video bằng chip mã hóa của GPU và ghi MP4, tất cả qua Media Foundation có sẵn trong Windows.

use crate::timeline::RATE;
use windows::core::{Interface, Result, GUID, HSTRING};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Media::MediaFoundation::*;

/// Đủ cho bộ mã hóa giữ vài khung mà không ngốn VRAM (mỗi khung NV12 1080p khoảng 3 MB).
const MAX_FRAMES_IN_FLIGHT: u32 = 8;
pub const TICKS: i64 = 10_000_000;
/// Clip chỉ cắt được ở khung khóa.
pub const KEYFRAME_SECONDS: u32 = 2;

#[derive(Clone)]
pub struct Options {
    pub size: (u32, u32),
    pub fps: u32,
    pub bitrate: u32,
    pub hevc: bool,
}

pub struct Encoder {
    writer: IMFSinkWriter,
    pool: IMFVideoSampleAllocatorEx,
    video: u32,
    audio: u32,
    /// Vị trí tiếng trong file này; âm nghĩa là phần đầu thuộc về file trước.
    pub audio_frames: i64,
    _manager: IMFDXGIDeviceManager,
}

fn pair(a: u32, b: u32) -> u64 {
    (a as u64) << 32 | b as u64
}

fn video_type(o: &Options, format: &GUID) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, format)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pair(o.size.0, o.size.1))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pair(o.fps, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(t)
    }
}

fn audio_type(format: &GUID, bytes_per_second: u32, align: u32) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, format)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_second)?;
        t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, align)?;
        Ok(t)
    }
}

pub fn attributes() -> Result<IMFAttributes> {
    let mut a = None;
    unsafe { MFCreateAttributes(&mut a, 8)? };
    a.ok_or_else(|| E_FAIL.into())
}

impl Encoder {
    pub fn new(device: &ID3D11Device, path: &str, o: &Options) -> Result<Self> {
        unsafe {
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(device, token)?;

            let a = attributes()?;
            a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            a.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &manager)?;
            a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path), None, &a)?;

            let encoded = video_type(o, if o.hevc { &MFVideoFormat_HEVC } else { &MFVideoFormat_H264 })?;
            encoded.SetUINT32(&MF_MT_AVG_BITRATE, o.bitrate * 1_000_000)?;
            encoded.SetUINT32(&MF_MT_VIDEO_PROFILE, if o.hevc { eAVEncH265VProfile_Main_420_8.0 } else { eAVEncH264VProfile_High.0 } as u32)?;
            let video = writer.AddStream(&encoded)?;
            let raw = video_type(o, &MFVideoFormat_NV12)?;
            // Không B-frame, không nhìn trước: mỗi thứ đó đều giữ thêm khung hình trong VRAM.
            let tune = attributes()?;
            tune.SetUINT32(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32)?;
            tune.SetUINT32(&CODECAPI_AVEncCommonMeanBitRate, o.bitrate * 1_000_000)?;
            tune.SetUINT32(&CODECAPI_AVEncCommonMaxBitRate, o.bitrate * 1_500_000)?;
            tune.SetUINT32(&CODECAPI_AVEncMPVGOPSize, o.fps * KEYFRAME_SECONDS)?;
            tune.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?;
            if writer.SetInputMediaType(video, &raw, &tune).is_err() {
                writer.SetInputMediaType(video, &raw, None)?;
            }

            let audio = writer.AddStream(&audio_type(&MFAudioFormat_AAC, 24_000, 1)?)?;
            writer.SetInputMediaType(audio, &audio_type(&MFAudioFormat_PCM, RATE as u32 * 4, 4)?, None)?;

            let mut ptr = std::ptr::null_mut();
            MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut ptr)?;
            let pool = IMFVideoSampleAllocatorEx::from_raw(ptr);
            pool.SetDirectXManager(&manager)?;
            let a = attributes()?;
            a.SetUINT32(&MF_SA_D3D11_BINDFLAGS, (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32)?;
            pool.InitializeSampleAllocatorEx(3, MAX_FRAMES_IN_FLIGHT, &a, &raw)?;

            writer.BeginWriting()?;
            Ok(Encoder { writer, pool, video, audio, audio_frames: 0, _manager: manager })
        }
    }

    /// Tên bộ mã hóa phần cứng đang dùng, hoặc None nếu Windows đã lùi về nén bằng CPU.
    pub fn hardware_name(&self) -> Option<String> {
        unsafe {
            let ex: IMFSinkWriterEx = self.writer.cast().ok()?;
            for i in 0..4 {
                let (mut category, mut transform) = (GUID::zeroed(), None);
                ex.GetTransformForStream(self.video, i, Some(&mut category), &mut transform).ok()?;
                if category != MFT_CATEGORY_VIDEO_ENCODER {
                    continue;
                }
                let a = transform?.GetAttributes().ok()?;
                a.GetStringLength(&MFT_ENUM_HARDWARE_URL_Attribute).ok()?;
                let mut name = [0u16; 128];
                _ = a.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut name, None);
                return Some(String::from_utf16_lossy(&name).trim_end_matches('\0').to_string());
            }
            None
        }
    }

    /// Trả về false nếu bộ mã hóa chưa kịp nhả khung nào, tức là khung này bị bỏ.
    pub fn video(&self, time: i64, duration: i64, draw: impl FnOnce(&ID3D11Texture2D, u32) -> Result<()>) -> Result<bool> {
        unsafe {
            let sample = match self.pool.AllocateSample() {
                Ok(s) => s,
                Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY => return Ok(false),
                Err(e) => return Err(e),
            };
            let buffer = sample.GetBufferByIndex(0)?;
            let dxgi: IMFDXGIBuffer = buffer.cast()?;
            let mut ptr = std::ptr::null_mut();
            dxgi.GetResource(&ID3D11Texture2D::IID, &mut ptr)?;
            let texture = ID3D11Texture2D::from_raw(ptr);
            draw(&texture, dxgi.GetSubresourceIndex()?)?;
            buffer.SetCurrentLength(buffer.GetMaxLength()?)?;
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(duration)?;
            self.writer.WriteSample(self.video, &sample)?;
            Ok(true)
        }
    }

    pub fn audio(&mut self, pcm: &[i16]) -> Result<()> {
        let early = (-self.audio_frames).clamp(0, pcm.len() as i64 / 2);
        self.audio_frames += early;
        let pcm = &pcm[early as usize * 2..];
        if pcm.is_empty() {
            return Ok(());
        }
        let bytes = std::mem::size_of_val(pcm) as u32;
        let frames = pcm.len() as i64 / 2;
        unsafe {
            let buffer = MFCreateMemoryBuffer(bytes)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr() as *const u8, data, bytes as usize);
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(self.audio_frames * TICKS / RATE)?;
            sample.SetSampleDuration(frames * TICKS / RATE)?;
            self.audio_frames += frames;
            self.writer.WriteSample(self.audio, &sample)
        }
    }

    pub fn finish(self) -> Result<()> {
        unsafe { self.writer.Finalize() }
    }
}
