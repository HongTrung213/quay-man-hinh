//! Cửa sổ chính, khay hệ thống, phím tắt, và nối giao diện với phần quay.

mod apps;
mod audio;
mod clip;
mod encoder;
mod pointer;
mod recorder;
mod screen;
mod selftest;
mod system;

use crate::catalog::{Advice, AppGroup};
use crate::hotkeys::{is_modifier, Command, Hotkey, Hotkeys, ALT, CTRL, SHIFT};
use crate::settings::{output_size, Auto, Settings};
use crate::view::{self, Action, Fonts, Model, Page, Recording, Rect};
use ab_glyph::FontArc;
use recorder::{Event, Job, Recorder, Report};
use std::cell::RefCell;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Diagnostics::Debug::Beep;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const TITLE: PCWSTR = w!("Quay màn hình");
const CLASS: PCWSTR = w!("QuayManHinhWindow");
const WM_WORK: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
const WM_SHOW: u32 = WM_APP + 3;
const TIMER: usize = 1;
/// Đợi phần khởi động dùng xong bộ nhớ tạm rồi mới trả RAM cho Windows.
const TRIM_AFTER: u64 = 5;
const MENU_SHOW: usize = 1;
const MENU_RECORD: usize = 2;
const MENU_EXIT: usize = 3;
const MIN_FREE: u64 = 2 << 30;
const MAX_RESTARTS: u32 = 5;
/// Giây giữa hai lần xem game đã mở hay thoát chưa.
const GAME_CHECK: u32 = 3;
/// Thư mục con chứa file tạm khi nhớ sẵn.
const REPLAY_FOLDER: &str = "NhoSan_tam";

/// Việc chạy ở thread khác báo về thread giao diện.
enum Work {
    Scanned(Vec<AppGroup>),
    /// Các app chưa chịu đóng sau khi được yêu cầu nhẹ nhàng.
    StillOpen(Vec<AppGroup>, Prepare),
    Prepared(Vec<AppGroup>, Prepare),
    Recorder(Event),
    /// Tên file ảnh, hoặc lý do lỗi.
    Shot(Result<String, String>),
}

struct Prepare {
    selected: Vec<AppGroup>,
    background: Vec<AppGroup>,
    ram_before: u64,
}

struct App {
    hwnd: HWND,
    model: Model,
    /// Chỉ nạp khi cửa sổ hiện, để lúc quay không tốn RAM.
    fonts: Option<Fonts>,
    scale: f32,
    hits: Vec<(Rect, Action)>,
    closed: Vec<(String, String)>,
    recorder: Option<Recorder>,
    trimmed: bool,
    restarts: u32,
    stopping: bool,
    exit_after: bool,
    /// Đang nhớ sẵn mà bấm quay: dừng xong thì quay video ngay.
    record_next: bool,
    game: GameWatch,
    path: String,
    icons: (HICON, HICON),
    tx: Sender<Work>,
    rx: Receiver<Work>,
}

/// Theo dõi game mở và thoát để tự bật, tự dừng.
#[derive(Default)]
struct GameWatch {
    ticks: u32,
    playing: bool,
    /// Lần chạy hiện tại do app tự bật, nên cũng tự dừng.
    started: bool,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Các hộp thoại bơm thông điệp lồng nhau, nên không được giữ App khi mở chúng.
/// Vì vậy mọi bước cần hộp thoại được trả ra ngoài dưới dạng `After`.
enum After {
    Nothing,
    AskKill(Vec<AppGroup>, Prepare),
    PickFolder,
    Close,
    Menu,
}

fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

pub fn main() {
    let args: Vec<String> = std::env::args().collect();
    unsafe {
        _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    if args.get(1).map(String::as_str) == Some("--test") {
        std::process::exit(selftest::run(&args[2..]));
    }
    unsafe {
        let _single = CreateMutexW(None, false, w!("QuayManHinh_SingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(h) = FindWindowW(CLASS, None) {
                _ = PostMessageW(h, WM_SHOW, WPARAM(0), LPARAM(0));
            }
            return;
        }
        _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if let Err(e) = run() {
            MessageBoxW(None, &HSTRING::from(format!("Không mở được app: {}", e.message())), TITLE, MB_ICONERROR);
        }
    }
}

fn load_settings() -> Settings {
    let text = std::fs::read_to_string(system::data_folder() + r"\settings.txt").unwrap_or_default();
    Settings::parse(&text, system::default_output())
}

fn load_fonts() -> Option<Fonts> {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into()) + r"\Fonts\";
    let font = |names: &[&str]| {
        names.iter().find_map(|n| FontArc::try_from_vec(std::fs::read(dir.clone() + n).ok()?).ok())
    };
    Some(Fonts { regular: font(&["segoeui.ttf", "arial.ttf"])?, bold: font(&["seguisb.ttf", "segoeuib.ttf", "arialbd.ttf"])? })
}

unsafe fn run() -> windows::core::Result<()> {
    let instance: HINSTANCE = GetModuleHandleW(None)?.into();
    let icons = (dot_icon(0x97A1AD), dot_icon(0xE5484D));
    RegisterClassExW(&WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        hIcon: icons.0,
        lpszClassName: CLASS,
        ..Default::default()
    });
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0), CLASS, TITLE, style, CW_USEDEFAULT, CW_USEDEFAULT, 100, 100, None, None, instance, None,
    )?;
    dark_title_bar(hwnd);

    let settings = load_settings();
    let gpu = system::gpu();
    let (tx, rx) = channel();
    let fonts = load_fonts();
    if fonts.is_none() {
        return Err(ERROR_FILE_NOT_FOUND.into());
    }
    let mut model = view::sample();
    model.apps.clear();
    model.settings = settings;
    model.gpu = gpu.name;
    model.vram = (0, gpu.vram);
    model.screens = gpu.screens;
    if model.settings.screen >= model.screens.len() {
        model.settings.screen = 0;
    }
    let app = App {
        hwnd, model, fonts, scale: 1.0, hits: vec![], closed: vec![], recorder: None, trimmed: false, restarts: 0,
        stopping: false, exit_after: false, record_next: false, game: GameWatch::default(), path: String::new(), icons, tx, rx,
    };
    APP.with(|a| *a.borrow_mut() = Some(app));
    fit_window(hwnd, GetDpiForWindow(hwnd), None);

    with(|a| {
        a.bind_keys();
        a.tray(NIM_ADD);
        a.refresh_meters();
        a.rescan();
    });
    _ = ShowWindow(hwnd, SW_SHOW);
    SetTimer(hwnd, TIMER, 1000, None);

    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    Ok(())
}

unsafe fn dark_title_bar(hwnd: HWND) {
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(hwnd: HWND, attribute: u32, value: *const i32, size: u32) -> i32;
    }
    DwmSetWindowAttribute(hwnd, 20, &1, 4); // DWMWA_USE_IMMERSIVE_DARK_MODE
    // DWMWA_TRANSITIONS_FORCEDISABLED: ẩn là biến mất ngay, không mờ dần vào đầu video.
    DwmSetWindowAttribute(hwnd, 3, &1, 4);
}

/// Đặt cỡ cửa sổ theo DPI, thu nhỏ nếu màn hình không đủ cao. Mặc định đặt giữa màn hình.
unsafe fn fit_window(hwnd: HWND, dpi: u32, at: Option<(i32, i32)>) {
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info);
    let work = info.rcWork;
    let mut frame = RECT::default();
    let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32);
    _ = AdjustWindowRectExForDpi(&mut frame, style, false, WINDOW_EX_STYLE(0), dpi);
    let (fw, fh) = (frame.right - frame.left, frame.bottom - frame.top);
    let scale = (dpi as f32 / 96.0)
        .min((work.right - work.left - fw) as f32 / view::WIDTH)
        .min((work.bottom - work.top - fh) as f32 / view::HEIGHT)
        .max(0.5);
    let (w, h) = ((view::WIDTH * scale).round() as i32 + fw, (view::HEIGHT * scale).round() as i32 + fh);
    let (x, y) = at.unwrap_or(((work.left + work.right - w) / 2, (work.top + work.bottom - h) / 2));
    with(|a| a.scale = scale);
    _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    _ = InvalidateRect(hwnd, None, false);
}

fn dot_icon(rgb: u32) -> HICON {
    const N: i32 = 32;
    let mut px = vec![0u8; (N * N * 4) as usize];
    for y in 0..N {
        for x in 0..N {
            let d = ((x as f32 - 15.5).powi(2) + (y as f32 - 15.5).powi(2)).sqrt();
            let i = ((y * N + x) * 4) as usize;
            px[i] = rgb as u8;
            px[i + 1] = (rgb >> 8) as u8;
            px[i + 2] = (rgb >> 16) as u8;
            px[i + 3] = ((12.5 - d).clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
    let mask = [0u8; (N * N / 8) as usize];
    unsafe { CreateIcon(None, N, N, 1, 32, mask.as_ptr(), px.as_ptr()).unwrap_or_default() }
}

impl App {
    fn redraw(&self) {
        unsafe { _ = InvalidateRect(self.hwnd, None, false) };
    }

    fn visible(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd).as_bool() && !IsIconic(self.hwnd).as_bool() }
    }

    fn tray(&self, what: NOTIFY_ICON_MESSAGE) {
        let recording = matches!(self.model.recording, Recording::Running(_) | Recording::Paused(_)) && !self.model.replay;
        let mut d = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: if recording { self.icons.1 } else { self.icons.0 },
            ..Default::default()
        };
        let tip = if self.model.replay && self.model.recording != Recording::Idle { "Đang nhớ sẵn" } else if recording { "Đang quay màn hình" } else { "Quay màn hình" };
        for (to, from) in d.szTip.iter_mut().zip(tip.encode_utf16()) {
            *to = from;
        }
        unsafe { _ = Shell_NotifyIconW(what, &d) };
    }

    fn refresh_meters(&mut self) {
        self.model.ram = system::ram();
        self.model.vram.0 = system::vram_used();
        self.redraw();
    }

    /// Đăng ký lại mọi phím tắt và ghi nhận phím nào đang bị app khác giữ.
    fn bind_keys(&mut self) {
        self.unbind_keys();
        for c in Command::ALL {
            self.model.key_taken[c as usize] = self.model.settings.keys.get(c).is_some_and(|k| {
                let mut mods = MOD_NOREPEAT;
                for (bit, flag) in [(CTRL, MOD_CONTROL), (ALT, MOD_ALT), (SHIFT, MOD_SHIFT)] {
                    if k.mods & bit != 0 {
                        mods |= flag;
                    }
                }
                unsafe { RegisterHotKey(self.hwnd, c as i32 + 1, mods, k.key as u32).is_err() }
            });
        }
        if self.model.key_taken[Command::Record as usize] {
            self.model.record_note = format!("{} đang bị app khác giữ. Đổi ở mục Phím tắt.", self.model.settings.keys.name(Command::Record));
            self.model.note_is_error = true;
        }
    }

    fn unbind_keys(&self) {
        for c in Command::ALL {
            unsafe { _ = UnregisterHotKey(self.hwnd, c as i32 + 1) };
        }
    }

    fn edit_key(&mut self, c: Command) {
        self.unbind_keys(); // để bấm lại được cả phím đang đặt
        self.model.editing = Some(c);
        self.model.key_note.clear();
        unsafe { _ = SetFocus(self.hwnd) };
    }

    fn stop_editing(&mut self) {
        if self.model.editing.take().is_some() {
            self.bind_keys();
            self.save();
            self.redraw();
        }
    }

    fn key_pressed(&mut self, key: u8) {
        let Some(c) = self.model.editing else { return };
        if is_modifier(key) {
            return;
        }
        let held = |vk: VIRTUAL_KEY| unsafe { GetKeyState(vk.0 as i32) } < 0;
        let mut mods = 0;
        for (vk, bit) in [(VK_CONTROL, CTRL), (VK_MENU, ALT), (VK_SHIFT, SHIFT)] {
            if held(vk) {
                mods |= bit;
            }
        }
        match (mods, key) {
            (0, 0x1B) => self.stop_editing(),
            (0, 0x08) => {
                self.model.settings.keys.0[c as usize] = None;
                self.stop_editing();
            }
            _ => match self.model.settings.keys.set(c, Hotkey { mods, key }) {
                Ok(()) => {
                    self.model.key_note.clear();
                    self.stop_editing();
                }
                Err(why) => self.model.key_note = why,
            },
        }
        self.redraw();
    }

    fn beep(&self, tones: &'static [(u32, u32)]) {
        if self.model.settings.beep {
            play(tones);
        }
    }

    fn note(&mut self, text: impl Into<String>, error: bool) {
        self.model.record_note = text.into();
        self.model.note_is_error = error;
    }

    fn command(&mut self, c: Command) {
        let time = match self.model.recording {
            Recording::Running(t) | Recording::Paused(t) => Some(t),
            _ => None,
        };
        let control = self.recorder.as_ref().map(|r| r.control.clone());
        match (c, control.filter(|_| time.is_some())) {
            (Command::Record, _) => self.toggle_recording(),
            (Command::Pause, Some(control)) if !self.model.replay => {
                let t = time.unwrap_or(0);
                if matches!(self.model.recording, Recording::Paused(_)) {
                    if self.model.settings.beep {
                        unsafe { _ = Beep(880, 70) }; // phát xong rồi mới quay tiếp
                    }
                    control.paused.store(false, Relaxed);
                    self.model.recording = Recording::Running(t);
                } else {
                    control.paused.store(true, Relaxed);
                    self.model.recording = Recording::Paused(t);
                    self.beep(&[(520, 70)]);
                }
                self.tray(NIM_MODIFY);
            }
            (Command::Shot, Some(control)) => {
                control.shot.store(true, Relaxed);
                self.beep(&[(1200, 40)]);
                self.note("Đã chụp ảnh, lưu cùng thư mục với video", false);
            }
            (Command::Shot, None) if self.model.recording == Recording::Idle => {
                let s = &self.model.settings;
                let (folder, screen, native) = (s.folder.clone(), s.screen, self.model.native());
                self.beep(&[(1200, 40)]);
                self.background(move || {
                    let path = recorder::shot_path(&folder);
                    let saved = std::fs::create_dir_all(&folder).map_err(|e| e.to_string());
                    Work::Shot(saved.and_then(|_| recorder::take_shot(screen, native, &path)).map(|_| path))
                });
            }
            (Command::Mic, Some(control)) if self.model.settings.mic => {
                self.model.muted = !self.model.muted;
                control.muted.store(self.model.muted, Relaxed);
                if self.model.muted {
                    self.beep(&[(520, 50)]);
                    self.note("Micro đang tắt", true);
                } else {
                    self.beep(&[(880, 50)]);
                    self.note("Micro đang bật", false);
                }
            }
            (Command::Clip, Some(control)) => {
                control.clip.store(true, Relaxed);
                self.beep(&[(1000, 40)]);
                if self.model.replay {
                    self.note("Đang lưu clip…", false);
                } else {
                    self.note("Đã ghi nhận, clip sẽ có khi bạn dừng quay", false);
                }
            }
            (Command::Mark, Some(control)) if !self.model.replay => {
                control.mark.store(true, Relaxed);
                self.beep(&[(1000, 40)]);
                self.note(format!("Đã đánh dấu ở giây thứ {}", time.unwrap_or(0)), false);
            }
            _ => {}
        }
        self.redraw();
    }

    fn save(&self) {
        let dir = system::data_folder();
        _ = std::fs::create_dir_all(&dir);
        _ = std::fs::write(dir + r"\settings.txt", self.model.settings.serialize());
    }

    /// Chạy việc ở thread khác rồi báo kết quả về cửa sổ.
    fn background(&self, job: impl FnOnce() -> Work + Send + 'static) {
        let (tx, hwnd) = (self.tx.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || post(&tx, hwnd, job()));
    }

    fn rescan(&mut self) {
        self.model.busy = true;
        self.background(|| Work::Scanned(apps::scan()));
        self.redraw();
    }

    fn set_apps(&mut self, mut list: Vec<AppGroup>) {
        for a in &mut list {
            if let Some(&close) = self.model.settings.close.get(&a.process) {
                a.close = close;
            }
        }
        self.model.apps = list;
        self.model.busy = false;
        self.model.scroll_by(0.0);
        self.refresh_meters();
    }

    fn prepare(&mut self) {
        for a in &self.model.apps {
            self.model.settings.close.insert(a.process.clone(), a.close);
        }
        self.save();
        self.model.busy = true;
        let (selected, rest): (Vec<_>, Vec<_>) = self.model.apps.iter().cloned().partition(|a| a.close);
        let p = Prepare {
            background: rest.into_iter().filter(|a| a.advice != Advice::Keep).collect(),
            ram_before: system::ram().0,
            selected,
        };
        self.background(|| {
            let left = if p.selected.is_empty() { vec![] } else { apps::close_gently(p.selected.clone(), Duration::from_secs(6)) };
            if left.is_empty() { finish_prepare(p) } else { Work::StillOpen(left, p) }
        });
        self.redraw();
    }

    fn prepared(&mut self, list: Vec<AppGroup>, p: Prepare) {
        for a in p.selected {
            if !list.iter().any(|n| n.process == a.process) && !self.closed.iter().any(|c| c.0 == a.process) {
                self.closed.push((a.process, a.path));
            }
        }
        self.model.can_reopen = !self.closed.is_empty();
        self.set_apps(list);
        let freed = p.ram_before.saturating_sub(self.model.ram.0) >> 20;
        self.model.prepare_note = format!("RAM trống thêm {freed} MB");
    }

    fn reopen(&mut self) {
        for (_, path) in self.closed.drain(..) {
            unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, None, SW_SHOWMINNOACTIVE) };
        }
        self.model.can_reopen = false;
        self.model.prepare_note.clear();
        self.redraw();
    }

    fn toggle_recording(&mut self) {
        match self.model.recording {
            Recording::Idle => self.begin(false),
            Recording::Finishing => {}
            _ => {
                self.record_next = self.model.replay;
                self.stop();
            }
        }
    }

    fn toggle_replay(&mut self) {
        if self.model.recording == Recording::Idle {
            self.begin(true);
        } else if self.model.replay {
            self.stop();
        }
    }

    fn begin(&mut self, replay: bool) {
        self.model.replay = replay;
        self.game.started = false;
        self.restarts = 0;
        self.model.muted = false;
        // Xác nhận bằng tiếng vì trong game không thấy cửa sổ. Phát xong rồi mới thu tiếng.
        if self.model.settings.beep {
            unsafe { _ = Beep(880, 80) };
        }
        self.start_recording();
        self.redraw();
    }

    fn stop(&mut self) {
        if matches!(self.model.recording, Recording::Idle | Recording::Finishing) {
            return;
        }
        self.stopping = true;
        self.model.recording = Recording::Finishing;
        if let Some(r) = &self.recorder {
            r.stop();
        }
        self.redraw();
    }

    fn watch_game(&mut self) {
        let auto = self.model.settings.auto;
        self.game.ticks += 1;
        if (auto == Auto::Off && !self.game.started) || self.game.ticks % GAME_CHECK != 0 {
            return;
        }
        let playing = apps::playing();
        if playing == self.game.playing {
            return;
        }
        self.game.playing = playing;
        if playing && auto != Auto::Off && self.model.recording == Recording::Idle {
            self.begin(auto == Auto::Replay);
            self.game.started = true;
        } else if !playing && self.game.started {
            self.game.started = false;
            self.stop();
        }
    }

    fn fail(&mut self, message: String) {
        self.model.recording = Recording::Idle;
        self.model.record_note = message;
        self.model.note_is_error = true;
        self.tray(NIM_MODIFY);
        self.redraw();
        // Không bật cửa sổ lên, vì có thể đang ở trong game. Báo bằng ba tiếng trầm.
        play(&[(330, 180), (330, 180), (330, 180)]);
    }

    fn start_recording(&mut self) {
        self.save();
        let s = &self.model.settings;
        if let Err(e) = std::fs::create_dir_all(&s.folder) {
            return self.fail(format!("Không dùng được thư mục lưu: {e}"));
        }
        if system::free_space(&s.folder).is_some_and(|f| f < MIN_FREE) {
            return self.fail("Ổ lưu video còn dưới 2 GB. Hãy đổi thư mục.".into());
        }
        let folder = s.folder.trim_end_matches('\\');
        let path = if self.model.replay {
            let temp = format!(r"{folder}\{REPLAY_FOLDER}");
            if let Err(e) = clear_replay(folder).and_then(|_| std::fs::create_dir_all(&temp)) {
                return self.fail(format!("Không tạo được thư mục tạm: {e}"));
            }
            temp + r"\doan.mp4"
        } else {
            format!(r"{folder}\Quay_{}.mp4", system::timestamp())
        };
        let mut job = make_job(s, self.model.native(), path);
        job.replay = self.model.replay;
        self.path = job.path.clone();
        self.stopping = false;
        self.model.recording = Recording::Opening;
        self.model.record_note.clear();
        let (tx, hwnd) = (self.tx.clone(), self.hwnd.0 as isize);
        self.trimmed = false;
        // Ẩn trước khi lấy hình, để cửa sổ này không lọt vào video.
        unsafe { _ = ShowWindow(self.hwnd, SW_HIDE) };
        self.fonts = None;
        let recorder = Recorder::start(job, move |e| post(&tx, hwnd, Work::Recorder(e)));
        // Tự quay lại sau sự cố thì micro vẫn phải tắt nếu người dùng đã tắt.
        recorder.control.muted.store(self.model.muted, Relaxed);
        self.recorder = Some(recorder);
    }

    fn recorder_event(&mut self, event: Event) -> After {
        match event {
            Event::Started => {
                if self.stopping {
                    return After::Nothing;
                }
                self.model.recording = Recording::Running(0);
                self.tray(NIM_MODIFY);
                apps::trim_pid(std::process::id());
            }
            Event::Clip(result) => match result {
                Ok(path) => {
                    self.note(format!("Đã lưu {}", path.rsplit('\\').next().unwrap_or_default()), false);
                    self.beep(&[(660, 60), (880, 80)]);
                }
                Err(why) => {
                    self.note(format!("Không lưu được clip: {why}"), true);
                    play(&[(330, 180), (330, 180)]);
                }
            },
            Event::Finished(result) => {
                if self.model.replay {
                    _ = clear_replay(&self.model.settings.folder);
                }
                let ran = self.recorder.take().map_or(0, |r| r.control.time.load(Relaxed) / 1000);
                match result {
                    Err(_) if !self.stopping && ran > 3 && self.restarts < MAX_RESTARTS => {
                        self.restarts += 1;
                        self.start_recording();
                        return After::Nothing;
                    }
                    Err(_) if self.stopping && ran == 0 => self.model.recording = Recording::Idle,
                    Err(e) => self.fail(e),
                    Ok(report) if self.model.replay => self.replay_finished(&report),
                    Ok(report) => self.finished(&report),
                }
                if std::mem::take(&mut self.record_next) && !self.exit_after && self.model.recording == Recording::Idle {
                    self.begin(false);
                    return After::Nothing;
                }
                self.tray(NIM_MODIFY);
                if self.exit_after {
                    return After::Close;
                }
                // Đang ở desktop thì hiện lại cửa sổ; đang trong game thì để yên.
                let busy = unsafe { SHQueryUserNotificationState() }
                    .is_ok_and(|s| [QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, QUNS_PRESENTATION_MODE].contains(&s));
                if !busy && !apps::game_running() {
                    unsafe { _ = ShowWindow(self.hwnd, SW_SHOWNA) };
                }
            }
        }
        self.redraw();
        After::Nothing
    }

    fn replay_finished(&mut self, r: &Report) {
        self.model.recording = Recording::Idle;
        let clips = match r.clips.len() {
            0 => String::new(),
            n => format!(", đã lưu {n} clip"),
        };
        if r.disk_full {
            self.note(format!("Đã tự tắt nhớ sẵn vì ổ đĩa còn dưới 1 GB{clips}."), true);
        } else {
            self.note(format!("Đã tắt nhớ sẵn{clips}"), false);
        }
        self.beep(&[(660, 90), (520, 120)]);
    }

    fn finished(&mut self, r: &Report) {
        let name = self.path.rsplit('\\').next().unwrap_or_default();
        self.model.recording = Recording::Idle;
        let mut note = match r.files.len() {
            0 | 1 => format!("Đã lưu {name}"),
            n => format!("Đã lưu {n} phần của {name}"),
        };
        if !r.clips.is_empty() {
            note += &format!(" và {} clip", r.clips.len());
        }
        if let Some(why) = &r.clip_error {
            note += &format!(". Có clip không cắt được: {why}");
        }
        // Dưới 2% thì mắt thường không nhận ra.
        let lost = r.dropped * 50 > r.written;
        if r.disk_full {
            note += ". Đã tự dừng vì ổ đĩa còn dưới 1 GB.";
        } else if lost {
            note += &format!(", mất {} hình. Hãy giới hạn FPS trong game.", r.dropped);
        }
        self.note(note, lost || r.disk_full || r.clip_error.is_some());
        self.beep(&[(660, 90), (880, 120)]);
    }

    fn act(&mut self, action: Action) -> After {
        if !matches!(action, Action::EditKey(_)) {
            self.stop_editing();
        }
        let before = self.model.settings.clone();
        let s = &mut self.model.settings;
        match action {
            Action::ToggleApp(i) => {
                if let Some(a) = self.model.apps.get_mut(i) {
                    a.close = !a.close;
                }
            }
            Action::Prepare => self.prepare(),
            Action::Rescan => self.rescan(),
            Action::Reopen => self.reopen(),
            Action::Fps(v) => s.fps = v,
            Action::Bitrate(v) => s.bitrate = v,
            Action::Half(v) => s.half = v,
            Action::Hevc(v) => s.hevc = v,
            Action::Mic(v) => s.mic = v,
            Action::NextScreen => s.screen = (s.screen + 1) % self.model.screens.len().max(1),
            Action::ChangeFolder => return After::PickFolder,
            Action::OpenFolder => {
                _ = std::fs::create_dir_all(&s.folder);
                unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(s.folder.as_str()), None, None, SW_SHOWNORMAL) };
            }
            Action::Go(page) => self.model.page = page,
            Action::Preset(i) => s.use_preset(i),
            Action::ToggleCursor => s.cursor = !s.cursor,
            Action::ToggleBeep => s.beep = !s.beep,
            Action::Split(v) => s.split = v,
            Action::Replay => self.toggle_replay(),
            Action::ClipLength(v) => s.clip = v,
            Action::Auto(v) => {
                s.auto = v;
                // Game đang mở sẵn thì đợi lần mở sau, không tự bật ngay giữa lúc chỉnh.
                self.game.playing = apps::playing();
                self.save();
            }
            Action::Run(c) => self.command(c),
            Action::EditKey(c) => self.edit_key(c),
            Action::ResetKeys => {
                s.keys = Hotkeys::default();
                self.model.key_note.clear();
                self.bind_keys();
            }
        }
        // Ghi ngay, để app có bị tắt ngang cũng không mất lựa chọn.
        if self.model.settings != before {
            self.save();
        }
        self.redraw();
        After::Nothing
    }

    fn at(&self, l: LPARAM) -> Option<Action> {
        let (x, y) = ((l.0 as i16) as f32 / self.scale, ((l.0 >> 16) as i16) as f32 / self.scale);
        self.hits.iter().find(|(r, _)| r.contains(x, y)).map(|h| h.1)
    }

    unsafe fn paint(&mut self) {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(self.hwnd, &mut ps);
        if self.fonts.is_none() {
            self.fonts = load_fonts();
        }
        let Some(fonts) = &self.fonts else {
            _ = EndPaint(self.hwnd, &ps);
            return;
        };
        let (mut map, hits) = view::render(&self.model, fonts, self.scale);
        self.hits = hits;
        let (w, h) = (map.width() as i32, map.height() as i32);
        // tiny-skia dùng RGBA, GDI dùng BGRA.
        map.data_mut().chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        SetDIBitsToDevice(dc, 0, 0, w as u32, h as u32, 0, 0, 0, h as u32, map.data().as_ptr() as _, &info, DIB_RGB_COLORS);
        _ = EndPaint(self.hwnd, &ps);
    }
}

fn play(tones: &'static [(u32, u32)]) {
    std::thread::spawn(move || tones.iter().for_each(|&(hz, ms)| unsafe { _ = Beep(hz, ms) }));
}

fn post(tx: &Sender<Work>, hwnd: isize, work: Work) {
    _ = tx.send(work);
    unsafe { _ = PostMessageW(HWND(hwnd as _), WM_WORK, WPARAM(0), LPARAM(0)) };
}

fn make_job(s: &Settings, native: (u32, u32), path: String) -> Job {
    Job {
        folder: s.folder.clone(), replay: false, clip: s.clip as u64,
        path, screen: s.screen, mic: s.mic, cursor: s.cursor, split: s.split as u64 * 60, native, trace: false,
        options: encoder::Options { size: output_size(native, s.half), fps: s.fps, bitrate: s.bitrate, hevc: s.hevc },
    }
}

/// Xóa file tạm của lần nhớ sẵn trước, kể cả khi lần đó bị tắt ngang. Chỉ đụng tới file do app đặt tên.
fn clear_replay(folder: &str) -> std::io::Result<()> {
    let temp = format!(r"{}\{REPLAY_FOLDER}", folder.trim_end_matches('\\'));
    let Ok(files) = std::fs::read_dir(&temp) else { return Ok(()) };
    for f in files.flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if name.starts_with("doan") && name.ends_with(".mp4") {
            std::fs::remove_file(f.path())?;
        }
    }
    _ = std::fs::remove_dir(&temp);
    Ok(())
}

fn finish_prepare(p: Prepare) -> Work {
    // Khi game đang chạy thì không can thiệp bộ nhớ của tiến trình nào nữa.
    if !apps::game_running() {
        apps::trim(&p.background);
    }
    std::thread::sleep(Duration::from_millis(800));
    Work::Prepared(apps::scan(), p)
}

fn ask_kill(hwnd: HWND, left: Vec<AppGroup>, p: Prepare) {
    let names: String = left.iter().map(|a| format!("  •  {}\n", a.name)).collect();
    let text = format!(
        "Các app này vẫn đang chạy (có thể đang hỏi lưu file, hoặc chạy ẩn ở khay hệ thống):\n\n{names}\nTắt hẳn? Dữ liệu chưa lưu trong các app này sẽ mất."
    );
    let yes = unsafe { MessageBoxW(hwnd, &HSTRING::from(text), TITLE, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) } == IDYES;
    with(|a| {
        a.background(move || {
            if yes {
                apps::kill(&left);
            }
            finish_prepare(p)
        })
    });
}

fn pick_folder(hwnd: HWND) -> Option<String> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        d.SetOptions(d.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        d.Show(hwnd).ok()?;
        let p = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

unsafe fn tray_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let (idle, key) = with(|a| (a.model.recording == Recording::Idle || a.model.replay, a.model.settings.keys.name(Command::Record))).unwrap_or_default();
    let label = HSTRING::from(format!("{}\t{key}", if idle { "Bắt đầu quay" } else { "Dừng và lưu" }));
    _ = AppendMenuW(menu, MF_STRING, MENU_SHOW, w!("Mở cửa sổ"));
    _ = AppendMenuW(menu, MF_STRING, MENU_RECORD, &label);
    _ = AppendMenuW(menu, MF_STRING, MENU_EXIT, w!("Thoát"));
    let mut p = POINT::default();
    _ = GetCursorPos(&mut p);
    _ = SetForegroundWindow(hwnd);
    _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, p.x, p.y, 0, hwnd, None);
    _ = DestroyMenu(menu);
}

unsafe fn show(hwnd: HWND) {
    _ = ShowWindow(hwnd, SW_SHOWNORMAL);
    _ = SetForegroundWindow(hwnd);
    with(|a| a.refresh_meters());
}

unsafe fn run_after(hwnd: HWND, after: After) {
    match after {
        After::Nothing => {}
        After::AskKill(left, p) => ask_kill(hwnd, left, p),
        After::PickFolder => {
            if let Some(f) = pick_folder(hwnd) {
                with(|a| {
                    a.model.settings.folder = f;
                    a.save();
                    a.redraw();
                });
            }
        }
        After::Close => _ = DestroyWindow(hwnd),
        After::Menu => tray_menu(hwnd),
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let after = match msg {
        WM_PAINT => {
            if with(|a| a.paint()).is_none() {
                _ = ValidateRect(hwnd, None);
            }
            After::Nothing
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEMOVE => {
            with(|a| {
                let hover = a.at(l);
                if hover != a.model.hover {
                    a.model.hover = hover;
                    a.redraw();
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0,
                    };
                    _ = TrackMouseEvent(&mut t);
                }
            });
            After::Nothing
        }
        0x02A3 => {
            // WM_MOUSELEAVE
            with(|a| {
                a.model.hover = None;
                a.redraw();
            });
            After::Nothing
        }
        WM_SETCURSOR if l.0 as u16 as u32 == HTCLIENT => {
            let hand = with(|a| a.model.hover.is_some()).unwrap_or(false);
            if let Ok(c) = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }) {
                SetCursor(c);
            }
            return LRESULT(1);
        }
        WM_MOUSEWHEEL => {
            with(|a| {
                if a.model.page == Page::Clean {
                    a.model.scroll_by(-((w.0 >> 16) as i16 as f32) * 0.85);
                    a.redraw();
                }
            });
            After::Nothing
        }
        // Làm khi nhả chuột trên đúng nút đã nhấn; kéo ra ngoài rồi nhả là đổi ý.
        WM_LBUTTONDOWN => {
            with(|a| {
                a.model.pressed = a.at(l);
                a.model.hover = a.model.pressed;
                a.model.focus = None;
                a.redraw();
                if a.model.pressed.is_some() {
                    SetCapture(hwnd);
                }
            });
            After::Nothing
        }
        WM_LBUTTONUP => {
            let action = with(|a| {
                let action = a.model.pressed.take().filter(|p| a.at(l) == Some(*p));
                a.redraw();
                action
            });
            _ = ReleaseCapture();
            action.flatten().and_then(|action| with(|a| a.act(action))).unwrap_or(After::Nothing)
        }
        WM_CAPTURECHANGED => {
            with(|a| {
                a.model.pressed = None;
                a.redraw();
            });
            After::Nothing
        }
        WM_HOTKEY => {
            if let Some(&c) = Command::ALL.get((w.0 as usize).wrapping_sub(1)) {
                with(|a| a.command(c));
            }
            After::Nothing
        }
        // Print Screen chỉ báo lúc nhả phím.
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP if with(|a| a.model.editing.is_some()).unwrap_or(false) => {
            // Bit 30: phím giữ từ trước, như Enter vừa dùng để bấm vào ô này.
            let repeat = l.0 >> 30 & 1 == 1;
            let fresh = if msg == WM_KEYUP { w.0 == 0x2C } else { !repeat };
            if fresh {
                with(|a| a.key_pressed(w.0 as u8));
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let key = VIRTUAL_KEY(w.0 as u16);
            let back = key == VK_TAB && GetKeyState(VK_SHIFT.0 as i32) < 0;
            match key {
                VK_TAB | VK_DOWN | VK_RIGHT | VK_UP | VK_LEFT => {
                    with(|a| {
                        let hits = std::mem::take(&mut a.hits);
                        a.model.move_focus(&hits, !back && key != VK_UP && key != VK_LEFT);
                        a.hits = hits;
                        a.redraw();
                    });
                    After::Nothing
                }
                // Bit 30: phím đang giữ, không tính là lần nhấn mới.
                VK_RETURN | VK_SPACE if l.0 >> 30 & 1 == 0 => with(|a| {
                    let action = a.model.focus.filter(|f| a.hits.iter().any(|h| h.1 == *f));
                    action.map_or(After::Nothing, |action| a.act(action))
                })
                .unwrap_or(After::Nothing),
                _ => After::Nothing,
            }
        }
        WM_KILLFOCUS => {
            with(|a| a.stop_editing());
            After::Nothing
        }
        WM_TIMER => {
            with(|a| {
                if let (Recording::Running(_), Some(r)) = (&a.model.recording, &a.recorder) {
                    let t = r.control.time.load(Relaxed) / 1000;
                    a.model.recording = Recording::Running(t);
                    if t >= TRIM_AFTER && !a.trimmed {
                        a.trimmed = true;
                        apps::trim_pid(std::process::id());
                    }
                }
                a.watch_game();
                if a.visible() {
                    a.refresh_meters();
                }
            });
            After::Nothing
        }
        WM_WORK => with(|a| match a.rx.try_recv() {
            Ok(Work::Scanned(list)) => {
                a.set_apps(list);
                After::Nothing
            }
            Ok(Work::StillOpen(left, p)) => After::AskKill(left, p),
            Ok(Work::Prepared(list, p)) => {
                a.prepared(list, p);
                After::Nothing
            }
            Ok(Work::Recorder(e)) => a.recorder_event(e),
            Ok(Work::Shot(result)) => {
                match result {
                    Ok(path) => a.note(format!("Đã chụp {}", path.rsplit('\\').next().unwrap_or_default()), false),
                    Err(why) => a.note(format!("Không chụp được ảnh: {why}"), true),
                }
                a.redraw();
                After::Nothing
            }
            Err(_) => After::Nothing,
        })
        .unwrap_or_else(|| {
            // App đang bận trong một lời gọi lồng nhau: để thông điệp lại cho lần sau.
            _ = PostMessageW(hwnd, WM_WORK, w, l);
            After::Nothing
        }),
        WM_TRAY => match l.0 as u32 {
            WM_LBUTTONUP => {
                show(hwnd);
                After::Nothing
            }
            WM_RBUTTONUP => After::Menu,
            _ => After::Nothing,
        },
        WM_SHOW => {
            show(hwnd);
            After::Nothing
        }
        WM_COMMAND => match w.0 & 0xFFFF {
            MENU_SHOW => {
                show(hwnd);
                After::Nothing
            }
            MENU_RECORD => {
                with(|a| a.toggle_recording());
                After::Nothing
            }
            MENU_EXIT => with(|a| {
                if a.model.recording == Recording::Idle {
                    return After::Close;
                }
                a.exit_after = true;
                a.stop();
                After::Nothing
            })
            .unwrap_or(After::Nothing),
            _ => After::Nothing,
        },
        WM_DPICHANGED => {
            let r = *(l.0 as *const RECT);
            fit_window(hwnd, w.0 as u32 & 0xFFFF, Some((r.left, r.top)));
            After::Nothing
        }
        WM_CLOSE => with(|a| {
            // Đang quay mà bấm X thì chỉ ẩn xuống khay.
            if a.model.recording == Recording::Idle {
                After::Close
            } else {
                _ = ShowWindow(hwnd, SW_HIDE);
                After::Nothing
            }
        })
        .unwrap_or(After::Nothing),
        WM_QUERYENDSESSION | WM_ENDSESSION => {
            // Tắt máy khi đang quay: dừng và chờ hoàn tất file.
            with(|a| {
                if let Some(r) = &a.recorder {
                    r.stop();
                    let until = Instant::now() + Duration::from_secs(4);
                    while Instant::now() < until {
                        if let Ok(Work::Recorder(Event::Finished(_))) = a.rx.recv_timeout(Duration::from_millis(200)) {
                            break;
                        }
                    }
                    a.recorder = None;
                }
            });
            return LRESULT(1);
        }
        WM_DESTROY => {
            with(|a| {
                a.save();
                a.tray(NIM_DELETE);
            });
            PostQuitMessage(0);
            After::Nothing
        }
        _ => return DefWindowProcW(hwnd, msg, w, l),
    };
    run_after(hwnd, after);
    LRESULT(0)
}
