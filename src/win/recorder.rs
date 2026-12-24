//! Một lần quay: một thread duy nhất lấy hình, lấy tiếng và đưa cho bộ mã hóa.

use super::audio::{Kind, Source};
use super::encoder::{Encoder, Options, TICKS};
use super::screen::{desktop_snapshot, Device, Screen, Snapshot};
use super::{apps, system};
use crate::timeline::{mix, Timeline, RATE};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::Result;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;

/// Dừng quay trước khi ổ đĩa đầy hẳn, để file còn hoàn tất được.
const MIN_FREE: u64 = 1 << 30;
/// Mở sẵn file kế tiếp trước lúc chia, để không mất khung nào.
const PREPARE_SECONDS: u64 = 3;
/// Đo trên máy thật, tiếng loopback tới sớm hơn hình 30-50 ms, một phần do cách đo. Lùi lại 20 ms.
const AUDIO_DELAY: i64 = RATE * 20 / 1000;

#[derive(Default, Clone, Debug)]
pub struct Report {
    pub encoder: String,
    pub written: u64,
    /// Nhịp có hình mới trên màn hình.
    pub fresh: u64,
    /// Nhịp bị lỡ vì máy bận hoặc bộ mã hóa chưa kịp.
    pub dropped: u64,
    pub seconds: f64,
    pub files: Vec<String>,
    pub disk_full: bool,
    /// Bộ nhớ sau từng bước mở: (bước, RAM, riêng), tính bằng MB. Chỉ ghi khi chạy thử.
    pub stages: Vec<(&'static str, u64, u64)>,
}

pub enum Event {
    Started,
    Finished(std::result::Result<Report, String>),
}

pub struct Job {
    pub path: String,
    pub screen: usize,
    pub mic: bool,
    pub cursor: bool,
    /// Giây mỗi file, 0 là không chia.
    pub split: u64,
    /// Kích thước ảnh chụp, theo tỉ lệ thật của màn hình.
    pub native: (u32, u32),
    pub options: Options,
    pub trace: bool,
}

/// Lệnh từ giao diện. Các cờ `shot` và `mark` được thread quay đọc rồi tự xóa.
#[derive(Default)]
pub struct Control {
    stop: AtomicBool,
    pub paused: AtomicBool,
    pub muted: AtomicBool,
    pub shot: AtomicBool,
    pub mark: AtomicBool,
    /// Mili giây đã quay, không tính lúc tạm dừng.
    pub time: AtomicU64,
}

pub struct Recorder {
    pub control: Arc<Control>,
}

impl Recorder {
    pub fn start(job: Job, notify: impl Fn(Event) + Send + 'static) -> Self {
        let control = Arc::new(Control::default());
        let shared = control.clone();
        std::thread::spawn(move || {
            let result = in_media_thread(|| run(&job, &shared, &notify));
            notify(Event::Finished(result));
        });
        Recorder { control }
    }

    pub fn stop(&self) {
        self.control.stop.store(true, Relaxed);
    }
}

/// Đồng hồ chờ chính xác tới khoảng 0,5 ms; Sleep thường của Windows sai tới 15 ms, tức gần một khung hình.
struct Pacer(HANDLE);

impl Pacer {
    fn new() -> Self {
        unsafe {
            Pacer(CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0).unwrap_or_default())
        }
    }

    fn wait(&self, d: Duration) {
        let due = -(d.as_nanos() as i64 / 100);
        if due == 0 {
            return;
        }
        unsafe {
            if self.0.is_invalid() || SetWaitableTimer(self.0, &due, 0, None, None, false).is_err() {
                std::thread::sleep(d);
            } else {
                WaitForSingleObject(self.0, 1000);
            }
        }
    }
}

impl Drop for Pacer {
    fn drop(&mut self) {
        unsafe { _ = CloseHandle(self.0) };
    }
}

fn in_media_thread<T>(f: impl FnOnce() -> std::result::Result<T, String>) -> std::result::Result<T, String> {
    unsafe {
        _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        let result = MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| explain(&e)).and_then(|_| {
            let r = f();
            _ = MFShutdown();
            r
        });
        CoUninitialize();
        result
    }
}

/// Các đối tượng Media Foundation và D3D11 ở đây đều dùng được từ mọi thread MTA.
struct Handoff<T>(T);
unsafe impl<T> Send for Handoff<T> {}

impl<T> Handoff<T> {
    /// Lấy qua hàm để closure giữ cả lớp vỏ Send, không phải riêng phần bên trong.
    fn into(self) -> T {
        self.0
    }
}

type Opening = JoinHandle<Result<Handoff<Encoder>>>;
type Closing = JoinHandle<Result<()>>;

fn open_later(device: &ID3D11Device, path: String, options: Options) -> Opening {
    let device = Handoff(device.clone());
    std::thread::spawn(move || {
        let device = device.into();
        unsafe { _ = CoInitializeEx(None, COINIT_MULTITHREADED) };
        Encoder::new(&device, &path, &options).map(Handoff)
    })
}

fn finish_later(encoder: Encoder) -> Closing {
    let encoder = Handoff(encoder);
    std::thread::spawn(move || {
        unsafe { _ = CoInitializeEx(None, COINIT_MULTITHREADED) };
        encoder.into().finish()
    })
}

/// Quay_x.mp4, Quay_x_phan2.mp4, ...
fn part_path(first: &str, n: usize) -> String {
    if n == 1 { first.into() } else { format!("{}_phan{n}.mp4", first.trim_end_matches(".mp4")) }
}

fn clock_text(seconds: u64) -> String {
    format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

fn add_mark(video: &str, seconds: u64) {
    let path = Path::new(video).with_extension("txt");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        _ = writeln!(f, "{}", clock_text(seconds));
    }
}

/// Kéo giãn về đúng tỉ lệ màn hình rồi lưu PNG.
fn save_shot(s: Snapshot, native: (u32, u32), path: &str) -> std::result::Result<(), String> {
    use tiny_skia::*;
    let Snapshot { size, mut pixels } = s;
    pixels.chunks_exact_mut(4).for_each(|p| {
        p.swap(0, 2);
        p[3] = 255;
    });
    let image = IntSize::from_wh(size.0, size.1).and_then(|s| Pixmap::from_vec(pixels, s)).ok_or("Ảnh không hợp lệ")?;
    if size == native {
        return image.save_png(path).map_err(|e| e.to_string());
    }
    let mut out = Pixmap::new(native.0, native.1).ok_or("Ảnh không hợp lệ")?;
    let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() };
    let scale = Transform::from_scale(native.0 as f32 / size.0 as f32, native.1 as f32 / size.1 as f32);
    out.draw_pixmap(0, 0, image.as_ref(), &paint, scale, None);
    out.save_png(path).map_err(|e| e.to_string())
}

pub fn shot_path(folder: &str) -> String {
    let base = format!(r"{}\Anh_{}", folder.trim_end_matches('\\'), system::timestamp());
    (1..).map(|n| if n == 1 { format!("{base}.png") } else { format!("{base}_{n}.png") }).find(|p| !Path::new(p).exists()).unwrap()
}

/// Chụp ảnh khi không quay: mở phần lấy hình trong chốc lát rồi đóng.
pub fn take_shot(screen: usize, native: (u32, u32), path: &str) -> std::result::Result<(), String> {
    let shot = in_media_thread(|| {
        let device = Device::new(screen).map_err(|e| explain(&e))?;
        let output = device.output.clone();
        let mut s = Screen::new(device, native, 60, false).map_err(|e| explain(&e))?;
        first_picture(&mut s, &AtomicBool::new(false))?;
        if !s.is_settled() {
            if let Some(shot) = desktop_snapshot(&output) {
                return Ok(shot);
            }
        }
        s.snapshot().map_err(|e| explain(&e))
    })?;
    save_shot(shot, native, path)
}

fn first_picture(screen: &mut Screen, stop: &AtomicBool) -> std::result::Result<(), String> {
    let waiting = Instant::now();
    // Màn hình đứng yên thì không có lần vẽ mới nào; chờ nửa giây rồi dùng hình đang có.
    while !screen.is_settled() && !(screen.has_picture() && waiting.elapsed() > Duration::from_millis(500)) {
        screen.update().map_err(|e| explain(&e))?;
        if stop.load(Relaxed) || waiting.elapsed() > Duration::from_secs(5) {
            return Err("Không lấy được hình từ màn hình này.".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

fn run(job: &Job, control: &Control, notify: &impl Fn(Event)) -> std::result::Result<Report, String> {
    let e = |e: windows::core::Error| explain(&e);
    let fps = job.options.fps as u64;
    let mut report = Report::default();
    let trace = |report: &mut Report, stage| {
        if job.trace {
            let (ws, private) = apps::memory(std::process::id());
            report.stages.push((stage, ws >> 20, private >> 20));
        }
    };
    trace(&mut report, "bat dau");
    let d3d = Device::new(job.screen).map_err(e)?;
    let device = d3d.device.clone();
    trace(&mut report, "d3d11");
    let mut screen = Screen::new(d3d, job.options.size, job.options.fps, job.cursor).map_err(e)?;
    // Chờ khung hình đầu tiên trước khi tạo file, để lỗi không để lại file rỗng.
    first_picture(&mut screen, &control.stop)?;
    trace(&mut report, "lay hinh");
    let mut encoder = Encoder::new(&device, &job.path, &job.options).map_err(e)?;
    encoder.audio_frames = AUDIO_DELAY;
    trace(&mut report, "bo ma hoa");
    match encoder.hardware_name() {
        Some(name) => report.encoder = name,
        None => {
            drop(encoder);
            _ = std::fs::remove_file(&job.path);
            return Err("Windows không dùng được chip mã hóa NVENC. Hãy cập nhật driver NVIDIA.".into());
        }
    }
    report.files.push(job.path.clone());

    let mut sources = vec![Source::new(Kind::Speakers), Source::new(Kind::Communications)];
    if job.mic {
        sources.push(Source::new(Kind::Microphone));
    }
    for s in &mut sources {
        s.pump(0, false); // mở thiết bị trước mốc 0 để không trễ nhịp đầu
        s.timeline = Timeline::default();
    }
    trace(&mut report, "am thanh");
    notify(Event::Started);

    let pacer = Pacer::new();
    let mut pcm = Vec::new();
    let clock = Instant::now();
    let mut paused = Duration::ZERO;
    let mut next = 0u64;
    let mut base = 0u64; // nhịp đầu tiên của file hiện tại
    let folder = Path::new(&job.path).parent().and_then(Path::to_str).unwrap_or(".").to_string();
    let mut audio_total = 0i64;
    let mut opening: Option<Opening> = None;
    let mut closing: Vec<Closing> = vec![];
    let split = job.split * fps;
    let mut split_at = split;
    let outcome = loop {
        if control.paused.load(Relaxed) && !control.stop.load(Relaxed) {
            let since = Instant::now();
            while control.paused.load(Relaxed) && !control.stop.load(Relaxed) {
                sources.iter_mut().for_each(Source::discard);
                std::thread::sleep(Duration::from_millis(20));
            }
            paused += since.elapsed();
        }
        let due = Duration::from_nanos(next * 1_000_000_000 / fps);
        pacer.wait(due.saturating_sub(clock.elapsed() - paused));
        let step = (|| -> Result<()> {
            // Lỡ nhịp thì nhảy tới nhịp hiện tại, để hình không chậm dần so với tiếng.
            let current = ((clock.elapsed() - paused).as_nanos() as u64 * fps / 1_000_000_000).max(next);
            report.dropped += current - next;
            next = current + 1;

            if split > 0 {
                let part = report.files.len() + 1;
                if opening.is_none() && current + PREPARE_SECONDS * fps >= split_at {
                    opening = Some(open_later(&device, part_path(&job.path, part), job.options.clone()));
                }
                if current >= split_at && opening.as_ref().is_some_and(|o| o.is_finished()) {
                    split_at = current + split;
                    // Không mở được file mới thì cứ quay tiếp vào file cũ thêm một chặng nữa.
                    if let Ok(Ok(new)) = opening.take().unwrap().join() {
                        let mut new = new.into();
                        new.audio_frames = audio_total + AUDIO_DELAY - (current as i64 * RATE / fps as i64);
                        closing.push(finish_later(std::mem::replace(&mut encoder, new)));
                        report.files.push(part_path(&job.path, part));
                        base = current;
                    }
                }
            }

            report.fresh += screen.update()? as u64;
            let time = |i: u64| (i - base) as i64 * TICKS / fps as i64;
            let start = time(current);
            if encoder.video(start, time(current + 1) - start, |t, slice| screen.draw_into(t, slice))? {
                report.written += 1;
            } else {
                report.dropped += 1;
            }
            let now = (clock.elapsed() - paused).as_micros() as i64 * RATE / 1_000_000;
            let muted = control.muted.load(Relaxed);
            for (i, s) in sources.iter_mut().enumerate() {
                s.pump(now, muted && i == 2); // nguồn thứ ba luôn là micro
            }
            mix(&mut sources.iter_mut().map(|s| &mut s.timeline).collect::<Vec<_>>(), &mut pcm);
            encoder.audio(&pcm)?;
            audio_total += pcm.len() as i64 / 2;

            control.time.store(current * 1000 / fps, Relaxed);
            if control.mark.swap(false, Relaxed) {
                add_mark(report.files.last().unwrap(), (current - base) / fps);
            }
            if control.shot.swap(false, Relaxed) {
                if let Ok(shot) = screen.snapshot() {
                    let path = shot_path(&folder);
                    let native = job.native;
                    std::thread::spawn(move || {
                        unsafe { _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
                        _ = save_shot(shot, native, &path);
                    });
                }
            }
            if current % (fps * 10) == 0 && system::free_space(&folder).is_some_and(|f| f < MIN_FREE) {
                report.disk_full = true;
                control.stop.store(true, Relaxed);
            }
            Ok(())
        })();
        if let Err(err) = step {
            break Err(err);
        }
        if control.stop.load(Relaxed) {
            break Ok(());
        }
    };
    report.seconds = (clock.elapsed() - paused).as_secs_f64();
    trace(&mut report, "truoc khi dung");
    // Dù lỗi giữa chừng vẫn hoàn tất mọi file, để giữ phần đã quay.
    let mut finished = encoder.finish();
    for c in closing {
        finished = finished.and(c.join().unwrap_or_else(|_| Err(E_FAIL.into())));
    }
    if let Some(o) = opening {
        _ = o.join(); // file mở sẵn nhưng chưa dùng tới
        _ = std::fs::remove_file(part_path(&job.path, report.files.len() + 1));
    }
    outcome.and(finished).map_err(e)?;
    Ok(report)
}

fn explain(e: &windows::core::Error) -> String {
    use windows::Win32::Graphics::Dxgi::*;
    match e.code() {
        DXGI_ERROR_DEVICE_REMOVED | DXGI_ERROR_DEVICE_RESET => "Driver GPU vừa khởi động lại, việc quay đã dừng.".into(),
        DXGI_ERROR_UNSUPPORTED => "Windows không cho lấy hình từ màn hình này.".into(),
        MF_E_TOPO_CODEC_NOT_FOUND | MF_E_INVALIDMEDIATYPE => "GPU không hỗ trợ định dạng này. Hãy thử H.264.".into(),
        c if c == ERROR_DISK_FULL.to_hresult() => "Ổ đĩa đã đầy.".into(),
        E_ACCESSDENIED => "Không ghi được vào thư mục lưu video.".into(),
        c => format!("Lỗi Windows 0x{:08X}: {}", c.0, e.message()),
    }
}
