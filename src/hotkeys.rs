//! Phím tắt toàn hệ thống do người dùng tự đặt.

pub const CTRL: u8 = 1;
pub const ALT: u8 = 2;
pub const SHIFT: u8 = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Command {
    Record,
    Pause,
    Shot,
    Mic,
    Mark,
    Clip,
}

pub const COUNT: usize = 6;

impl Command {
    pub const ALL: [Command; COUNT] =
        [Command::Record, Command::Pause, Command::Shot, Command::Mic, Command::Mark, Command::Clip];

    pub fn id(self) -> &'static str {
        ["record", "pause", "shot", "mic", "mark", "clip"][self as usize]
    }

    pub fn title(self) -> &'static str {
        ["Bắt đầu, dừng quay", "Tạm dừng, quay tiếp", "Chụp ảnh màn hình", "Tắt, bật micro", "Đánh dấu khoảnh khắc", "Lưu đoạn vừa rồi"]
            [self as usize]
    }

    pub fn hint(self) -> &'static str {
        [
            "Dùng được cả khi đang ở trong game",
            "Phần tạm dừng không có trong video",
            "Lưu ảnh PNG cùng thư mục với video",
            "Chỉ có tác dụng khi bật thu micro",
            "Ghi lại thời điểm vào file .txt cạnh video",
            "Cần đang quay hoặc đang bật nhớ sẵn",
        ][self as usize]
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hotkey {
    pub mods: u8,
    /// Mã phím ảo của Windows.
    pub key: u8,
}

/// Phím dùng một mình được mà không cướp mất phím gõ chữ hay phím di chuyển trong game.
fn safe_alone(key: u8) -> bool {
    matches!(key, 0x13 | 0x2C | 0x2D | 0x91 | 0x70..=0x7A | 0x7C..=0x87) // Pause, PrtSc, Insert, ScrLk, F1-F11, F13-F24
}

fn key_name(key: u8) -> Option<String> {
    Some(match key {
        b'0'..=b'9' | b'A'..=b'Z' => (key as char).to_string(),
        0x70..=0x87 => format!("F{}", key - 0x6F),
        0x60..=0x69 => format!("Num {}", key - 0x60),
        _ => match key {
            0x08 => "Backspace", 0x09 => "Tab", 0x0D => "Enter", 0x13 => "Pause", 0x20 => "Space",
            0x21 => "Page Up", 0x22 => "Page Down", 0x23 => "End", 0x24 => "Home",
            0x25 => "Trái", 0x26 => "Lên", 0x27 => "Phải", 0x28 => "Xuống",
            0x2C => "Print Screen", 0x2D => "Insert", 0x2E => "Delete", 0x91 => "Scroll Lock",
            0x6A => "Num *", 0x6B => "Num +", 0x6D => "Num -", 0x6E => "Num .", 0x6F => "Num /",
            0xBA => ";", 0xBB => "=", 0xBC => ",", 0xBD => "-", 0xBE => ".", 0xBF => "/", 0xC0 => "`",
            0xDB => "[", 0xDC => "\\", 0xDD => "]", 0xDE => "'",
            _ => return None,
        }
        .into(),
    })
}

pub fn is_modifier(key: u8) -> bool {
    matches!(key, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

impl Hotkey {
    pub fn name(&self) -> String {
        let mut s = String::new();
        for (bit, label) in [(CTRL, "Ctrl + "), (ALT, "Alt + "), (SHIFT, "Shift + ")] {
            if self.mods & bit != 0 {
                s += label;
            }
        }
        s + &key_name(self.key).unwrap_or_else(|| "?".into())
    }

    /// Lý do không nhận phím này, nếu có.
    pub fn problem(&self) -> Option<&'static str> {
        if key_name(self.key).is_none() {
            return Some("Phím này không dùng làm phím tắt được. Hãy chọn phím khác.");
        }
        if self.mods == ALT && matches!(self.key, 0x09 | 0x73) {
            return Some("Alt+Tab và Alt+F4 là phím của Windows.");
        }
        if self.mods & (CTRL | ALT) == 0 && !safe_alone(self.key) {
            return Some("Phím này cần đi kèm Ctrl hoặc Alt, nếu không sẽ mất tác dụng khi gõ chữ và chơi game.");
        }
        None
    }
}

/// Một phím cho mỗi lệnh, None là không đặt.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Hotkeys(pub [Option<Hotkey>; COUNT]);

impl Default for Hotkeys {
    fn default() -> Self {
        let ctrl = |key| Some(Hotkey { mods: CTRL, key });
        Hotkeys([ctrl(0x78), ctrl(0x79), ctrl(0x7A), ctrl(0x77), ctrl(0x76), ctrl(0x75)]) // F9, F10, F11, F8, F7, F6
    }
}

impl Hotkeys {
    pub fn get(&self, c: Command) -> Option<Hotkey> {
        self.0[c as usize]
    }

    pub fn name(&self, c: Command) -> String {
        self.get(c).map_or_else(|| "Chưa đặt".into(), |h| h.name())
    }

    /// Đặt phím mới, hoặc trả về lý do từ chối.
    pub fn set(&mut self, c: Command, h: Hotkey) -> Result<(), String> {
        if let Some(why) = h.problem() {
            return Err(why.into());
        }
        if let Some(other) = Command::ALL.into_iter().find(|&o| o != c && self.get(o) == Some(h)) {
            return Err(format!("{} đang dùng cho \"{}\".", h.name(), other.title()));
        }
        self.0[c as usize] = Some(h);
        Ok(())
    }

    pub fn parse_one(text: &str) -> Option<Hotkey> {
        let (mods, key) = text.split_once('+')?;
        let h = Hotkey { mods: mods.parse().ok().filter(|m| *m < 8)?, key: key.parse().ok()? };
        h.problem().is_none().then_some(h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid_and_unique() {
        let d = Hotkeys::default();
        let mut again = Hotkeys([None; COUNT]);
        for c in Command::ALL {
            again.set(c, d.get(c).unwrap()).unwrap();
        }
        assert_eq!(again, d);
        assert_eq!(d.name(Command::Record), "Ctrl + F9");
    }

    #[test]
    fn refuses_keys_that_would_break_typing_or_windows() {
        let mut k = Hotkeys::default();
        for (mods, key) in [(0, b'W'), (SHIFT, b'A'), (0, 0x20), (ALT, 0x73), (0, 0x7B), (CTRL, 0xFF)] {
            assert!(k.set(Command::Shot, Hotkey { mods, key }).is_err(), "{mods} {key}");
        }
        assert!(k.set(Command::Shot, Hotkey { mods: CTRL, key: 0x78 }).unwrap_err().contains("Bắt đầu"));
        assert!(k.set(Command::Shot, Hotkey { mods: 0, key: 0x2C }).is_ok());
        assert!(k.set(Command::Mark, Hotkey { mods: CTRL | SHIFT, key: b'M' }).is_ok());
        assert_eq!(k.name(Command::Mark), "Ctrl + Shift + M");
    }
}
