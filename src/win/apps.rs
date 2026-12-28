//! Liệt kê, đóng và thu gọn RAM của app chạy nền.
//! Game và anti-cheat bị loại theo tên trước khi mở bất kỳ handle nào.

use super::system::vram_by_process;
use crate::catalog::{classify_named, is_game, is_game_or_anticheat, Advice, AppGroup};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use windows::core::{HSTRING, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { _ = CloseHandle(self.0) };
    }
}

fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Option<Handle> {
    unsafe { OpenProcess(access, false, pid).ok().map(Handle) }
}

/// (pid, tên chữ thường không có .exe). Ảnh chụp của Windows, không mở tiến trình nào.
fn processes() -> Vec<(u32, String)> {
    let mut out = vec![];
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map(Handle) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap.0, &mut e);
        while more.is_ok() {
            let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase();
            out.push((e.th32ProcessID, name.strip_suffix(".exe").unwrap_or(&name).to_string()));
            more = Process32NextW(snap.0, &mut e);
        }
    }
    out
}

pub fn game_running() -> bool {
    processes().iter().any(|(_, n)| is_game_or_anticheat(n))
}

/// Đang chơi game hay không, chỉ nhìn tên tiến trình.
pub fn playing() -> bool {
    processes().iter().any(|(_, n)| is_game(n))
}

fn session(pid: u32) -> Option<u32> {
    let mut s = 0;
    unsafe { ProcessIdToSessionId(pid, &mut s).ok()? };
    Some(s)
}

fn path(h: &Handle) -> Option<String> {
    let (mut buf, mut n) = ([0u16; 1024], 1024);
    unsafe { QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).ok()? };
    Some(String::from_utf16_lossy(&buf[..n as usize]))
}

pub fn memory(pid: u32) -> (u64, u64) {
    let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = std::mem::size_of_val(&m) as u32;
    if let Some(h) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) {
        unsafe { _ = GetProcessMemoryInfo(h.0, &mut m as *mut _ as *mut _, size) };
    }
    (m.WorkingSetSize as u64, m.PrivateUsage as u64)
}

/// Tên hiển thị trong thông tin phiên bản của file exe.
fn description(path: &str) -> Option<String> {
    unsafe {
        let file = HSTRING::from(path);
        let size = GetFileVersionInfoSizeW(&file, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&file, 0, size, data.as_mut_ptr() as _).ok()?;
        let query = |key: &str| -> Option<(*mut core::ffi::c_void, u32)> {
            let (mut p, mut n) = (std::ptr::null_mut(), 0);
            (VerQueryValueW(data.as_ptr() as _, &HSTRING::from(key), &mut p, &mut n).as_bool() && n > 0).then_some((p, n))
        };
        let (p, n) = query(r"\VarFileInfo\Translation")?;
        if n < 4 {
            return None;
        }
        let lang = std::slice::from_raw_parts(p as *const u16, 2);
        let (p, n) = query(&format!(r"\StringFileInfo\{:04x}{:04x}\FileDescription", lang[0], lang[1]))?;
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(p as *const u16, n as usize));
        // Độ dài Windows trả về có khi vượt quá chuỗi, nên dừng ở ký tự kết thúc đầu tiên.
        let text = text.split('\0').next().unwrap_or_default().trim();
        (!text.is_empty()).then(|| text.to_string())
    }
}

pub fn scan() -> Vec<AppGroup> {
    let vram = vram_by_process();
    let me = std::process::id();
    let my_session = session(me);
    let mut dir = [0u16; 260];
    let n = unsafe { GetWindowsDirectoryW(Some(&mut dir)) } as usize;
    let windows = String::from_utf16_lossy(&dir[..n]).to_lowercase() + "\\";

    let mut groups: HashMap<String, AppGroup> = HashMap::new();
    for (pid, process) in processes() {
        if is_game_or_anticheat(&process) || pid == me || session(pid) != my_session {
            continue;
        }
        let Some(path) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).as_ref().and_then(path) else { continue };
        if path.to_lowercase().starts_with(&windows) {
            continue;
        }
        let g = groups.entry(process.clone()).or_insert_with(|| {
            let name = description(&path).unwrap_or_else(|| process.clone());
            let (advice, reason) = classify_named(&process, &name);
            AppGroup {
                name,
                process, path, pids: vec![], ram: 0, vram: 0, advice, reason, close: advice == Advice::Close,
            }
        });
        g.pids.push(pid);
        g.ram += memory(pid).0;
        g.vram += vram.get(&pid).copied().unwrap_or(0);
    }
    let mut list: Vec<_> = groups.into_values().collect();
    list.sort_by_key(|a| (a.advice as u8, std::cmp::Reverse(a.ram)));
    list
}

/// Pid có thể được Windows cấp lại cho app khác, nên phải khớp cả tên.
fn alive(app: &AppGroup, now: &[(u32, String)]) -> Vec<u32> {
    now.iter().filter(|(pid, n)| *n == app.process && app.pids.contains(pid)).map(|p| p.0).collect()
}

unsafe extern "system" fn ask_window(hwnd: HWND, param: LPARAM) -> BOOL {
    let pids = &*(param.0 as *const HashSet<u32>);
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if IsWindowVisible(hwnd).as_bool() && pids.contains(&pid) {
        _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    TRUE
}

/// Yêu cầu đóng như khi bấm nút X, để app kịp hỏi lưu dữ liệu. Trả về các app vẫn còn chạy.
pub fn close_gently(apps: Vec<AppGroup>, wait: Duration) -> Vec<AppGroup> {
    let now = processes();
    let pids: HashSet<u32> = apps.iter().flat_map(|a| alive(a, &now)).collect();
    unsafe { _ = EnumWindows(Some(ask_window), LPARAM(&pids as *const _ as isize)) };
    let clock = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let now = processes();
        let left: Vec<_> = apps.iter().filter(|a| !alive(a, &now).is_empty()).cloned().collect();
        if left.is_empty() || clock.elapsed() > wait {
            return left;
        }
    }
}

pub fn kill(apps: &[AppGroup]) {
    let now = processes();
    for pid in apps.iter().flat_map(|a| alive(a, &now)) {
        if let Some(h) = open(pid, PROCESS_TERMINATE | PROCESS_SYNCHRONIZE) {
            unsafe {
                _ = TerminateProcess(h.0, 1);
                WaitForSingleObject(h.0, 2000);
            }
        }
    }
}

pub fn trim(apps: &[AppGroup]) {
    let now = processes();
    apps.iter().flat_map(|a| alive(a, &now)).for_each(trim_pid);
}

pub fn trim_pid(pid: u32) {
    if let Some(h) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA) {
        unsafe { _ = EmptyWorkingSet(h.0) };
    }
}
