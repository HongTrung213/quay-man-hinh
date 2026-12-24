//! Thu tiếng máy (loopback) và micro bằng WASAPI.

use crate::timeline::{Timeline, RATE};
use windows::core::Result;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;

const FLOAT_FORMAT: WAVEFORMATEX = WAVEFORMATEX {
    wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
    nChannels: 2,
    nSamplesPerSec: RATE as u32,
    nAvgBytesPerSec: RATE as u32 * 8,
    nBlockAlign: 8,
    wBitsPerSample: 32,
    cbSize: 0,
};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Speakers,
    /// Thiết bị liên lạc mặc định; chỉ mở khi khác loa mặc định, để không bỏ sót tiếng Discord.
    Communications,
    Microphone,
}

struct Open {
    id: String,
    client: IAudioClient,
    capture: IAudioCaptureClient,
}

impl Drop for Open {
    fn drop(&mut self) {
        unsafe { _ = self.client.Stop() };
    }
}

pub struct Source {
    kind: Kind,
    open: Option<Open>,
    next_check: i64,
    pub timeline: Timeline,
}

fn default_device(kind: Kind) -> Result<(IMMDevice, String)> {
    let (flow, role) = match kind {
        Kind::Speakers => (eRender, eConsole),
        Kind::Communications => (eRender, eCommunications),
        Kind::Microphone => (eCapture, eCommunications),
    };
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = all.GetDefaultAudioEndpoint(flow, role)?;
        let raw = device.GetId()?;
        let id = raw.to_string().unwrap_or_default();
        CoTaskMemFree(Some(raw.0 as _));
        Ok((device, id))
    }
}

fn open(kind: Kind, device: IMMDevice, id: String) -> Result<Open> {
    unsafe {
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        if kind != Kind::Microphone {
            flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
        }
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 5_000_000, 0, &FLOAT_FORMAT, None)?;
        let capture = client.GetService()?;
        client.Start()?;
        Ok(Open { id, client, capture })
    }
}

impl Source {
    pub fn new(kind: Kind) -> Self {
        Source { kind, open: None, next_check: 0, timeline: Timeline::default() }
    }

    /// Lấy hết âm thanh đang chờ. Tự mở lại khi cắm hoặc rút tai nghe.
    pub fn pump(&mut self, now: i64, silent: bool) {
        if now >= self.next_check {
            self.next_check = now + RATE * 2;
            self.follow_default_device();
        }
        if let Some(o) = &self.open {
            let timeline = &mut self.timeline;
            let result = drain(&o.capture, |data| {
                if silent {
                    data.fill(0.0);
                }
                timeline.push(data, now);
            });
            if result.is_err() {
                self.open = None; // thiết bị bị rút; lần kiểm tra sau sẽ mở lại
            }
        }
        self.timeline.fill_gap(now);
    }

    /// Bỏ âm thanh thu được trong lúc tạm dừng.
    pub fn discard(&mut self) {
        if let Some(o) = &self.open {
            if drain(&o.capture, |_| {}).is_err() {
                self.open = None;
            }
        }
    }

    fn follow_default_device(&mut self) {
        let Ok((device, id)) = default_device(self.kind) else {
            self.open = None;
            return;
        };
        if self.kind == Kind::Communications && default_device(Kind::Speakers).is_ok_and(|(_, main)| main == id) {
            self.open = None;
            return;
        }
        if self.open.as_ref().map_or(true, |o| o.id != id) {
            self.open = None;
            self.open = open(self.kind, device, id).ok();
        }
    }
}

fn drain(capture: &IAudioCaptureClient, mut take: impl FnMut(&mut [f32])) -> Result<()> {
    unsafe {
        while capture.GetNextPacketSize()? > 0 {
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
            capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            let n = frames as usize * 2;
            let mut packet = vec![0.0f32; n];
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0 && !data.is_null() {
                packet.copy_from_slice(std::slice::from_raw_parts(data as *const f32, n));
            }
            take(&mut packet);
            capture.ReleaseBuffer(frames)?;
        }
    }
    Ok(())
}
