//! Lựa chọn của người dùng, lưu dạng `khóa=giá trị` ở %LOCALAPPDATA%\QuayManHinh\settings.txt.

use crate::hotkeys::{Command, Hotkeys};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub folder: String,
    pub fps: u32,
    /// Mbps
    pub bitrate: u32,
    pub hevc: bool,
    pub mic: bool,
    pub half: bool,
    pub screen: usize,
    pub cursor: bool,
    /// Phát tiếng bíp khi bấm phím tắt.
    pub beep: bool,
    /// Phút mỗi file, 0 là không chia.
    pub split: u32,
    /// Số giây của một clip khi bấm lưu đoạn vừa rồi.
    pub clip: u32,
    pub auto: Auto,
    pub keys: Hotkeys,
    /// Tên tiến trình -> người dùng muốn tắt hay giữ.
    pub close: BTreeMap<String, bool>,
}

/// Việc tự làm khi game mở lên; game thoát thì tự dừng.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Auto {
    Off,
    Record,
    Replay,
}

pub const FPS: [u32; 2] = [60, 30];
pub const BITRATES: [u32; 3] = [12, 20, 35];
pub const SPLITS: [u32; 3] = [0, 15, 30];
pub const CLIPS: [u32; 3] = [30, 60, 120];

/// Bộ cài đặt có sẵn: (720p, fps, Mbps, HEVC).
pub const PRESETS: [(bool, u32, u32, bool); 3] = [(true, 30, 12, false), (false, 60, 20, false), (false, 60, 35, true)];

impl Settings {
    pub fn new(folder: String) -> Self {
        Settings {
            folder, fps: 60, bitrate: 20, hevc: false, mic: false, half: false, screen: 0, cursor: true, beep: true, split: 0,
            clip: 30, auto: Auto::Off,
            keys: Hotkeys::default(), close: BTreeMap::new(),
        }
    }

    pub fn preset(&self) -> Option<usize> {
        PRESETS.iter().position(|p| *p == (self.half, self.fps, self.bitrate, self.hevc))
    }

    pub fn use_preset(&mut self, i: usize) {
        (self.half, self.fps, self.bitrate, self.hevc) = PRESETS[i];
    }

    /// Dòng lạ hoặc giá trị ngoài danh sách được bỏ qua, giữ mặc định.
    pub fn parse(text: &str, default_folder: String) -> Self {
        let mut s = Settings::new(default_folder);
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let on = value == "1";
            match key {
                "folder" if !value.is_empty() => s.folder = value.into(),
                "fps" => s.fps = value.parse().ok().filter(|v| FPS.contains(v)).unwrap_or(s.fps),
                "bitrate" => s.bitrate = value.parse().ok().filter(|v| BITRATES.contains(v)).unwrap_or(s.bitrate),
                "hevc" => s.hevc = on,
                "mic" => s.mic = on,
                "half" => s.half = on,
                "cursor" => s.cursor = on,
                "beep" => s.beep = on,
                "split" => s.split = value.parse().ok().filter(|v| SPLITS.contains(v)).unwrap_or(s.split),
                "clip" => s.clip = value.parse().ok().filter(|v| CLIPS.contains(v)).unwrap_or(s.clip),
                "auto" => {
                    s.auto = match value {
                        "record" => Auto::Record,
                        "replay" => Auto::Replay,
                        _ => Auto::Off,
                    }
                }
                "screen" => s.screen = value.parse().unwrap_or(0),
                _ => {
                    if let Some(app) = key.strip_prefix("close:") {
                        s.close.insert(app.into(), on);
                    } else if let Some(c) = key.strip_prefix("key:").and_then(|k| Command::ALL.into_iter().find(|c| c.id() == k)) {
                        s.keys.0[c as usize] = Hotkeys::parse_one(value);
                    }
                }
            }
        }
        s
    }

    pub fn serialize(&self) -> String {
        let mut out = format!(
            "folder={}\nfps={}\nbitrate={}\nhevc={}\nmic={}\nhalf={}\nscreen={}\ncursor={}\nbeep={}\nsplit={}\nclip={}\nauto={}\n",
            self.folder, self.fps, self.bitrate, self.hevc as u8, self.mic as u8, self.half as u8, self.screen,
            self.cursor as u8, self.beep as u8, self.split, self.clip,
            match self.auto { Auto::Off => "off", Auto::Record => "record", Auto::Replay => "replay" }
        );
        for c in Command::ALL {
            out += &match self.keys.get(c) {
                Some(h) => format!("key:{}={}+{}\n", c.id(), h.mods, h.key),
                None => format!("key:{}=\n", c.id()),
            };
        }
        for (app, close) in &self.close {
            out += &format!("close:{app}={}\n", *close as u8);
        }
        out
    }
}

/// Kích thước video: luôn theo tỉ lệ thật của màn hình, nên game 4:3 kéo giãn ra file vẫn là 16:9.
pub fn output_size(native: (u32, u32), half: bool) -> (u32, u32) {
    let (w, h) = native;
    let (w, h) = if half && h > 720 { (w * 720 / h, 720) } else { (w, h) };
    (w & !1, h & !1) // NV12 cần số chẵn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_ignores_garbage() {
        let mut s = Settings::new("E:\\Quay".into());
        s.hevc = true;
        s.bitrate = 35;
        s.close.insert("lm studio".into(), false);
        s.split = 15;
        s.beep = false;
        s.clip = 60;
        s.auto = Auto::Replay;
        s.keys.0[4] = None;
        s.keys.0[1] = Some(crate::hotkeys::Hotkey { mods: 5, key: b'P' });
        assert_eq!(Settings::parse(&s.serialize(), "x".into()), s);
        let bad = Settings::parse("fps=7\nrac\nbitrate=abc\nfolder=\n", "D:\\".into());
        assert_eq!(bad, Settings::new("D:\\".into()));
    }

    #[test]
    fn output_keeps_monitor_shape() {
        assert_eq!(output_size((1920, 1080), false), (1920, 1080));
        assert_eq!(output_size((2560, 1440), true), (1280, 720));
        assert_eq!(output_size((1366, 768), true), (1280, 720));
    }
}
