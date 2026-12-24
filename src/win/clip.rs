//! Cắt và ghép clip từ các file MP4 đã ghi bằng cách chép nguyên dữ liệu đã nén: không nén lại,
//! nên không tốn GPU, không giảm chất lượng, và chỉ giữ vài khung trong RAM.

use super::encoder::{attributes, KEYFRAME_SECONDS, TICKS};
use crate::replay::Piece;
use windows::core::{Result, GUID, HSTRING, PROPVARIANT};
use windows::Win32::Media::MediaFoundation::*;

const VIDEO: usize = 0;
const AUDIO: usize = 1;

/// Clip luôn bắt đầu ở khung hình khóa, nên dài hơn yêu cầu tối đa bằng khoảng cách hai khung khóa.
pub fn save(pieces: &[Piece], out: &str) -> Result<()> {
    let result = join(pieces, out);
    if result.is_err() {
        _ = std::fs::remove_file(out);
    }
    result
}

struct Output {
    writer: IMFSinkWriter,
    streams: [u32; 2],
    /// Thời điểm kết thúc của mẫu cuối đã ghi ở mỗi luồng.
    ends: [i64; 2],
    offset: i64,
}

impl Output {
    fn create(path: &str, types: &[IMFMediaType; 2]) -> Result<Self> {
        unsafe {
            let a = attributes()?;
            a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path), None, &a)?;
            let mut streams = [0; 2];
            for (stream, t) in streams.iter_mut().zip(types) {
                // Kiểu vào trùng kiểu ra thì Windows chép thẳng, không qua bộ mã hóa.
                *stream = writer.AddStream(t)?;
                writer.SetInputMediaType(*stream, t, None)?;
            }
            writer.BeginWriting()?;
            Ok(Output { writer, streams, ends: [0; 2], offset: 0 })
        }
    }

    /// `time` tính từ đầu đoạn đang chép.
    fn write(&mut self, kind: usize, sample: &IMFSample, time: i64) -> Result<()> {
        unsafe {
            let duration = sample.GetSampleDuration().unwrap_or(0);
            let mut time = time + self.offset;
            if kind == AUDIO && time < self.ends[AUDIO] {
                // Chỗ nối hai file: tiếng có thể chồng nhau một chút.
                if self.ends[AUDIO] - time > duration / 2 {
                    return Ok(());
                }
                time = self.ends[AUDIO];
            }
            _ = sample.DeleteItem(&MFSampleExtension_DecodeTimestamp); // còn tính theo file cũ
            sample.SetSampleTime(time)?;
            self.writer.WriteSample(self.streams[kind], sample)?;
            self.ends[kind] = time + duration;
            Ok(())
        }
    }
}

fn join(pieces: &[Piece], path: &str) -> Result<()> {
    let mut out: Option<Output> = None;
    for piece in pieces {
        copy(piece, path, &mut out)?;
    }
    match out {
        Some(o) if o.ends[VIDEO] > 0 => unsafe { o.writer.Finalize() },
        _ => Err(MF_E_INVALIDREQUEST.into()),
    }
}

fn copy(piece: &Piece, path: &str, out: &mut Option<Output>) -> Result<()> {
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(piece.path.as_str()), None)?;
        let mut found = [None, None];
        for i in 0.. {
            let Ok(t) = reader.GetNativeMediaType(i, 0) else { break };
            let kind = if t.GetMajorType()? == MFMediaType_Video { VIDEO } else { AUDIO };
            reader.SetStreamSelection(i, true)?;
            found[kind] = Some((i, t));
        }
        let [Some((video, video_type)), Some((_, audio_type))] = found else { return Err(MF_E_INVALIDMEDIATYPE.into()) };
        if out.is_none() {
            *out = Some(Output::create(path, &[video_type, audio_type])?);
        }
        let out = out.as_mut().unwrap();

        // Tìm lùi thêm một chút, để khi gặp khung khóa thì đã có đủ tiếng của nó.
        let earliest = (piece.from - KEYFRAME_SECONDS as i64 * TICKS).max(0);
        if earliest > 0 {
            reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from((earliest - TICKS).max(0)))?;
        }
        let mut start = None;
        let mut early_audio = vec![];
        let mut done = [false; 2];
        while done != [true; 2] {
            let (mut stream, mut flags, mut time, mut sample) = (0, 0, 0, None);
            reader.ReadSample(
                MF_SOURCE_READER_ANY_STREAM.0 as u32, 0, Some(&mut stream), Some(&mut flags), Some(&mut time), Some(&mut sample),
            )?;
            let kind = if stream == video { VIDEO } else { AUDIO };
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return Err(MF_E_INVALID_STREAM_DATA.into());
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 || time >= piece.to {
                done[kind] = true;
                if kind == VIDEO && start.is_none() {
                    break; // đoạn này không có khung khóa nào dùng được
                }
                if !done[kind ^ 1] {
                    // Thôi đọc luồng đã xong, để lần đọc sau chỉ trả về luồng còn lại.
                    reader.SetStreamSelection(stream, false)?;
                }
                continue;
            }
            let Some(sample) = sample else { continue };
            if kind == VIDEO && start.is_none() {
                if time < earliest || sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) == 0 {
                    continue;
                }
                start = Some(time);
                for (t, s) in early_audio.drain(..) {
                    if t >= time {
                        out.write(AUDIO, &s, t - time)?;
                    }
                }
            }
            match start {
                Some(s) if time >= s => out.write(kind, &sample, time - s)?,
                Some(_) => {}
                None => early_audio.push((time, sample)),
            }
        }
        out.offset = out.ends[VIDEO];
        Ok(())
    }
}
