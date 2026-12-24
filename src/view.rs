//! Vẽ giao diện vào một vùng nhớ ảnh, không phụ thuộc Windows. Mỗi lần vẽ trả về các vùng bấm được.

use crate::catalog::{Advice, AppGroup};
use crate::hotkeys::{Command, COUNT};
use crate::settings::{output_size, Auto, Settings, BITRATES, CLIPS, FPS, PRESETS, SPLITS};
use ab_glyph::{Font, FontArc, GlyphId, PxScale, ScaleFont};
use tiny_skia::{Color, FillRule, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};

pub const WIDTH: f32 = 880.0;
pub const HEIGHT: f32 = 600.0;
const ROW: f32 = 34.0;
/// Vùng nội dung bên phải thanh mục lục.
const X: f32 = 200.0;
const W: f32 = 664.0;
const LIST: Rect = Rect { x: 212.0, y: 112.0, w: 640.0, h: 408.0 };

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Record,
    Clips,
    Clean,
    Keys,
    Settings,
}

const PAGES: [(Page, &str); 5] =
    [(Page::Record, "Quay"), (Page::Clips, "Khoảnh khắc"), (Page::Clean, "Dọn RAM"), (Page::Keys, "Phím tắt"), (Page::Settings, "Cài đặt")];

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
    Cursor(bool),
    Beep(bool),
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
}

impl Model {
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

const BG: u32 = 0x101317;
const PANEL: u32 = 0x181D23;
const RAISED: u32 = 0x242B33;
const HOVER: u32 = 0x2E3741;
const TEXT: u32 = 0xE8EBEF;
const DIM: u32 = 0x97A1AD;
const GREEN: u32 = 0x4CC38A;
const AMBER: u32 = 0xE5A84B;
const RED: u32 = 0xE5484D;
const OFF: u32 = 0x5C6570;
const GREEN_OFF: u32 = 0x3A5A4B;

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

    fn check_mark(&mut self, r: Rect) {
        let mut p = PathBuilder::new();
        p.move_to(r.x + r.w * 0.25, r.y + r.h * 0.52);
        p.line_to(r.x + r.w * 0.44, r.y + r.h * 0.7);
        p.line_to(r.x + r.w * 0.76, r.y + r.h * 0.32);
        let mut paint = Paint::default();
        paint.set_color(color(BG));
        let stroke = Stroke { width: 2.0, ..Default::default() };
        self.map.stroke_path(&p.finish().unwrap(), &paint, &stroke, Transform::from_scale(self.scale, self.scale), None);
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
        let mut cut: Vec<char> = t.chars().collect();
        while !cut.is_empty() {
            cut.pop();
            let short: String = cut.iter().collect::<String>().trim_end().to_string() + "…";
            if self.width(&short, s) <= max {
                return self.text(x, y, &short, s);
            }
        }
    }

    fn button(&mut self, r: Rect, label: &str, action: Action, enabled: bool) {
        let hot = enabled && self.hover == Some(action);
        self.fill(r, 6.0, if hot { HOVER } else { RAISED });
        self.text_center(r, label, style(13.0, if enabled { TEXT } else { OFF }));
        if enabled {
            self.hits.push((r, action));
        }
    }

    fn segments(&mut self, x: f32, y: f32, w: f32, options: &[(String, Action, bool)], enabled: bool) {
        let r = Rect { x, y, w, h: 32.0 };
        self.fill(r, 7.0, RAISED);
        let each = w / options.len() as f32;
        for (i, (label, action, on)) in options.iter().enumerate() {
            let s = Rect { x: x + i as f32 * each, y, w: each, h: 32.0 };
            let inner = Rect { x: s.x + 3.0, y: s.y + 3.0, w: s.w - 6.0, h: s.h - 6.0 };
            if *on {
                self.fill(inner, 5.0, if enabled { GREEN } else { GREEN_OFF });
                self.text_center(s, label, bold(13.0, BG));
            } else {
                if enabled && self.hover == Some(*action) {
                    self.fill(inner, 5.0, HOVER);
                }
                self.text_center(s, label, style(13.0, if enabled { TEXT } else { DIM }));
            }
            if enabled {
                self.hits.push((s, *action));
            }
        }
    }

    fn meter(&mut self, y: f32, label: &str, (used, total): (u64, u64)) {
        let (x, w) = (20.0, 152.0);
        let share = if total == 0 { 0.0 } else { (used as f32 / total as f32).min(1.0) };
        self.text(x, y, label, bold(12.5, TEXT));
        self.text_right(x + w, y, &format!("{} / {} GB", gb(used), gb(total)), style(12.0, DIM));
        self.fill(Rect { x, y: y + 13.0, w, h: 5.0 }, 2.5, RAISED);
        let c = if share > 0.85 { RED } else if share > 0.7 { AMBER } else { GREEN };
        self.fill(Rect { x, y: y + 13.0, w: w * share, h: 5.0 }, 2.5, c);
    }

    fn card(&mut self, y: f32, h: f32) {
        self.fill(Rect { x: X, y, w: W, h }, 10.0, PANEL);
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
    let map = Pixmap::new((WIDTH * scale).round() as u32, (HEIGHT * scale).round() as u32).unwrap();
    let mut c = Canvas { map, scale, fonts, clip: None, hits: vec![], hover: m.hover };
    c.map.fill(color(BG));
    navigation(&mut c, m);
    match m.page {
        Page::Record => record_page(&mut c, m),
        Page::Clips => clips_page(&mut c, m),
        Page::Clean => clean_page(&mut c, m),
        Page::Keys => keys_page(&mut c, m),
        Page::Settings => settings_page(&mut c, m),
    }
    (c.map, c.hits)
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

fn navigation(c: &mut Canvas, m: &Model) {
    c.text(20.0, 40.0, "Quay màn hình", bold(17.0, TEXT));
    for (i, (page, name)) in PAGES.into_iter().enumerate() {
        let r = Rect { x: 12.0, y: 76.0 + i as f32 * 44.0, w: 172.0, h: 38.0 };
        let (on, hot) = (m.page == page, m.hover == Some(Action::Go(page)));
        if on || hot {
            c.fill(r, 7.0, if on { RAISED } else { PANEL });
        }
        c.text(r.x + 14.0, r.y + 19.0, name, if on { bold(14.0, TEXT) } else { style(14.0, DIM) });
        c.hits.push((r, Action::Go(page)));
    }
    if m.active() {
        let (label, tone) = match m.recording {
            _ if m.replay => ("Đang nhớ sẵn".to_string(), GREEN),
            Recording::Paused(t) => (time(t), AMBER),
            Recording::Running(t) => (time(t), RED),
            _ => (time(0), RED),
        };
        c.fill(Rect { x: 20.0, y: 315.0, w: 10.0, h: 10.0 }, 5.0, tone);
        c.text(38.0, 320.0, &label, bold(13.0, TEXT));
    }
    c.meter(506.0, "RAM", m.ram);
    c.meter(552.0, "VRAM", m.vram);
}

/// 30 giây, 2 phút
fn length(seconds: u32) -> String {
    if seconds > 60 { format!("{} phút", seconds / 60) } else { format!("{seconds} giây") }
}

fn record_page(c: &mut Canvas, m: &Model) {
    let s = &m.settings;
    let key = |k| s.keys.name(k);
    c.card(16.0, 236.0);
    let left = X + 24.0;
    let idle = m.recording == Recording::Idle;
    let summary = format!("{}, {} hình mỗi giây, khoảng {}", dims(m, s.half), s.fps, per_hour(s.bitrate));
    let (title, sub, main, enabled) = match m.recording {
        Recording::Idle => ("Sẵn sàng quay".to_string(), summary, "Bắt đầu quay", true),
        Recording::Opening => ("Đang mở…".into(), summary, "Đang mở…", false),
        Recording::Running(_) if m.replay => (
            "Đang nhớ sẵn".into(),
            format!("Giữ {} gần nhất. {} để lưu thành clip.", length(s.clip), key(Command::Clip)),
            "Bắt đầu quay",
            true,
        ),
        Recording::Running(t) => (time(t), "Đang quay".into(), "Dừng và lưu", true),
        Recording::Paused(t) => (time(t), "Đang tạm dừng, phần này không có trong video".into(), "Dừng và lưu", true),
        Recording::Finishing if m.replay => ("Đang tắt nhớ sẵn…".into(), String::new(), "Đang tắt…", false),
        Recording::Finishing => ("Đang lưu file…".into(), String::new(), "Đang lưu…", false),
    };
    c.text(left, 50.0, &title, bold(24.0, TEXT));
    c.text(left, 80.0, &sub, style(13.0, if matches!(m.recording, Recording::Paused(_)) { AMBER } else { DIM }));

    let r = Rect { x: left, y: 102.0, w: 616.0, h: 50.0 };
    let action = Action::Run(Command::Record);
    c.fill(r, 8.0, if !enabled { RAISED } else if m.hover == Some(action) { 0xF2666A } else { RED });
    let tone = if enabled { 0xFFFFFF } else { DIM };
    c.text_center(r, main, bold(16.0, tone));
    c.text_right(r.x + r.w - 18.0, r.y + 25.0, &key(Command::Record), style(13.0, tone));
    if enabled {
        c.hits.push((r, action));
    }
    let paused = matches!(m.recording, Recording::Paused(_));
    let buttons = [
        (Command::Pause, if paused { "Quay tiếp" } else { "Tạm dừng" }, m.active() && !m.replay),
        (Command::Shot, "Chụp ảnh", idle || m.active()),
        (Command::Mark, "Đánh dấu", m.active() && !m.replay),
        (Command::Clip, "Lưu clip", m.active()),
        (Command::Mic, if m.muted { "Bật micro" } else { "Tắt micro" }, m.active() && s.mic),
    ];
    for (i, (command, label, on)) in buttons.into_iter().enumerate() {
        let r = Rect { x: left + i as f32 * 124.0, y: 162.0, w: 120.0, h: 48.0 };
        c.button(r, "", Action::Run(command), on);
        let tone = if on { TEXT } else { OFF };
        c.text_center(Rect { h: 28.0, ..r }, label, style(13.5, tone));
        c.text_center(Rect { y: r.y + 21.0, h: 24.0, ..r }, &key(command), style(11.5, if on { DIM } else { OFF }));
    }
    let tone = if m.note_is_error { AMBER } else { GREEN };
    c.text_fit(left, 231.0, &m.record_note, 616.0, style(12.5, tone));

    c.card(264.0, 158.0);
    c.text(left, 290.0, "Kiểu quay", bold(15.0, TEXT));
    if s.preset().is_none() {
        c.text(left + 84.0, 290.0, "Đang dùng cài đặt riêng của bạn", style(12.5, DIM));
    }
    for (i, name) in ["Nhẹ máy", "Cân bằng", "Nét nhất"].into_iter().enumerate() {
        let (half, fps, bitrate, _) = PRESETS[i];
        let r = Rect { x: left + i as f32 * 208.0, y: 312.0, w: 200.0, h: 94.0 };
        let on = s.preset() == Some(i);
        let hot = idle && m.hover == Some(Action::Preset(i));
        c.fill(r, 8.0, if on { if idle { GREEN } else { GREEN_OFF } } else { RAISED });
        let inner = Rect { x: r.x + 2.0, y: r.y + 2.0, w: r.w - 4.0, h: r.h - 4.0 };
        c.fill(inner, 6.5, if hot { HOVER } else if on { 0x1F2F2A } else { RAISED });
        c.text(r.x + 16.0, r.y + 23.0, name, bold(14.5, if idle { TEXT } else { DIM }));
        c.text(r.x + 16.0, r.y + 48.0, &format!("{}, {fps} hình/giây", dims(m, half)), style(12.5, DIM));
        c.text(r.x + 16.0, r.y + 70.0, &format!("Khoảng {}", per_hour(bitrate)), style(12.5, DIM));
        if idle {
            c.hits.push((r, Action::Preset(i)));
        }
    }

    c.card(434.0, 150.0);
    c.text(left, 460.0, "Âm thanh", bold(15.0, TEXT));
    c.segments(left, 480.0, 296.0, &[
        ("Tiếng máy".into(), Action::Mic(false), !s.mic),
        ("Tiếng máy và micro".into(), Action::Mic(true), s.mic),
    ], idle);
    c.text(left, 536.0, "Tiếng máy gồm cả game và Discord.", style(12.5, DIM));
    let x = left + 328.0;
    c.text(x, 460.0, "Lưu vào", bold(15.0, TEXT));
    c.text_fit(x, 496.0, &s.folder, 288.0, style(13.5, TEXT));
    c.button(Rect { x, y: 518.0, w: 140.0, h: 32.0 }, "Mở thư mục", Action::OpenFolder, true);
    c.button(Rect { x: x + 148.0, y: 518.0, w: 140.0, h: 32.0 }, "Đổi thư mục", Action::ChangeFolder, idle);
}

fn clips_page(c: &mut Canvas, m: &Model) {
    let s = &m.settings;
    let left = X + 24.0;
    let idle = m.recording == Recording::Idle;
    let key = s.keys.name(Command::Clip);

    c.card(16.0, 250.0);
    c.text(left, 44.0, "Lưu lại đoạn vừa rồi", bold(17.0, TEXT));
    c.text(left, 72.0, "Bật nhớ sẵn rồi cứ chơi. App chỉ giữ phần gần nhất, không quay cả trận.", style(13.0, DIM));
    c.text(left, 92.0, &format!("Có pha hay thì bấm {key}, đoạn vừa rồi được lưu thành clip."), style(13.0, DIM));
    let r = Rect { x: left, y: 114.0, w: 616.0, h: 46.0 };
    let on = m.replay && !idle;
    let enabled = idle || (on && m.active());
    let hot = m.hover == Some(Action::Replay);
    let (label, back, tone) = match (enabled, on) {
        (false, true) => ("Đang chuyển…", RAISED, DIM),
        (false, false) => ("Đang quay video", RAISED, DIM),
        (true, true) => ("Tắt nhớ sẵn", if hot { HOVER } else { RAISED }, TEXT),
        (true, false) => ("Bật nhớ sẵn", if hot { 0x5FD39B } else { GREEN }, BG),
    };
    c.fill(r, 8.0, back);
    c.text_center(r, label, bold(15.0, tone));
    if enabled {
        c.hits.push((r, Action::Replay));
    }
    c.text(left, 194.0, "Độ dài clip", style(14.0, TEXT));
    c.text(left, 216.0, "Có thể dài hơn tối đa 2 giây", style(12.5, DIM));
    let lengths: Vec<_> = CLIPS.iter().map(|&v| (length(v), Action::ClipLength(v), s.clip == v)).collect();
    c.segments(left + 326.0, 188.0, 290.0, &lengths, idle);
    let tone = if m.note_is_error { AMBER } else { GREEN };
    c.text_fit(left, 246.0, &m.record_note, 616.0, style(12.5, tone));

    c.card(278.0, 112.0);
    c.text(left, 304.0, "Tự bật khi vào Delta Force", bold(15.0, TEXT));
    c.text(left, 328.0, "Thoát game thì tự dừng. App cần đang mở, thu nhỏ xuống khay cũng được.", style(12.5, DIM));
    c.segments(left, 344.0, 616.0, &[
        ("Không".into(), Action::Auto(Auto::Off), s.auto == Auto::Off),
        ("Nhớ sẵn".into(), Action::Auto(Auto::Replay), s.auto == Auto::Replay),
        ("Quay cả trận".into(), Action::Auto(Auto::Record), s.auto == Auto::Record),
    ], true);

    c.card(402.0, 182.0);
    c.text(left, 428.0, "Cần biết", bold(15.0, TEXT));
    let size = s.bitrate as f32 / 8.0 * s.clip as f32;
    let notes = [
        format!("Mỗi clip khoảng {size:.0} MB, lưu cùng thư mục với video."),
        format!("Khi đang quay video, {key} cũng cắt được clip. Clip có sau khi bạn dừng quay."),
        "Nhớ sẵn ghi tạm lên ổ đĩa thay vì giữ trong RAM. Phần tạm thường dưới 3 GB và tự xóa.".to_string(),
        "Bấm nút quay khi đang nhớ sẵn thì app chuyển sang quay video.".to_string(),
    ];
    for (i, t) in notes.iter().enumerate() {
        c.text_fit(left, 458.0 + i as f32 * 27.0, t, 616.0, style(13.0, DIM));
    }
}

fn clean_page(c: &mut Canvas, m: &Model) {
    // Danh sách vẽ trước, rồi phần trên và dưới che lên để cắt dòng cuộn dở.
    c.card(16.0, 568.0);
    c.clip = Some(LIST);
    for (i, a) in m.apps.iter().enumerate() {
        let r = Rect { x: LIST.x, y: LIST.y + i as f32 * ROW - m.scroll, w: LIST.w, h: ROW };
        if r.y + r.h <= LIST.y || r.y >= LIST.y + LIST.h {
            continue;
        }
        if m.hover == Some(Action::ToggleApp(i)) && !m.busy {
            c.fill(r, 6.0, RAISED);
        }
        let mid = r.y + r.h / 2.0;
        let check = Rect { x: r.x + 12.0, y: mid - 8.0, w: 16.0, h: 16.0 };
        if a.close {
            c.fill(check, 4.0, GREEN);
            c.check_mark(check);
        } else {
            c.fill(check, 4.0, 0x55606C);
            c.fill(Rect { x: check.x + 1.5, y: check.y + 1.5, w: 13.0, h: 13.0 }, 3.0, PANEL);
        }
        c.text_fit(r.x + 40.0, mid, &a.name, 230.0, style(13.5, TEXT));
        let (label, tone) = match a.advice {
            Advice::Close => (format!("Nên tắt: {}", a.reason), AMBER),
            Advice::Keep => (format!("Nên giữ: {}", a.reason), GREEN),
            Advice::Neutral => (String::new(), DIM),
        };
        c.text_fit(r.x + 286.0, mid, &label, 200.0, style(12.5, tone));
        c.text_right(r.x + 554.0, mid, &size(a.ram), style(13.0, TEXT));
        c.text_right(r.x + 624.0, mid, &size(a.vram), style(13.0, if a.vram >> 20 >= 100 { AMBER } else { DIM }));
        let (top, bottom) = (r.y.max(LIST.y), (r.y + r.h).min(LIST.y + LIST.h));
        if !m.busy {
            c.hits.push((Rect { y: top, h: bottom - top, ..r }, Action::ToggleApp(i)));
        }
    }
    c.clip = None;
    c.fill(Rect { x: X, y: 16.0, w: W, h: 40.0 }, 10.0, PANEL);
    c.fill(Rect { x: X, y: 40.0, w: W, h: LIST.y - 40.0 }, 0.0, PANEL);
    c.fill(Rect { x: X, y: LIST.y + LIST.h, w: W, h: 64.0 }, 10.0, PANEL);
    c.fill(Rect { x: X, y: LIST.y + LIST.h, w: W, h: 20.0 }, 0.0, PANEL);

    let left = X + 24.0;
    c.text(left, 42.0, "Dọn RAM trước khi vào game", bold(15.0, TEXT));
    c.text(left, 66.0, "Tick app muốn tắt. App không tick vẫn chạy bình thường.", style(12.5, DIM));
    c.text_right(LIST.x + 554.0, 98.0, "RAM", style(12.0, DIM));
    c.text_right(LIST.x + 624.0, 98.0, "VRAM", style(12.0, DIM));
    if m.apps.is_empty() {
        c.text(left, 134.0, "Đang quét các app đang chạy…", style(13.0, DIM));
    }
    let max = m.max_scroll();
    if max > 0.0 {
        let h = LIST.h * LIST.h / (LIST.h + max);
        c.fill(Rect { x: 855.0, y: LIST.y + (LIST.h - h) * m.scroll / max, w: 4.0, h }, 2.0, 0x3A434E);
    }

    let (n, ram) = m.chosen();
    let label = if n == 0 { "Dọn RAM".to_string() } else { format!("Tắt {n} app ({}) và dọn RAM", size(ram)) };
    let main = Rect { x: left, y: 534.0, w: 264.0, h: 34.0 };
    c.fill(main, 6.0, if m.busy { RAISED } else if m.hover == Some(Action::Prepare) { 0x5FD39B } else { GREEN });
    c.text_center(main, if m.busy { "Đang dọn…" } else { &label }, bold(13.0, if m.busy { DIM } else { BG }));
    if !m.busy {
        c.hits.push((main, Action::Prepare));
    }
    c.button(Rect { x: left + 272.0, y: 534.0, w: 84.0, h: 34.0 }, "Quét lại", Action::Rescan, !m.busy);
    if m.can_reopen {
        c.button(Rect { x: left + 364.0, y: 534.0, w: 142.0, h: 34.0 }, "Mở lại app đã tắt", Action::Reopen, !m.busy);
        c.text_fit(left + 516.0, 551.0, &m.prepare_note, 110.0, style(12.5, GREEN));
    } else {
        c.text_fit(left + 372.0, 551.0, &m.prepare_note, 240.0, style(12.5, GREEN));
    }
}

fn keys_page(c: &mut Canvas, m: &Model) {
    c.card(16.0, 568.0);
    let left = X + 24.0;
    c.text(left, 42.0, "Phím tắt", bold(15.0, TEXT));
    c.text(left, 66.0, "Bấm vào ô phím rồi nhấn tổ hợp mới. Esc để hủy, Backspace để bỏ trống.", style(12.5, DIM));
    for (i, command) in Command::ALL.into_iter().enumerate() {
        let y = 88.0 + i as f32 * 63.0;
        c.fill(Rect { x: left, y, w: 616.0, h: 1.0 }, 0.0, RAISED);
        c.text(left, y + 21.0, command.title(), style(14.5, TEXT));
        let editing = m.editing == Some(command);
        if m.key_taken[command as usize] && !editing {
            c.text(left, y + 43.0, "App khác đang giữ phím này, hãy chọn phím khác", style(12.5, AMBER));
        } else {
            c.text(left, y + 43.0, command.hint(), style(12.5, DIM));
        }
        let r = Rect { x: left + 416.0, y: y + 12.0, w: 200.0, h: 40.0 };
        let action = Action::EditKey(command);
        if editing {
            c.fill(r, 7.0, GREEN);
            c.fill(Rect { x: r.x + 2.0, y: r.y + 2.0, w: r.w - 4.0, h: r.h - 4.0 }, 5.5, PANEL);
            c.text_center(r, "Nhấn phím mới…", style(13.5, GREEN));
        } else {
            c.fill(r, 7.0, if m.hover == Some(action) { HOVER } else { RAISED });
            let set = m.settings.keys.get(command).is_some();
            c.text_center(r, &m.settings.keys.name(command), if set { bold(14.0, TEXT) } else { style(13.5, DIM) });
        }
        c.hits.push((r, action));
    }
    c.fill(Rect { x: left, y: 466.0, w: 616.0, h: 1.0 }, 0.0, RAISED);
    c.button(Rect { x: left, y: 482.0, w: 170.0, h: 34.0 }, "Về phím mặc định", Action::ResetKeys, true);
    let (note, tone) = if m.key_note.is_empty() {
        ("Phím đã đặt ở đây sẽ không còn tác dụng trong game, nên hãy chọn phím mà game không dùng.", DIM)
    } else {
        (m.key_note.as_str(), AMBER)
    };
    wrap(c, left, 538.0, note, 616.0, style(12.5, tone));
}

fn settings_page(c: &mut Canvas, m: &Model) {
    let s = &m.settings;
    let idle = m.recording == Recording::Idle;
    c.card(16.0, 568.0);
    let left = X + 24.0;
    c.text(left, 42.0, "Cài đặt", bold(15.0, TEXT));
    if !idle {
        c.text(left + 70.0, 42.0, "Dừng quay để đổi các mục này", style(12.5, AMBER));
    }
    let mut y = 64.0;
    let mut row = |c: &mut Canvas, title: &str, hint: &str, options: &[(String, Action, bool)], on: bool| {
        c.fill(Rect { x: left, y, w: 616.0, h: 1.0 }, 0.0, RAISED);
        c.text(left, y + 21.0, title, style(14.0, TEXT));
        c.text(left, y + 43.0, hint, style(12.5, DIM));
        c.segments(left + 326.0, y + 15.0, 290.0, options, on);
        y += 63.0;
    };
    let choice = |a: &str, x: Action, b: &str, z: Action, first: bool| vec![(a.to_string(), x, first), (b.to_string(), z, !first)];

    if m.native().1 > 720 {
        row(c, "Kích thước video", "Game 4:3 được kéo giãn đầy khung", &[
            (dims(m, false), Action::Half(false), !s.half),
            (dims(m, true), Action::Half(true), s.half),
        ], idle);
    }
    let fps: Vec<_> = FPS.iter().map(|&f| (f.to_string(), Action::Fps(f), s.fps == f)).collect();
    row(c, "Số hình mỗi giây", "30 thì file nhỏ và nhẹ GPU hơn", &fps, idle);
    let rates: Vec<_> = BITRATES.iter().zip(["Nhẹ", "Vừa", "Nét"]).map(|(&b, n)| (n.to_string(), Action::Bitrate(b), s.bitrate == b)).collect();
    row(c, "Chất lượng", &format!("Khoảng {}", per_hour(s.bitrate)), &rates, idle);
    row(c, "Định dạng", "HEVC nét hơn, H.264 dễ mở và dựng hơn", &choice("H.264", Action::Hevc(false), "HEVC", Action::Hevc(true), !s.hevc), idle);
    let splits: Vec<_> = SPLITS
        .iter()
        .map(|&v| (if v == 0 { "Không".to_string() } else { format!("{v} phút") }, Action::Split(v), s.split == v))
        .collect();
    row(c, "Tự chia file", "Mất điện thì chỉ hỏng phần đang quay", &splits, idle);
    row(c, "Con trỏ chuột trong video", "Trong trận con trỏ thường tự ẩn", &choice("Hiện", Action::Cursor(true), "Ẩn", Action::Cursor(false), s.cursor), idle);
    row(c, "Tiếng báo khi bấm phím tắt", "Tiếng này có thể lọt nhẹ vào video", &choice("Bật", Action::Beep(true), "Tắt", Action::Beep(false), s.beep), true);
    if m.screens.len() > 1 {
        let name = m.screens.get(s.screen).map_or("", |v| &v.0);
        row(c, "Màn hình cần quay", "Bấm để chuyển sang màn hình khác", &[(name.to_string(), Action::NextScreen, false)], idle);
    }
}

/// Tối đa hai dòng.
fn wrap(c: &mut Canvas, x: f32, y: f32, t: &str, max: f32, s: Style) {
    if c.width(t, s) <= max {
        return c.text(x, y, t, s);
    }
    let words: Vec<&str> = t.split(' ').collect();
    let mut n = words.len();
    while n > 1 && c.width(&words[..n].join(" "), s) > max {
        n -= 1;
    }
    c.text_fit(x, y, &words[..n].join(" "), max, s);
    c.text_fit(x, y + 18.0, &words[n..].join(" "), max, s);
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
        recording: Recording::Idle, scroll: 0.0, hover: None,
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
        for (page, _) in PAGES {
            for recording in [Recording::Idle, Recording::Running(5), Recording::Paused(5)] {
                m.page = page;
                m.recording = recording;
                m.settings.mic = true;
                m.scroll_by(1e9);
                let (map, hits) = render(&m, &fonts(), 1.25);
                assert_eq!((map.width(), map.height()), (1100, 750));
                for (r, a) in &hits {
                    assert!(r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= WIDTH && r.y + r.h <= HEIGHT, "{a:?} {r:?}");
                    let first = hits.iter().find(|(o, _)| o.contains(r.x + r.w / 2.0, r.y + r.h / 2.0)).unwrap();
                    assert_eq!(first.1, *a, "nút bị che");
                }
                seen.extend(hits.into_iter().map(|h| h.1));
            }
        }
        let mut want = vec![
            Action::Prepare, Action::Rescan, Action::Reopen, Action::ChangeFolder, Action::OpenFolder, Action::Mic(true),
            Action::Half(true), Action::Split(15), Action::Cursor(false), Action::Beep(false), Action::NextScreen,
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
        m.page = Page::Clips;
        m.replay = true;
        m.recording = Recording::Running(75);
        m.record_note = "Đã lưu Clip_2026-12-24_22-50-02.mp4".into();
        save(&m, "6-khoanh-khac");
        m.page = Page::Record;
        save(&m, "7-nho-san");
        m.replay = false;
        m.page = Page::Clean;
        save(&m, "3-don");
        m.page = Page::Keys;
        m.editing = Some(Command::Shot);
        m.key_taken[4] = true;
        save(&m, "4-phim");
        m.page = Page::Settings;
        m.recording = Recording::Idle;
        m.screens.push(("màn hình 2".into(), (2560, 1440)));
        save(&m, "5-cai-dat");
    }
}
