//! `QuayManHinh.exe --test [thư mục] [giây] [full|replay|pauses]`: quay thử bằng cài đặt hiện tại, đo tài nguyên, ghi
//! test-report.txt và ảnh giao diện vào thư mục đó. Không đóng app nào.
//! Có `full` thì thử thêm tạm dừng 3 giây, chụp ảnh, đánh dấu, micro tắt/bật, chia file mỗi 8 giây
//! và cắt clip 10 giây. Có `replay` thì thử nhớ sẵn và lưu clip ở giây 5, 20, 22.
//! Có `pauses` thì tạm dừng 5 lần, để xem hình và tiếng có lệch dần không.

use super::recorder::{self, Event, Recorder};
use super::{apps, load_fonts, load_settings, make_job, system};
use crate::view::{self, Page};
use std::sync::atomic::Ordering::Relaxed;
use std::fmt::Write;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

fn cpu_seconds() -> f64 {
    let mut t = [FILETIME::default(); 4];
    let [a, b, kernel, user] = &mut t;
    unsafe { _ = GetProcessTimes(GetCurrentProcess(), a, b, kernel, user) };
    let s = |f: &FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as f64 / 1e7;
    s(kernel) + s(user)
}

pub fn run(args: &[String]) -> i32 {
    let mut settings = load_settings();
    if let Some(folder) = args.first() {
        settings.folder = folder.clone();
    }
    let seconds = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(10);
    _ = std::fs::create_dir_all(&settings.folder);
    let mut log = String::new();
    let full = args.get(2).is_some_and(|a| a == "full");
    let pauses = args.get(2).is_some_and(|a| a == "pauses");
    let replay = args.get(2).is_some_and(|a| a == "replay");
    let ok = test(&mut log, settings.clone(), seconds, full, replay, pauses);
    _ = std::fs::write(format!(r"{}\test-report.txt", settings.folder), log);
    !ok as i32
}

fn test(log: &mut String, settings: crate::settings::Settings, seconds: u64, full: bool, replay: bool, pauses: bool) -> bool {
    let gpu = system::gpu();
    let list = apps::scan();
    _ = writeln!(log, "GPU {} {} MB, man hinh {:?}, {} app, game {}", gpu.name, gpu.vram >> 20, gpu.screens, list.len(), apps::game_running());

    let mut model = view::sample();
    model.apps = list;
    model.settings = settings.clone();
    model.gpu = gpu.name;
    model.ram = system::ram();
    model.vram = (system::vram_used(), gpu.vram);
    model.screens = gpu.screens;
    if let Some(f) = load_fonts() {
        for (i, page) in [Page::Record, Page::Clips, Page::Clean, Page::Keys, Page::Settings].into_iter().enumerate() {
            model.page = page;
            _ = view::render(&model, &f, 1.0).0.save_png(format!(r"{}\giao-dien-{}.png", settings.folder, i + 1));
        }
    }
    let native = model.native();
    drop(model);

    let me = std::process::id();
    let mb = |v: u64| v >> 20;
    let (ws, private) = apps::memory(me);
    _ = writeln!(log, "Truoc khi quay: RAM {} MB, rieng {} MB", mb(ws), mb(private));
    let vram_before = system::vram_used();

    if full {
        let path = recorder::shot_path(&settings.folder);
        _ = writeln!(log, "Chup khi khong quay: {:?}", recorder::take_shot(settings.screen, native, &path).map(|_| path));
    }
    let mut job = make_job(&settings, native, format!(r"{}\QuayThu.mp4", settings.folder));
    job.trace = true;
    if full {
        job.split = 8;
        job.clip = 10;
    }
    if replay {
        job.replay = true;
        job.clip = 10;
    }
    _ = writeln!(log, "Quay {:?} {} fps {} Mbps hevc={} mic={}", job.options.size, settings.fps, settings.bitrate, settings.hevc, settings.mic);
    let (tx, rx) = channel();
    let recorder = Recorder::start(job, move |e| _ = tx.send(e));
    let mut running: Option<(Instant, f64)> = None;
    let mut peak = (0, 0);
    let mut trimmed = false;
    let mut steps: Vec<(u64, &str)> = if full { vec![(2, "shot"), (3, "mute"), (4, "mark"), (5, "unmute"), (6, "pause"), (9, "resume"), (13, "mark"), (15, "clip")] } else if replay { vec![(5, "clip"), (20, "clip"), (22, "clip")] } else if pauses {
        (0..5).flat_map(|i| [(3 + i * 4, "pause"), (4 + i * 4, "resume")]).collect()
    } else {
        vec![]
    };
    let opened = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(Event::Started) => {
                running = Some((Instant::now(), cpu_seconds()));
            }
            Ok(Event::Clip(r)) => _ = writeln!(log, "Clip {r:?}"),
            Ok(Event::Finished(Ok(r))) => {
                _ = writeln!(log, "RAM cao nhat {} MB, rieng {} MB", mb(peak.0), mb(peak.1));
                _ = writeln!(log, "OK {r:?}");
                return true;
            }
            Ok(Event::Finished(Err(e))) => {
                _ = writeln!(log, "LOI {e}");
                return false;
            }
            Err(RecvTimeoutError::Timeout) => {
                if let Some((start, cpu)) = running {
                    let (ws, private) = apps::memory(me);
                    peak = (peak.0.max(ws), peak.1.max(private));
                    let t = start.elapsed();
                    if t.as_secs() >= super::TRIM_AFTER && !trimmed {
                        trimmed = true;
                        apps::trim_pid(me);
                    }
                    while steps.first().is_some_and(|s| t.as_secs() >= s.0) {
                        let c = &recorder.control;
                        match steps.remove(0).1 {
                            "shot" => c.shot.store(true, Relaxed),
                            "mute" => c.muted.store(true, Relaxed),
                            "unmute" => c.muted.store(false, Relaxed),
                            "clip" => c.clip.store(true, Relaxed),
                            "mark" => c.mark.store(true, Relaxed),
                            "pause" => c.paused.store(true, Relaxed),
                            _ => c.paused.store(false, Relaxed),
                        }
                    }
                    if t.as_secs() >= seconds {
                        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
                        let own = system::vram_by_process().get(&me).copied().unwrap_or(0);
                        _ = writeln!(
                            log, "Khi quay: RAM {} MB, rieng {} MB, VRAM {} MB, VRAM toan may tang {} MB, CPU {:.2}%",
                            mb(ws), mb(private), mb(own), (system::vram_used() as i64 - vram_before as i64) >> 20,
                            (cpu_seconds() - cpu) / t.as_secs_f64() / cores as f64 * 100.0
                        );
                        recorder.stop();
                        running = None;
                    }
                }
                if opened.elapsed().as_secs() > seconds + 40 {
                    _ = writeln!(log, "LOI qua thoi gian cho");
                    return false;
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                _ = writeln!(log, "LOI thread quay da dung bat thuong");
                return false;
            }
        }
    }
}
