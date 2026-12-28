//! Vẽ giao diện vào một vùng nhớ ảnh, không phụ thuộc Windows. Mỗi lần vẽ trả về các vùng bấm được.

use crate::catalog::{Advice, AppGroup};
use crate::hotkeys::{Command, COUNT};
use crate::settings::{output_size, Auto, Settings, BITRATES, CLIPS, FPS, PRESETS, SPLITS};
use ab_glyph::{Font, FontArc, GlyphId, PxScale, ScaleFont};
use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};

pub const WIDTH: f32 = 960.0;
pub const HEIGHT: f32 = 640.0;
const ROW: f32 = 40.0;
/// Vùng nội dung bên phải thanh mục lục.
const X: f32 = 224.0;
const W: f32 = 720.0;
/// Lề trong của thẻ, và bề ngang còn lại.
const LEFT: f32 = X + 24.0;
const INNER: f32 = W - 48.0;
const LIST: Rect = Rect { x: 236.0, y: 128.0, w: 696.0, h: 408.0 };

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Record,
    Clips,
    Clean,
    Keys,
    Settings,
}

const PAGES: [(Page, &str, &str); 5] = [
    (Page::Record, "Quay", icon::RECORD),
    (Page::Clips, "Khoảnh khắc", icon::REWIND),
    (Page::Clean, "Dọn RAM", icon::MEMORY),
    (Page::Keys, "Phím tắt", icon::KEYBOARD),
    (Page::Settings, "Cài đặt", icon::SLIDERS),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Go(Page),
    ToggleApp(usize),
    Prepare,
    Rescan,
    Reopen,
    Preset(usize),
    Fps(u32),
    Bitrate(u32),
    Half(bool),
    Hevc(bool),
    Mic(bool),
    ToggleCursor,
    ToggleBeep,
    Split(u32),
    /// Bật, tắt nhớ sẵn.
    Replay,
    ClipLength(u32),
    Auto(Auto),
    NextScreen,
    ChangeFolder,
    OpenFolder,
    Run(Command),
    EditKey(Command),
    ResetKeys,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

#[derive(Clone, PartialEq)]
pub enum Recording {
    Idle,
    Opening,
    /// Giây đã quay.
    Running(u64),
    Paused(u64),
    Finishing,
}

pub struct Model {
    pub page: Page,
    /// Lệnh đang chờ người dùng bấm phím mới.
    pub editing: Option<Command>,
    pub key_note: String,
    /// Phím không đăng ký được vì app khác đang giữ.
    pub key_taken: [bool; COUNT],
    /// Lần chạy hiện tại là nhớ sẵn chứ không phải quay.
    pub replay: bool,
    pub muted: bool,
    pub apps: Vec<AppGroup>,
    pub settings: Settings,
    pub ram: (u64, u64),
    pub vram: (u64, u64),
    pub gpu: String,
    /// Tên và độ phân giải gốc của từng màn hình.
    pub screens: Vec<(String, (u32, u32))>,
    pub can_reopen: bool,
    pub busy: bool,
    pub prepare_note: String,
    pub record_note: String,
    pub note_is_error: bool,
    pub recording: Recording,
    pub scroll: f32,
    pub hover: Option<Action>,
    /// Nút đang bị nhấn giữ.
    pub pressed: Option<Action>,
    /// Nút đang được chọn bằng bàn phím.
    pub focus: Option<Action>,
}

impl Model {
    /// Chuyển ô chọn bằng bàn phím sang nút kế tiếp hoặc nút trước, theo thứ tự trên màn hình.
    pub fn move_focus(&mut self, hits: &[(Rect, Action)], forward: bool) {
        // Danh sách app dài hơn màn hình: đi từng dòng và cuộn theo.
        if let Some(Action::ToggleApp(i)) = self.focus {
            let next = if forward { i + 1 } else { i.wrapping_sub(1) };
            if self.page == Page::Clean && next < self.apps.len() {
                return self.focus_app(next);
            }
        }
        let was_in_list = matches!(self.focus, Some(Action::ToggleApp(_)));
        // Rời danh sách từ dòng đang chọn, nên các dòng khác không tính là nút kế tiếp.
        let hits: Vec<_> = hits.iter().filter(|h| !was_in_list || Some(h.1) == self.focus || !matches!(h.1, Action::ToggleApp(_))).collect();
        let now = hits.iter().position(|h| Some(h.1) == self.focus);
        let n = hits.len();
        self.focus = match now {
            _ if n == 0 => None,
            None => Some(if forward { hits[0].1 } else { hits[n - 1].1 }),
            Some(i) if forward => Some(hits[(i + 1) % n].1),
            Some(i) => Some(hits[(i + n - 1) % n].1),
        };
        if matches!(self.focus, Some(Action::ToggleApp(_))) && !was_in_list {
            self.focus_app(if forward { 0 } else { self.apps.len() - 1 });
        }
    }

    fn focus_app(&mut self, i: usize) {
        self.focus = Some(Action::ToggleApp(i));
        let top = i as f32 * ROW;
        self.scroll = self.scroll.clamp(top + ROW - LIST.h, top).clamp(0.0, self.max_scroll());
    }

    pub fn native(&self) -> (u32, u32) {
        self.screens.get(self.settings.screen).map_or((1920, 1080), |s| s.1)
    }

    pub fn max_scroll(&self) -> f32 {
        (self.apps.len() as f32 * ROW - LIST.h).max(0.0)
    }

    pub fn scroll_by(&mut self, delta: f32) {
        self.scroll = (self.scroll + delta).clamp(0.0, self.max_scroll());
    }

    fn active(&self) -> bool {
        matches!(self.recording, Recording::Running(_) | Recording::Paused(_))
    }

    fn chosen(&self) -> (usize, u64) {
        self.apps.iter().filter(|a| a.close).fold((0, 0), |(n, ram), a| (n + 1, ram + a.ram))
    }
}

// Bảng màu theo vai trò. Màu đỏ chỉ dành cho việc quay; lựa chọn đang bật dùng nền sáng, chữ tối.
const BG: u32 = 0x0B0D10;
const SURFACE: u32 = 0x14171C;
const RAISED: u32 = 0x20252C;
const HOVER: u32 = 0x2C333C;
const PRESSED: u32 = 0x38414C;
const LINE: u32 = 0x2A3038;
/// Viền của ô chọn, phải thấy rõ trên nền thẻ.
const EDGE: u32 = 0x76818E;
const TEXT: u32 = 0xF4F6F8;
const MUTED: u32 = 0xA7B0BC;
/// Chữ trên nút đang khóa: mờ hơn nhưng vẫn đọc được.
const OFF: u32 = 0x868F9B;
const LIGHT: u32 = 0xF4F6F8;
const LIGHT_HOVER: u32 = 0xD9DEE4;
const LIGHT_PRESSED: u32 = 0xBCC4CD;
/// Lựa chọn đang bật nhưng tạm khóa vì đang quay.
const LOCKED: u32 = 0x3D4651;
const RED: u32 = 0xD42F36;
const RED_HOVER: u32 = 0xC0262D;
const RED_PRESSED: u32 = 0xA31F25;
const WHITE: u32 = 0xFFFFFF;
/// Chấm báo đang quay trên nền tối.
const LIVE: u32 = 0xFF6166;
const GOOD: u32 = 0x5FD39B;
const WARN: u32 = 0xF2B957;
const FOCUS: u32 = 0x6CB4FF;

/// Cỡ chữ: chú thích, nội dung, tiêu đề thẻ, tiêu đề lớn.
const SMALL: f32 = 13.0;
const BODY: f32 = 14.0;
const HEAD: f32 = 16.0;
const TITLE: f32 = 20.0;
const HERO: f32 = 30.0;

/// Biểu tượng nét trên lưới 24 × 24. M, L, C, Z như SVG; O là vòng tròn, F là hình tròn đặc.
mod icon {
    pub const RECORD: &str = "O 12 12 9 F 12 12 4";
    pub const REWIND: &str = "M 4 12 C 4 7.6 7.6 4 12 4 C 16.4 4 20 7.6 20 12 C 20 16.4 16.4 20 12 20 C 9 20 6.4 18.4 5 16 M 4 7 L 4 12 L 9 12 M 12 8 L 12 12 L 15 14";
    pub const REFRESH: &str = "M 4 12 C 4 7.6 7.6 4 12 4 C 16.4 4 20 7.6 20 12 C 20 16.4 16.4 20 12 20 C 9 20 6.4 18.4 5 16 M 4 7 L 4 12 L 9 12";
    pub const MEMORY: &str = "M 6 6 L 18 6 L 18 18 L 6 18 Z M 10 10 L 14 10 L 14 14 L 10 14 Z M 9 3 L 9 6 M 15 3 L 15 6 M 9 18 L 9 21 M 15 18 L 15 21 M 3 9 L 6 9 M 3 15 L 6 15 M 18 9 L 21 9 M 18 15 L 21 15";
    pub const KEYBOARD: &str = "M 3 6 L 21 6 L 21 18 L 3 18 Z M 7 10 L 7.1 10 M 12 10 L 12.1 10 M 17 10 L 17.1 10 M 8 14 L 16 14";
    pub const SLIDERS: &str = "M 4 7 L 13 7 M 18.5 7 L 20 7 O 16 7 2.5 M 4 17 L 5.5 17 M 11 17 L 20 17 O 8 17 2.5";
    pub const PAUSE: &str = "M 9 5 L 9 19 M 15 5 L 15 19";
    pub const PLAY: &str = "M 8 5 L 19 12 L 8 19 Z";
    pub const STOP: &str = "M 7 7 L 17 7 L 17 17 L 7 17 Z";
    pub const CAMERA: &str = "M 3 8 L 7 8 L 9 5 L 15 5 L 17 8 L 21 8 L 21 19 L 3 19 Z O 12 13 3.5";
    pub const FLAG: &str = "M 5 21 L 5 4 L 18 4 L 15 8.5 L 18 13 L 5 13";
    pub const SCISSORS: &str = "O 6 6 2.5 O 6 18 2.5 M 20 4 L 8 16 M 20 20 L 8 8";
    pub const MIC: &str = "M 12 3 C 10.3 3 9 4.3 9 6 L 9 11 C 9 12.7 10.3 14 12 14 C 13.7 14 15 12.7 15 11 L 15 6 C 15 4.3 13.7 3 12 3 Z M 5 11 C 5 15 8 18 12 18 C 16 18 19 15 19 11 M 12 18 L 12 21";
    pub const MIC_OFF: &str = "M 12 3 C 10.3 3 9 4.3 9 6 L 9 11 C 9 12.7 10.3 14 12 14 C 13.7 14 15 12.7 15 11 L 15 6 C 15 4.3 13.7 3 12 3 Z M 5 11 C 5 15 8 18 12 18 C 16 18 19 15 19 11 M 12 18 L 12 21 M 4 4 L 20 20";
    pub const FOLDER: &str = "M 3 6 L 9 6 L 11 8.5 L 21 8.5 L 21 19 L 3 19 Z";
    pub const CHECK: &str = "M 5 12.5 L 10 17 L 19 7.5";
    pub const ALERT: &str = "M 12 4 L 21 20 L 3 20 Z M 12 10 L 12 14 M 12 17 L 12.1 17";
    pub const NEXT: &str = "M 9 5 L 16 12 L 9 19";
}

pub struct Fonts {
    pub regular: FontArc,
    pub bold: FontArc,
}

struct Canvas<'a> {
    map: Pixmap,
    scale: f32,
    fonts: &'a Fonts,
    clip: Option<Rect>,
    hits: Vec<(Rect, Action)>,
    hover: Option<Action>,
    pressed: Option<Action>,
    /// Chữ bị cắt vì không đủ chỗ, để kiểm thử phát hiện.
    cut: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Look {
    /// Việc quay: nút đỏ.
    Record,
    /// Việc chính của trang: nút sáng.
    Main,
    Plain,
}

fn color(rgb: u32) -> Color {
    Color::from_rgba8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255)
}

fn rounded(r: Rect, radius: f32) -> Option<Path> {
    let k = radius * 0.5523;
    let (x0, y0, x1, y1) = (r.x, r.y, r.x + r.w, r.y + r.h);
    let mut p = PathBuilder::new();
    p.move_to(x0 + radius, y0);
    p.line_to(x1 - radius, y0);
    p.cubic_to(x1 - radius + k, y0, x1, y0 + radius - k, x1, y0 + radius);
    p.line_to(x1, y1 - radius);
    p.cubic_to(x1, y1 - radius + k, x1 - radius + k, y1, x1 - radius, y1);
    p.line_to(x0 + radius, y1);
    p.cubic_to(x0 + radius - k, y1, x0, y1 - radius + k, x0, y1 - radius);
    p.line_to(x0, y0 + radius);
    p.cubic_to(x0, y0 + radius - k, x0 + radius - k, y0, x0 + radius, y0);
    p.close();
    p.finish()
}

#[derive(Clone, Copy)]
struct Style {
    size: f32,
    color: u32,
    bold: bool,
}

fn style(size: f32, color: u32) -> Style {
    Style { size, color, bold: false }
}

fn bold(size: f32, color: u32) -> Style {
    Style { size, color, bold: true }
}

impl Canvas<'_> {
    fn fill(&mut self, r: Rect, radius: f32, rgb: u32) {
        if r.w <= 0.0 || r.h <= 0.0 {
            return;
        }
        let mut paint = Paint::default();
        paint.set_color(color(rgb));
        if let Some(p) = rounded(r, radius.min(r.w / 2.0).min(r.h / 2.0)) {
            self.map.fill_path(&p, &paint, FillRule::Winding, Transform::from_scale(self.scale, self.scale), None);
        }
    }

    fn icon(&mut self, x: f32, y: f32, size: f32, shape: &str, rgb: u32) {
        let mut words = shape.split(' ');
        let (mut line, mut solid) = (PathBuilder::new(), PathBuilder::new());
        while let Some(op) = words.next() {
            let mut n = || words.next().and_then(|w| w.parse::<f32>().ok()).unwrap_or(0.0);
            match op {
                "M" => line.move_to(n(), n()),
                "L" => line.line_to(n(), n()),
                "C" => line.cubic_to(n(), n(), n(), n(), n(), n()),
                "O" => line.push_circle(n(), n(), n()),
                "F" => solid.push_circle(n(), n(), n()),
                _ => line.close(),
            }
        }
        let mut paint = Paint::default();
        paint.set_color(color(rgb));
        let k = self.scale * size / 24.0;
        let place = Transform::from_row(k, 0.0, 0.0, k, x * self.scale, y * self.scale);
        // Nét luôn dày 1,7 điểm dù biểu tượng to hay nhỏ.
        let stroke = Stroke { width: 1.7 * 24.0 / size, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
        if let Some(p) = line.finish() {
            self.map.stroke_path(&p, &paint, &stroke, place, None);
        }
        if let Some(p) = solid.finish() {
            self.map.fill_path(&p, &paint, FillRule::Winding, place, None);
        }
    }

    fn outline(&mut self, r: Rect, radius: f32, width: f32, rgb: u32) {
        let mut paint = Paint::default();
        paint.set_color(color(rgb));
        if let Some(p) = rounded(r, radius) {
            let stroke = Stroke { width, ..Default::default() };
            self.map.stroke_path(&p, &paint, &stroke, Transform::from_scale(self.scale, self.scale), None);
        }
    }

    /// Màu nền theo trạng thái: thường, rê chuột, nhấn giữ.
    fn state(&self, action: Action, normal: u32, hover: u32, pressed: u32) -> u32 {
        match (self.hover == Some(action), self.pressed == Some(action)) {
            (true, true) => pressed,
            (true, false) => hover,
            _ => normal,
        }
    }

    /// PxScale của ab_glyph tính theo chiều cao dòng, nên đổi từ cỡ chữ (em) sang.
    fn px(&self, font: &FontArc, size: f32) -> PxScale {
        let em = font.units_per_em().unwrap_or(1000.0);
        PxScale::from(size * self.scale * font.height_unscaled() / em)
    }

    fn width(&self, text: &str, s: Style) -> f32 {
        let font = if s.bold { &self.fonts.bold } else { &self.fonts.regular };
        let f = font.as_scaled(self.px(font, s.size));
        let mut last: Option<GlyphId> = None;
        let mut w = 0.0;
        for c in text.chars() {
            let id = f.glyph_id(c);
            w += last.map_or(0.0, |l| f.kern(l, id)) + f.h_advance(id);
            last = Some(id);
        }
        w / self.scale
    }

    /// `y` là giữa dòng chữ theo chiều dọc.
    fn text(&mut self, x: f32, y: f32, text: &str, s: Style) {
        let fonts = self.fonts;
        let font = if s.bold { &fonts.bold } else { &fonts.regular };
        let px = self.px(font, s.size);
        let f = font.as_scaled(px);
        // Căn giữa theo chữ hoa, khoảng 0,7 em.
        let baseline = (y * self.scale + s.size * self.scale * 0.35).round();
        let mut pen = (x * self.scale).round();
        let (mw, mh) = (self.map.width() as i32, self.map.height() as i32);
        let (top, bottom) = self.clip.map_or((0, mh), |c| {
            ((c.y * self.scale) as i32, ((c.y + c.h) * self.scale) as i32)
        });
        let rgb = [(s.color >> 16) as u8, (s.color >> 8) as u8, s.color as u8];
        let mut last: Option<GlyphId> = None;
        let pixels = self.map.data_mut();
        for c in text.chars() {
            let id = f.glyph_id(c);
            pen += last.map_or(0.0, |l| f.kern(l, id));
            if let Some(o) = font.outline_glyph(id.with_scale_and_position(px, ab_glyph::point(pen, baseline))) {
                let b = o.px_bounds();
                o.draw(|gx, gy, cover| {
                    let (px, py) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                    if px < 0 || px >= mw || py < top.max(0) || py >= bottom.min(mh) {
                        return;
                    }
                    let i = (py * mw + px) as usize * 4;
                    // Chữ sáng trên nền tối trông mảnh hơn thật, nên đậm lên một chút.
                    let a = cover.clamp(0.0, 1.0).powf(0.8);
                    for (k, &v) in rgb.iter().enumerate() {
                        pixels[i + k] = (pixels[i + k] as f32 * (1.0 - a) + v as f32 * a) as u8;
                    }
                });
            }
            pen += f.h_advance(id);
            last = Some(id);
        }
    }

    fn text_right(&mut self, right: f32, y: f32, t: &str, s: Style) {
        let w = self.width(t, s);
        self.text(right - w, y, t, s);
    }

    fn text_center(&mut self, r: Rect, t: &str, s: Style) {
        let w = self.width(t, s);
        self.text(r.x + (r.w - w) / 2.0, r.y + r.h / 2.0, t, s);
    }

    /// Cắt bớt và thêm dấu ba chấm nếu dài hơn `max`.
    fn text_fit(&mut self, x: f32, y: f32, t: &str, max: f32, s: Style) {
        if self.width(t, s) <= max {
            return self.text(x, y, t, s);
        }
        self.cut.push(t.into());
        let mut cut: Vec<char> = t.chars().collect();
        while !cut.is_empty() {
            cut.pop();
            let short: String = cut.iter().collect::<String>().trim_end().to_string() + "…";
            if self.width(&short, s) <= max {
                return self.text(x, y, &short, s);
            }
        }
    }

    fn button(&mut self, r: Rect, shape: Option<&str>, label: &str, action: Action, look: Look, enabled: bool) {
        let (back, tone) = match look {
            _ if !enabled => (RAISED, OFF),
            Look::Record => (self.state(action, RED, RED_HOVER, RED_PRESSED), WHITE),
            Look::Main => (self.state(action, LIGHT, LIGHT_HOVER, LIGHT_PRESSED), BG),
            Look::Plain => (self.state(action, RAISED, HOVER, PRESSED), TEXT),
        };
        self.fill(r, 8.0, back);
        let s = match look {
            Look::Plain => style(BODY, tone),
            _ => bold(if r.h > 50.0 { HEAD } else { BODY }, tone),
        };
        let icon = if shape.is_some() { 28.0 } else { 0.0 };
        let x = r.x + (r.w - self.width(label, s) - icon) / 2.0;
        if let Some(shape) = shape {
            self.icon(x, r.y + r.h / 2.0 - 10.0, 20.0, shape, tone);
        }
        self.text(x + icon, r.y + r.h / 2.0, label, s);
        if enabled {
            self.hits.push((r, action));
        }
    }

    fn segments(&mut self, x: f32, y: f32, w: f32, options: &[(String, Action, bool)], enabled: bool) {
        const H: f32 = 40.0;
        self.fill(Rect { x, y, w, h: H }, 8.0, RAISED);
        let each = w / options.len() as f32;
        for (i, (label, action, on)) in options.iter().enumerate() {
            let s = Rect { x: x + i as f32 * each, y, w: each, h: H };
            let inner = Rect { x: s.x + 4.0, y: s.y + 4.0, w: s.w - 8.0, h: s.h - 8.0 };
            let (back, look) = match (*on, enabled) {
                (true, true) => (LIGHT, bold(BODY, BG)),
                (true, false) => (LOCKED, bold(BODY, TEXT)),
                (false, true) => (self.state(*action, RAISED, HOVER, PRESSED), style(BODY, TEXT)),
                (false, false) => (RAISED, style(BODY, OFF)),
            };
            self.fill(inner, 6.0, back);
            self.text_center(s, label, look);
            if enabled {
                self.hits.push((s, *action));
            }
        }
    }

    /// Công tắc bật tắt, kèm chữ để không chỉ dựa vào màu. `right` là mép phải.
    fn switch(&mut self, right: f32, y: f32, on: bool, action: Action, enabled: bool) {
        let hit = Rect { x: right - 104.0, y, w: 104.0, h: 40.0 };
        if enabled {
            let back = self.state(action, SURFACE, RAISED, HOVER);
            self.fill(hit, 8.0, back);
            self.hits.push((hit, action));
        }
        let track = Rect { x: right - 52.0, y: y + 8.0, w: 44.0, h: 24.0 };
        let tone = if enabled { TEXT } else { OFF };
        self.text_right(track.x - 10.0, y + 20.0, if on { "Bật" } else { "Tắt" }, style(BODY, tone));
        if on {
            self.fill(track, 12.0, if enabled { LIGHT } else { LOCKED });
            self.fill(Rect { x: track.x + 23.0, y: track.y + 3.0, w: 18.0, h: 18.0 }, 9.0, if enabled { BG } else { OFF });
        } else {
            self.outline(Rect { x: track.x + 1.0, y: track.y + 1.0, w: 42.0, h: 22.0 }, 11.0, 1.5, EDGE);
            self.fill(Rect { x: track.x + 5.0, y: track.y + 5.0, w: 14.0, h: 14.0 }, 7.0, EDGE);
        }
    }

    fn radio(&mut self, x: f32, y: f32, on: bool, enabled: bool) {
        let tone = if on && enabled { LIGHT } else { EDGE };
        self.outline(Rect { x: x + 1.0, y: y + 1.0, w: 18.0, h: 18.0 }, 9.0, 1.7, tone);
        if on {
            self.fill(Rect { x: x + 5.5, y: y + 5.5, w: 9.0, h: 9.0 }, 4.5, tone);
        }
    }

    /// Phím tắt vẽ thành từng phím riêng, căn giữa ô.
    fn keycaps(&mut self, r: Rect, name: &str) {
        let keys: Vec<&str> = name.split(" + ").collect();
        let look = bold(SMALL, TEXT);
        let widths: Vec<f32> = keys.iter().map(|k| (self.width(k, look) + 18.0).max(30.0)).collect();
        let mut x = r.x + (r.w - widths.iter().sum::<f32>() - 6.0 * (keys.len() as f32 - 1.0)) / 2.0;
        for (k, w) in keys.into_iter().zip(widths) {
            let cap = Rect { x, y: r.y + (r.h - 28.0) / 2.0, w, h: 28.0 };
            self.fill(cap, 6.0, EDGE);
            self.fill(Rect { x: x + 1.0, y: cap.y + 1.0, w: w - 2.0, h: 25.0 }, 5.0, SURFACE);
            self.text_center(Rect { h: 27.0, ..cap }, k, look);
            x += w + 6.0;
        }
    }

    fn meter(&mut self, y: f32, label: &str, (used, total): (u64, u64)) {
        let (x, w) = (20.0, 168.0);
        let share = if total == 0 { 0.0 } else { (used as f32 / total as f32).min(1.0) };
        self.text(x, y, label, bold(SMALL, TEXT));
        self.text_right(x + w, y, &format!("{} / {} GB", gb(used), gb(total)), style(SMALL, MUTED));
        self.fill(Rect { x, y: y + 14.0, w, h: 6.0 }, 3.0, RAISED);
        let c = if share > 0.85 { LIVE } else if share > 0.7 { WARN } else { MUTED };
        self.fill(Rect { x, y: y + 14.0, w: w * share, h: 6.0 }, 3.0, c);
    }

    fn card(&mut self, y: f32, h: f32) {
        self.fill(Rect { x: X, y, w: W, h }, 12.0, SURFACE);
    }

    fn line(&mut self, y: f32) {
        self.fill(Rect { x: LEFT, y, w: INNER, h: 1.0 }, 0.0, LINE);
    }

    /// Kết quả hoặc lỗi, luôn có biểu tượng đi kèm màu.
    fn note(&mut self, y: f32, text: &str, error: bool) {
        if text.is_empty() {
            return;
        }
        let (shape, tone) = if error { (icon::ALERT, WARN) } else { (icon::CHECK, GOOD) };
        self.icon(LEFT, y - 9.0, 18.0, shape, tone);
        self.text_fit(LEFT + 26.0, y, text, INNER - 26.0, style(BODY, tone));
    }
}

/// Số thập phân kiểu Việt Nam: 1,5
fn gb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1u64 << 30) as f64).replace('.', ",")
}

fn size(bytes: u64) -> String {
    match bytes >> 20 {
        0 => "–".into(),
        mb if mb >= 1000 => gb(bytes) + " GB",
        mb => format!("{mb} MB"),
    }
}

pub fn render(m: &Model, fonts: &Fonts, scale: f32) -> (Pixmap, Vec<(Rect, Action)>) {
    let c = draw(m, fonts, scale);
    (c.map, c.hits)
}

fn draw<'a>(m: &Model, fonts: &'a Fonts, scale: f32) -> Canvas<'a> {
    let map = Pixmap::new((WIDTH * scale).round() as u32, (HEIGHT * scale).round() as u32).unwrap();
    let mut c = Canvas { map, scale, fonts, clip: None, hits: vec![], hover: m.hover, pressed: m.pressed, cut: vec![] };
    c.map.fill(color(BG));
    navigation(&mut c, m);
    match m.page {
        Page::Record => record_page(&mut c, m),
        Page::Clips => clips_page(&mut c, m),
        Page::Clean => clean_page(&mut c, m),
        Page::Keys => keys_page(&mut c, m),
        Page::Settings => settings_page(&mut c, m),
    }
    if let Some((r, _)) = c.hits.iter().find(|h| Some(h.1) == m.focus).copied() {
        c.outline(Rect { x: r.x - 1.0, y: r.y - 1.0, w: r.w + 2.0, h: r.h + 2.0 }, 9.0, 2.5, FOCUS);
    }
    c
}

fn time(t: u64) -> String {
    format!("{:02}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
}

fn per_hour(bitrate: u32) -> String {
    format!("{:.1} GB mỗi giờ", bitrate as f32 * 0.45).replace('.', ",")
}

fn dims(m: &Model, half: bool) -> String {
    let (w, h) = output_size(m.native(), half);
    format!("{w}×{h}")
}

/// 30 giây, 2 phút
fn length(seconds: u32) -> String {
    if seconds > 60 { format!("{} phút", seconds / 60) } else { format!("{seconds} giây") }
}

fn navigation(c: &mut Canvas, m: &Model) {
    c.text(20.0, 36.0, "Quay màn hình", bold(18.0, TEXT));
    // Trạng thái luôn ở cùng một chỗ trên mọi trang.
    let (label, tone) = match m.recording {
        Recording::Idle => ("Sẵn sàng".to_string(), MUTED),
        Recording::Opening => ("Đang mở…".into(), WARN),
        Recording::Finishing => ("Đang lưu…".into(), WARN),
        _ if m.replay => ("Đang nhớ sẵn".into(), GOOD),
        Recording::Paused(t) => (format!("Tạm dừng {}", time(t)), WARN),
        Recording::Running(t) => (format!("Đang quay {}", time(t)), LIVE),
    };
    c.fill(Rect { x: 20.0, y: 63.0, w: 10.0, h: 10.0 }, 5.0, tone);
    c.text(38.0, 68.0, &label, style(SMALL, if m.recording == Recording::Idle { MUTED } else { TEXT }));
    for (i, (page, name, shape)) in PAGES.into_iter().enumerate() {
        let r = Rect { x: 12.0, y: 100.0 + i as f32 * 48.0, w: 200.0, h: 44.0 };
        let on = m.page == page;
        let back = if on { RAISED } else { c.state(Action::Go(page), BG, SURFACE, RAISED) };
        c.fill(r, 8.0, back);
        if on {
            c.fill(Rect { x: r.x, y: r.y + 12.0, w: 3.0, h: 20.0 }, 1.5, TEXT);
        }
        let tone = if on { TEXT } else { MUTED };
        c.icon(r.x + 14.0, r.y + 12.0, 20.0, shape, tone);
        c.text(r.x + 46.0, r.y + 22.0, name, if on { bold(BODY, tone) } else { style(BODY, tone) });
        c.hits.push((r, Action::Go(page)));
    }
    c.meter(544.0, "RAM", m.ram);
    c.meter(592.0, "VRAM", m.vram);
}

fn record_page(c: &mut Canvas, m: &Model) {
    let s = &m.settings;
    let key = |k| s.keys.name(k);
    let idle = m.recording == Recording::Idle;
    let paused = matches!(m.recording, Recording::Paused(_));
    c.card(16.0, 268.0);
    let summary = format!("{}, {} hình mỗi giây, khoảng {}", dims(m, s.half), s.fps, per_hour(s.bitrate));
    let (title, sub, shape, main, enabled) = match m.recording {
        Recording::Idle => ("Sẵn sàng quay".to_string(), summary, icon::RECORD, "Bắt đầu quay", true),
        Recording::Opening => ("Đang mở…".into(), summary, icon::RECORD, "Đang mở…", false),
        Recording::Running(_) if m.replay => (
            "Đang nhớ sẵn".into(),
            format!("Giữ {} gần nhất. {} để lưu thành clip.", length(s.clip), key(Command::Clip)),
            icon::RECORD,
            "Bắt đầu quay",
            true,
        ),
        Recording::Running(t) => (time(t), "Đang quay".into(), icon::STOP, "Dừng và lưu", true),
        Recording::Paused(t) => (time(t), "Đang tạm dừng, phần này không có trong video".into(), icon::STOP, "Dừng và lưu", true),
        Recording::Finishing if m.replay => ("Đang tắt nhớ sẵn…".into(), String::new(), icon::STOP, "Đang tắt…", false),
        Recording::Finishing => ("Đang lưu file…".into(), String::new(), icon::STOP, "Đang lưu…", false),
    };
    c.text(LEFT, 58.0, &title, bold(HERO, TEXT));
    c.text(LEFT, 94.0, &sub, style(BODY, if paused { WARN } else { MUTED }));

    let r = Rect { x: LEFT, y: 116.0, w: INNER, h: 56.0 };
    c.button(r, Some(shape), main, Action::Run(Command::Record), Look::Record, enabled);
    c.text_right(r.x + r.w - 20.0, r.y + 28.0, &key(Command::Record), style(BODY, if enabled { WHITE } else { OFF }));

    let buttons = [
        (Command::Pause, if paused { icon::PLAY } else { icon::PAUSE }, if paused { "Quay tiếp" } else { "Tạm dừng" }, m.active() && !m.replay),
        (Command::Shot, icon::CAMERA, "Chụp ảnh", idle || m.active()),
        (Command::Mark, icon::FLAG, "Đánh dấu", m.active() && !m.replay),
        (Command::Clip, icon::SCISSORS, "Lưu clip", m.active()),
        (Command::Mic, if m.muted { icon::MIC_OFF } else { icon::MIC }, if m.muted { "Bật micro" } else { "Tắt micro" }, m.active() && s.mic),
    ];
    for (i, (command, shape, label, on)) in buttons.into_iter().enumerate() {
        let r = Rect { x: LEFT + i as f32 * 136.0, y: 180.0, w: 128.0, h: 56.0 };
        let action = Action::Run(command);
        let back = if on { c.state(action, RAISED, HOVER, PRESSED) } else { SURFACE };
        c.fill(r, 8.0, back);
        if !on {
            c.outline(Rect { x: r.x + 0.5, y: r.y + 0.5, w: r.w - 1.0, h: r.h - 1.0 }, 8.0, 1.0, LINE);
        }
        c.icon(r.x + 12.0, r.y + 18.0, 20.0, shape, if on { TEXT } else { OFF });
        c.text(r.x + 42.0, r.y + 19.0, label, style(BODY, if on { TEXT } else { OFF }));
        c.text_fit(r.x + 42.0, r.y + 39.0, &key(command), 82.0, style(12.0, if on { MUTED } else { OFF }));
        if on {
            c.hits.push((r, action));
        }
    }
    c.note(260.0, &m.record_note, m.note_is_error);

    c.card(296.0, 164.0);
    c.text(LEFT, 322.0, "Kiểu quay", bold(HEAD, TEXT));
    if s.preset().is_none() {
        c.text(LEFT + 90.0, 322.0, "Đang dùng cài đặt riêng của bạn", style(SMALL, MUTED));
    }
    for (i, name) in ["Nhẹ máy", "Cân bằng", "Nét nhất"].into_iter().enumerate() {
        let (half, fps, bitrate, _) = PRESETS[i];
        let r = Rect { x: LEFT + i as f32 * 228.0, y: 344.0, w: 216.0, h: 100.0 };
        let on = s.preset() == Some(i);
        let action = Action::Preset(i);
        let back = if idle { c.state(action, RAISED, HOVER, PRESSED) } else { RAISED };
        c.fill(r, 8.0, back);
        if on {
            c.outline(Rect { x: r.x + 1.0, y: r.y + 1.0, w: r.w - 2.0, h: r.h - 2.0 }, 7.0, 2.0, if idle { LIGHT } else { EDGE });
        }
        c.radio(r.x + 16.0, r.y + 16.0, on, idle);
        c.text(r.x + 46.0, r.y + 26.0, name, bold(15.0, if idle { TEXT } else { MUTED }));
        c.text(r.x + 16.0, r.y + 54.0, &format!("{}, {fps} hình/giây", dims(m, half)), style(SMALL, MUTED));
        c.text(r.x + 16.0, r.y + 77.0, &format!("Khoảng {}", per_hour(bitrate)), style(SMALL, MUTED));
        if idle {
            c.hits.push((r, action));
        }
    }

    c.card(472.0, 152.0);
    c.text(LEFT, 498.0, "Âm thanh", bold(HEAD, TEXT));
    c.segments(LEFT, 520.0, 324.0, &[
        ("Tiếng máy".into(), Action::Mic(false), !s.mic),
        ("Thêm micro".into(), Action::Mic(true), s.mic),
    ], idle);
    c.text(LEFT, 584.0, "Tiếng máy gồm cả game và Discord.", style(SMALL, MUTED));
    let x = LEFT + 348.0;
    c.text(x, 498.0, "Lưu vào", bold(HEAD, TEXT));
    c.button(Rect { x, y: 520.0, w: 156.0, h: 40.0 }, Some(icon::FOLDER), "Mở thư mục", Action::OpenFolder, Look::Plain, true);
    c.button(Rect { x: x + 168.0, y: 520.0, w: 156.0, h: 40.0 }, None, "Đổi thư mục", Action::ChangeFolder, Look::Plain, idle);
    c.text_fit(x, 584.0, &s.folder, 324.0, style(SMALL, MUTED));
}

fn clips_page(c: &mut Canvas, m: &Model) {
    let s = &m.settings;
    let idle = m.recording == Recording::Idle;
    let key = s.keys.name(Command::Clip);

    c.card(16.0, 288.0);
    c.text(LEFT, 48.0, "Lưu lại đoạn vừa rồi", bold(TITLE, TEXT));
    c.text(LEFT, 80.0, "Bật nhớ sẵn rồi cứ chơi. App chỉ giữ phần gần nhất, không quay cả trận.", style(BODY, MUTED));
    c.text(LEFT, 102.0, &format!("Có pha hay thì bấm {key}, đoạn vừa rồi được lưu thành clip."), style(BODY, MUTED));
    let r = Rect { x: LEFT, y: 124.0, w: INNER, h: 56.0 };
    let on = m.replay && !idle;
    let enabled = idle || (on && m.active());
    let (shape, label, look) = match (enabled, on) {
        (false, true) => (icon::REWIND, "Đang chuyển…", Look::Plain),
        (false, false) => (icon::RECORD, "Đang quay video", Look::Plain),
        (true, true) => (icon::STOP, "Tắt nhớ sẵn", Look::Plain),
        (true, false) => (icon::REWIND, "Bật nhớ sẵn", Look::Main),
    };
    c.button(r, Some(shape), label, Action::Replay, look, enabled);
    c.text(LEFT, 211.0, "Độ dài clip", style(15.0, TEXT));
    c.text(LEFT, 233.0, "Có thể dài hơn tối đa 2 giây", style(SMALL, MUTED));
    let lengths: Vec<_> = CLIPS.iter().map(|&v| (length(v), Action::ClipLength(v), s.clip == v)).collect();
    c.segments(LEFT + 348.0, 202.0, 324.0, &lengths, idle);
    c.note(274.0, &m.record_note, m.note_is_error);

    c.card(316.0, 136.0);
    c.text(LEFT, 342.0, "Tự bật khi vào Delta Force", bold(HEAD, TEXT));
    c.text(LEFT, 367.0, "Thoát game thì tự dừng. App cần đang mở, thu nhỏ xuống khay cũng được.", style(SMALL, MUTED));
    c.segments(LEFT, 392.0, INNER, &[
        ("Không".into(), Action::Auto(Auto::Off), s.auto == Auto::Off),
        ("Nhớ sẵn".into(), Action::Auto(Auto::Replay), s.auto == Auto::Replay),
        ("Quay cả trận".into(), Action::Auto(Auto::Record), s.auto == Auto::Record),
    ], true);

    c.card(464.0, 160.0);
    c.text(LEFT, 490.0, "Cần biết", bold(HEAD, TEXT));
    let size = s.bitrate as f32 / 8.0 * s.clip as f32;
    let notes = [
        format!("Mỗi clip khoảng {size:.0} MB, lưu cùng thư mục với video."),
        format!("Khi đang quay video, {key} cũng cắt được clip. Clip có sau khi bạn dừng quay."),
        "Nhớ sẵn ghi tạm lên ổ đĩa thay vì giữ trong RAM, thường dưới 3 GB và tự xóa.".to_string(),
        "Bấm nút quay khi đang nhớ sẵn thì app chuyển sang quay video.".to_string(),
    ];
    for (i, t) in notes.iter().enumerate() {
        c.text_fit(LEFT, 518.0 + i as f32 * 25.0, t, INNER, style(SMALL, MUTED));
    }
}

fn clean_page(c: &mut Canvas, m: &Model) {
    // Danh sách vẽ trước, rồi phần trên và dưới che lên để cắt dòng cuộn dở.
    c.card(16.0, 608.0);
    c.clip = Some(LIST);
    for (i, a) in m.apps.iter().enumerate() {
        let r = Rect { x: LIST.x, y: LIST.y + i as f32 * ROW - m.scroll, w: LIST.w, h: ROW };
        if r.y + r.h <= LIST.y || r.y >= LIST.y + LIST.h {
            continue;
        }
        if !m.busy {
            let back = c.state(Action::ToggleApp(i), SURFACE, RAISED, HOVER);
            c.fill(r, 6.0, back);
        }
        let mid = r.y + r.h / 2.0;
        let check = Rect { x: r.x + 12.0, y: mid - 9.0, w: 18.0, h: 18.0 };
        if a.close {
            c.fill(check, 5.0, LIGHT);
            c.icon(check.x + 1.0, check.y + 1.0, 16.0, icon::CHECK, BG);
        } else {
            c.outline(Rect { x: check.x + 1.0, y: check.y + 1.0, w: 16.0, h: 16.0 }, 4.0, 1.5, EDGE);
        }
        c.text_fit(r.x + 44.0, mid, &a.name, 240.0, style(BODY, TEXT));
        let (label, tone) = match a.advice {
            Advice::Close => (format!("Nên tắt: {}", a.reason), WARN),
            Advice::Keep => (format!("Nên giữ: {}", a.reason), GOOD),
            Advice::Neutral => (String::new(), MUTED),
        };
        c.text_fit(r.x + 300.0, mid, &label, 220.0, style(SMALL, tone));
        c.text_right(r.x + 604.0, mid, &size(a.ram), style(BODY, TEXT));
        c.text_right(r.x + 680.0, mid, &size(a.vram), style(BODY, if a.vram >> 20 >= 100 { WARN } else { MUTED }));
        let (top, bottom) = (r.y.max(LIST.y), (r.y + r.h).min(LIST.y + LIST.h));
        if !m.busy {
            c.hits.push((Rect { y: top, h: bottom - top, ..r }, Action::ToggleApp(i)));
        }
    }
    c.clip = None;
    c.fill(Rect { x: X, y: 16.0, w: W, h: 60.0 }, 12.0, SURFACE);
    c.fill(Rect { x: X, y: 40.0, w: W, h: LIST.y - 40.0 }, 0.0, SURFACE);
    c.fill(Rect { x: X, y: LIST.y + LIST.h, w: W, h: 88.0 }, 12.0, SURFACE);
    c.fill(Rect { x: X, y: LIST.y + LIST.h, w: W, h: 24.0 }, 0.0, SURFACE);

    c.text(LEFT, 46.0, "Dọn RAM trước khi vào game", bold(TITLE, TEXT));
    c.text(LEFT, 76.0, "Tick app muốn tắt. App không tick vẫn chạy bình thường.", style(BODY, MUTED));
    c.text(LIST.x + 44.0, 110.0, "App đang chạy", style(SMALL, MUTED));
    c.text_right(LIST.x + 604.0, 110.0, "RAM", style(SMALL, MUTED));
    c.text_right(LIST.x + 680.0, 110.0, "VRAM", style(SMALL, MUTED));
    c.line(LIST.y - 4.0);
    c.line(LIST.y + LIST.h + 4.0);
    if m.apps.is_empty() {
        c.text(LEFT, 156.0, "Đang quét các app đang chạy…", style(BODY, MUTED));
    }
    let max = m.max_scroll();
    if max > 0.0 {
        let h = LIST.h * LIST.h / (LIST.h + max);
        c.fill(Rect { x: 934.0, y: LIST.y + (LIST.h - h) * m.scroll / max, w: 5.0, h }, 2.5, EDGE);
    }

    let (n, ram) = m.chosen();
    let label = match (m.busy, n) {
        (true, _) => "Đang dọn…".to_string(),
        (_, 0) => "Dọn RAM".into(),
        _ => format!("Tắt {n} app ({}) và dọn RAM", size(ram)),
    };
    c.button(Rect { x: LEFT, y: 560.0, w: 336.0, h: 44.0 }, Some(icon::MEMORY), &label, Action::Prepare, Look::Main, !m.busy);
    c.button(Rect { x: LEFT + 348.0, y: 560.0, w: 124.0, h: 44.0 }, Some(icon::REFRESH), "Quét lại", Action::Rescan, Look::Plain, !m.busy);
    if m.can_reopen {
        c.button(Rect { x: LEFT + 484.0, y: 560.0, w: 188.0, h: 44.0 }, None, "Mở lại app đã tắt", Action::Reopen, Look::Plain, !m.busy);
    }
    if !m.prepare_note.is_empty() {
        let s = style(BODY, GOOD);
        let w = c.width(&m.prepare_note, s);
        c.icon(LEFT + INNER - w - 26.0, 37.0, 18.0, icon::CHECK, GOOD);
        c.text_right(LEFT + INNER, 46.0, &m.prepare_note, s);
    }
}

fn keys_page(c: &mut Canvas, m: &Model) {
    c.card(16.0, 608.0);
    c.text(LEFT, 46.0, "Phím tắt", bold(TITLE, TEXT));
    c.text(LEFT, 76.0, "Bấm vào ô phím rồi nhấn tổ hợp mới. Esc để hủy, Backspace để bỏ trống.", style(BODY, MUTED));
    for (i, command) in Command::ALL.into_iter().enumerate() {
        let y = 100.0 + i as f32 * 68.0;
        c.line(y);
        c.text(LEFT, y + 24.0, command.title(), style(15.0, TEXT));
        let editing = m.editing == Some(command);
        if m.key_taken[command as usize] && !editing {
            c.icon(LEFT, y + 38.0, 16.0, icon::ALERT, WARN);
            c.text(LEFT + 22.0, y + 47.0, "App khác đang giữ phím này, hãy chọn phím khác", style(SMALL, WARN));
        } else {
            c.text(LEFT, y + 47.0, command.hint(), style(SMALL, MUTED));
        }
        let r = Rect { x: LEFT + INNER - 232.0, y: y + 12.0, w: 232.0, h: 44.0 };
        let action = Action::EditKey(command);
        if editing {
            c.fill(r, 8.0, SURFACE);
            c.outline(Rect { x: r.x + 1.0, y: r.y + 1.0, w: r.w - 2.0, h: r.h - 2.0 }, 7.0, 2.0, FOCUS);
            c.text_center(r, "Nhấn phím mới…", bold(BODY, FOCUS));
        } else {
            let back = c.state(action, RAISED, HOVER, PRESSED);
            c.fill(r, 8.0, back);
            let name = m.settings.keys.name(command);
            if m.settings.keys.get(command).is_some() {
                c.keycaps(r, &name);
            } else {
                c.text_center(r, &name, style(BODY, MUTED));
            }
        }
        c.hits.push((r, action));
    }
    c.line(508.0);
    c.button(Rect { x: LEFT, y: 524.0, w: 184.0, h: 40.0 }, Some(icon::REFRESH), "Về phím mặc định", Action::ResetKeys, Look::Plain, true);
    if m.key_note.is_empty() {
        c.text_fit(LEFT, 594.0, "Phím đặt ở đây sẽ mất tác dụng trong game, nên hãy chọn phím mà game không dùng.", INNER, style(SMALL, MUTED));
    } else {
        c.note(594.0, &m.key_note, true);
    }
}

fn settings_page(c: &mut Canvas, m: &Model) {
    let s = &m.settings;
    let idle = m.recording == Recording::Idle;
    c.card(16.0, 608.0);
    c.text(LEFT, 46.0, "Cài đặt", bold(TITLE, TEXT));
    if !idle {
        c.icon(LEFT + 92.0, 37.0, 18.0, icon::ALERT, WARN);
        c.text(LEFT + 118.0, 46.0, "Dừng quay để đổi các mục đang khóa", style(BODY, WARN));
    }
    const STEP: f32 = 60.0;
    let mut y = 72.0;
    let mut row = |c: &mut Canvas, title: &str, hint: &str| {
        c.line(y);
        c.text(LEFT, y + 20.0, title, style(15.0, TEXT));
        c.text(LEFT, y + 42.0, hint, style(SMALL, MUTED));
        y += STEP;
        y - STEP + 10.0
    };
    let (x, w) = (LEFT + 348.0, 324.0);
    let right = LEFT + INNER;

    if m.native().1 > 720 {
        let y = row(c, "Kích thước video", "Game 4:3 được kéo giãn đầy khung");
        c.segments(x, y, w, &[
            (dims(m, false), Action::Half(false), !s.half),
            (dims(m, true), Action::Half(true), s.half),
        ], idle);
    }
    let y = row(c, "Số hình mỗi giây", "30 thì file nhỏ và nhẹ GPU hơn");
    c.segments(x, y, w, &FPS.map(|f| (f.to_string(), Action::Fps(f), s.fps == f)), idle);
    let y = row(c, "Chất lượng", &format!("Khoảng {}", per_hour(s.bitrate)));
    let rates: Vec<_> = BITRATES.iter().zip(["Nhẹ", "Vừa", "Nét"]).map(|(&b, n)| (n.to_string(), Action::Bitrate(b), s.bitrate == b)).collect();
    c.segments(x, y, w, &rates, idle);
    let y = row(c, "Định dạng", "HEVC nét hơn, H.264 dễ mở và dựng hơn");
    c.segments(x, y, w, &[("H.264".into(), Action::Hevc(false), !s.hevc), ("HEVC".into(), Action::Hevc(true), s.hevc)], idle);
    let y = row(c, "Tự chia file", "Mất điện thì chỉ hỏng phần đang quay");
    c.segments(x, y, w, &SPLITS.map(|v| (if v == 0 { "Không".into() } else { format!("{v} phút") }, Action::Split(v), s.split == v)), idle);
    let y = row(c, "Con trỏ chuột trong video", "Trong trận con trỏ thường tự ẩn");
    c.switch(right, y, s.cursor, Action::ToggleCursor, idle);
    let y = row(c, "Tiếng báo khi bấm phím tắt", "Tiếng này nghe được trong video");
    c.switch(right, y, s.beep, Action::ToggleBeep, true);
    if m.screens.len() > 1 {
        let y = row(c, "Màn hình cần quay", "Bấm để chuyển sang màn hình khác");
        let name = m.screens.get(s.screen).map_or("", |v| &v.0);
        c.button(Rect { x: right - 184.0, y, w: 184.0, h: 40.0 }, Some(icon::NEXT), name, Action::NextScreen, Look::Plain, idle);
    }
}

pub fn sample() -> Model {
    let app = |process: &str, name: &str, ram: u64, vram: u64| {
        let (advice, reason) = crate::catalog::classify(process);
        AppGroup {
            process: process.into(), name: name.into(), path: String::new(), pids: vec![], ram: ram << 20, vram: vram << 20,
            advice, reason, close: advice == Advice::Close,
        }
    };
    Model {
        page: Page::Record, editing: None, key_note: String::new(), key_taken: [false; COUNT], replay: false, muted: false,
        apps: vec![
            app("msedge", "Microsoft Edge", 651, 11),
            app("docker desktop", "Docker Desktop", 415, 29),
            app("nvidia overlay", "NVIDIA Overlay", 322, 112),
            app("com.docker.backend", "Docker Desktop Backend", 239, 0),
            app("onedrive", "Microsoft OneDrive", 89, 0),
            app("node", "Node.js JavaScript Runtime", 380, 0),
            app("python", "Python", 160, 0),
            app("msrdc", "Remote Desktop", 61, 0),
            app("claude", "Claude", 1942, 55),
            app("discord", "Discord", 623, 187),
            app("steamwebhelper", "Steam Client WebHelper", 350, 90),
            app("steam", "Steam", 131, 0),
            app("nvcontainer", "NVIDIA Container", 153, 0),
        ],
        settings: Settings::new("E:\\QuayManHinh".into()),
        ram: (10_900_000_000, 17_100_000_000), vram: (1_900_000_000, 6_243_000_000),
        gpu: "NVIDIA GeForce RTX 2060".into(),
        screens: vec![("màn hình 1".into(), (1920, 1080))],
        can_reopen: false, busy: false, prepare_note: String::new(), record_note: String::new(), note_is_error: false,
        recording: Recording::Idle, scroll: 0.0, hover: None, pressed: None, focus: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fonts() -> Fonts {
        let f = |n: &str| FontArc::try_from_vec(std::fs::read(format!("/usr/share/fonts/truetype/open-sans/OpenSans-{n}.ttf")).unwrap()).unwrap();
        Fonts { regular: f("Regular"), bold: f("Semibold") }
    }

    #[test]
    fn every_button_is_reachable_and_inside_window() {
        let mut m = sample();
        m.can_reopen = true;
        m.screens.push(("màn hình 2".into(), (2560, 1440)));
        let mut seen = vec![];
        for (page, ..) in PAGES {
            for recording in [Recording::Idle, Recording::Running(5), Recording::Paused(5)] {
                m.page = page;
                m.recording = recording;
                m.settings.mic = true;
                m.scroll_by(1e9);
                let (map, hits) = render(&m, &fonts(), 1.25);
                assert_eq!((map.width(), map.height()), (1200, 800));
                for (r, a) in &hits {
                    assert!(r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= WIDTH && r.y + r.h <= HEIGHT, "{a:?} {r:?}");
                    let first = hits.iter().find(|(o, _)| o.contains(r.x + r.w / 2.0, r.y + r.h / 2.0)).unwrap();
                    assert_eq!(first.1, *a, "nút bị che");
                    assert!(r.w >= 40.0 && (r.h >= 36.0 || matches!(a, Action::ToggleApp(_))), "nút quá nhỏ: {a:?} {r:?}");
                }
                seen.extend(hits.into_iter().map(|h| h.1));
            }
        }
        let mut want = vec![
            Action::Prepare, Action::Rescan, Action::Reopen, Action::ChangeFolder, Action::OpenFolder, Action::Mic(true),
            Action::Half(true), Action::Split(15), Action::ToggleCursor, Action::ToggleBeep, Action::NextScreen,
            Action::ResetKeys, Action::Preset(2), Action::Replay, Action::ClipLength(60), Action::Auto(Auto::Record),
        ];
        want.extend(Command::ALL.map(Action::Run));
        want.extend(Command::ALL.map(Action::EditKey));
        for a in want {
            assert!(seen.contains(&a), "{a:?}");
        }
    }

    #[test]
    fn options_are_locked_while_recording() {
        let mut m = sample();
        m.recording = Recording::Running(3);
        for page in [Page::Record, Page::Clips, Page::Settings] {
            m.page = page;
            let (_, hits) = render(&m, &fonts(), 1.0);
            assert!(!hits.iter().any(|h| matches!(h.1, Action::Fps(_) | Action::Hevc(_) | Action::ChangeFolder | Action::Preset(_) | Action::Mic(_) | Action::ClipLength(_) | Action::Replay)));
        }
    }

    fn contrast(a: u32, b: u32) -> f32 {
        let light = |c: u32| {
            let part = |shift: u32| {
                let v = (c >> shift & 255) as f32 / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
        };
        let (a, b) = (light(a), light(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn colors_are_readable() {
        let text = [
            (TEXT, BG), (TEXT, SURFACE), (TEXT, RAISED), (TEXT, HOVER), (TEXT, PRESSED), (TEXT, LOCKED),
            (MUTED, BG), (MUTED, SURFACE), (MUTED, RAISED), (MUTED, HOVER), (MUTED, PRESSED), (OFF, SURFACE), (OFF, RAISED),
            (BG, LIGHT), (BG, LIGHT_HOVER), (BG, LIGHT_PRESSED), (WHITE, RED), (WHITE, RED_HOVER), (WHITE, RED_PRESSED),
            (GOOD, SURFACE), (GOOD, HOVER), (WARN, SURFACE), (WARN, HOVER), (FOCUS, SURFACE),
        ];
        for (a, b) in text {
            assert!(contrast(a, b) >= 4.5, "{a:06X} trên {b:06X}: {}", contrast(a, b));
        }
        for (a, b) in [(EDGE, SURFACE), (EDGE, HOVER), (LIGHT, RAISED), (FOCUS, BG), (FOCUS, RAISED), (LIVE, BG), (LIVE, RAISED)] {
            assert!(contrast(a, b) >= 3.0, "{a:06X} trên {b:06X}: {}", contrast(a, b));
        }
    }

    #[test]
    fn no_text_is_cut_short() {
        let mut m = sample();
        m.screens.push(("màn hình 2".into(), (2560, 1440)));
        m.settings.mic = true;
        m.record_note = "Đã lưu 12 phần của Quay_2026-12-24_22-50-02.mp4 và 3 clip".into();
        m.key_note = "Phím này cần đi kèm Ctrl hoặc Alt, nếu không sẽ mất tác dụng khi gõ chữ và chơi game.".into();
        for clip in CLIPS {
            for (page, ..) in PAGES {
                for (recording, replay) in [(Recording::Idle, false), (Recording::Running(5), false), (Recording::Running(5), true), (Recording::Paused(5), false)] {
                    (m.page, m.recording, m.replay, m.settings.clip) = (page, recording, replay, clip);
                    assert_eq!(draw(&m, &fonts(), 1.0).cut, Vec::<String>::new());
                }
            }
        }
    }

    #[test]
    fn keyboard_reaches_every_button() {
        let mut m = sample();
        m.can_reopen = true;
        for (page, ..) in PAGES {
            m.page = page;
            m.focus = None;
            let mut seen = vec![];
            for _ in 0..60 {
                let hits = render(&m, &fonts(), 0.5).1;
                m.move_focus(&hits, true);
                let hits = render(&m, &fonts(), 0.5).1;
                let r = hits.iter().find(|h| Some(h.1) == m.focus).expect("ô chọn phải đang hiện").0;
                assert!(r.h >= ROW - 0.1, "ô chọn bị che: {:?}", m.focus);
                seen.push(m.focus.unwrap());
            }
            let mut all: Vec<_> = render(&m, &fonts(), 0.5).1.into_iter().map(|h| h.1).collect();
            if page == Page::Clean {
                all.extend((0..m.apps.len()).map(Action::ToggleApp));
            }
            for a in all {
                assert!(seen.contains(&a), "{page:?} {a:?}");
            }
            let before = m.focus;
            let hits = render(&m, &fonts(), 0.5).1;
            m.move_focus(&hits, true);
            let hits = render(&m, &fonts(), 0.5).1;
            m.move_focus(&hits, false);
            assert_eq!(m.focus, before);
        }
    }

    #[test]
    fn previews() {
        let Ok(dir) = std::env::var("PREVIEW_DIR") else { return };
        let mut m = sample();
        let save = |m: &Model, n: &str| render(m, &fonts(), 1.0).0.save_png(format!("{dir}/{n}.png")).unwrap();
        save(&m, "1-quay");
        m.recording = Recording::Paused(754);
        m.settings.mic = true;
        m.settings.fps = 30;
        m.record_note = "Đã chụp Anh_2026-12-23_19-50-02.png".into();
        save(&m, "2-dang-quay");
        m.recording = Recording::Idle;
        m.page = Page::Clips;
        save(&m, "3-khoanh-khac");
        m.replay = true;
        m.recording = Recording::Running(75);
        m.record_note = "Không lưu được clip: Ổ đĩa đã đầy.".into();
        m.note_is_error = true;
        save(&m, "4-nho-san");
        m.replay = false;
        m.recording = Recording::Idle;
        m.page = Page::Clean;
        m.can_reopen = true;
        m.prepare_note = "RAM trống thêm 1240 MB".into();
        m.focus = Some(Action::ToggleApp(2));
        save(&m, "5-don");
        m.page = Page::Keys;
        m.editing = Some(Command::Shot);
        m.key_taken[4] = true;
        m.settings.keys.0[3] = None;
        save(&m, "6-phim");
        m.page = Page::Settings;
        m.settings.beep = false;
        m.focus = Some(Action::Fps(60));
        m.screens.push(("màn hình 2".into(), (2560, 1440)));
        save(&m, "7-cai-dat");
        m.recording = Recording::Running(75);
        save(&m, "8-cai-dat-khoa");
    }
}
