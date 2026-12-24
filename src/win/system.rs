//! Thông tin máy: RAM, VRAM, màn hình, thư mục.

use std::collections::HashMap;
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Performance::*;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::UI::Shell::*;

/// (đang dùng, tổng)
pub fn ram() -> (u64, u64) {
    let mut s = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    match unsafe { GlobalMemoryStatusEx(&mut s) } {
        Ok(()) => (s.ullTotalPhys - s.ullAvailPhys, s.ullTotalPhys),
        Err(_) => (0, 0),
    }
}

pub struct Gpu {
    pub name: String,
    pub vram: u64,
    /// Theo thứ tự EnumOutputs của GPU chính, cũng là thứ tự lúc quay.
    pub screens: Vec<(String, (u32, u32))>,
}

fn wide(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())])
}

pub fn gpu() -> Gpu {
    let mut g = Gpu { name: String::new(), vram: 0, screens: vec![] };
    let native = native_sizes();
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return g };
        let Ok(adapter) = factory.EnumAdapters1(0) else { return g };
        if let Ok(d) = adapter.GetDesc1() {
            g.name = wide(&d.Description);
            g.vram = d.DedicatedVideoMemory as u64;
        }
        for i in 0.. {
            let Ok(d) = adapter.EnumOutputs(i).and_then(|o| o.GetDesc()) else { break };
            let r = d.DesktopCoordinates;
            let now = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
            let size = native.get(&wide(&d.DeviceName)).copied().unwrap_or(now);
            // Màn hình xoay dọc: độ phân giải gốc của tấm nền vẫn là chiều ngang.
            let size = if (now.0 < now.1) != (size.0 < size.1) { (size.1, size.0) } else { size };
            g.screens.push((format!("màn hình {}", i + 1), size));
        }
    }
    g
}

/// Độ phân giải thật của tấm nền, kể cả khi desktop hoặc game đang để 4:3.
fn native_sizes() -> HashMap<String, (u32, u32)> {
    let mut map = HashMap::new();
    unsafe {
        let (mut np, mut nm) = (0, 0);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) != ERROR_SUCCESS {
            return map;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None) != ERROR_SUCCESS {
            return map;
        }
        for p in &paths[..np as usize] {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            source.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: std::mem::size_of_val(&source) as u32,
                adapterId: p.sourceInfo.adapterId,
                id: p.sourceInfo.id,
            };
            let mut target = DISPLAYCONFIG_TARGET_PREFERRED_MODE::default();
            target.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_PREFERRED_MODE,
                size: std::mem::size_of_val(&target) as u32,
                adapterId: p.targetInfo.adapterId,
                id: p.targetInfo.id,
            };
            if DisplayConfigGetDeviceInfo(&mut source.header) == 0
                && DisplayConfigGetDeviceInfo(&mut target.header) == 0
                && target.width >= 640
                && target.height >= 480
            {
                map.insert(wide(&source.viewGdiDeviceName), (target.width, target.height));
            }
        }
    }
    map
}

fn counter(path: &str) -> Vec<(String, i64)> {
    let mut out = vec![];
    unsafe {
        let (mut query, mut handle) = (0isize, 0isize);
        if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
            return out;
        }
        let (mut size, mut count) = (0u32, 0u32);
        if PdhAddEnglishCounterW(query, &HSTRING::from(path), 0, &mut handle) == 0
            && PdhCollectQueryData(query) == 0
            && PdhGetFormattedCounterArrayW(handle, PDH_FMT_LARGE, &mut size, &mut count, None) == PDH_MORE_DATA
        {
            // u64 để vùng nhớ được căn đúng cho cấu trúc bên trong.
            let mut buf = vec![0u64; size as usize / 8 + 1];
            let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(handle, PDH_FMT_LARGE, &mut size, &mut count, Some(items)) == 0 {
                for item in std::slice::from_raw_parts(items, count as usize) {
                    if item.FmtValue.CStatus <= 1 {
                        out.push((item.szName.to_string().unwrap_or_default(), item.FmtValue.Anonymous.largeValue));
                    }
                }
            }
        }
        PdhCloseQuery(query);
    }
    out
}

pub fn vram_used() -> u64 {
    counter(r"\GPU Adapter Memory(*)\Dedicated Usage").iter().map(|c| c.1.max(0) as u64).max().unwrap_or(0)
}

/// Tên bộ đếm có dạng pid_1234_luid_0x..._phys_0.
pub fn vram_by_process() -> HashMap<u32, u64> {
    let mut map = HashMap::new();
    for (name, bytes) in counter(r"\GPU Process Memory(*)\Dedicated Usage") {
        if let Some(pid) = name.split('_').nth(1).and_then(|p| p.parse().ok()) {
            *map.entry(pid).or_insert(0) += bytes.max(0) as u64;
        }
    }
    map
}

fn known_folder(id: &windows::core::GUID) -> Option<String> {
    unsafe {
        let p: PWSTR = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

pub fn data_folder() -> String {
    known_folder(&FOLDERID_LocalAppData).unwrap_or_else(|| ".".into()) + r"\QuayManHinh"
}

pub fn free_space(folder: &str) -> Option<u64> {
    let mut free = 0;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(folder), Some(&mut free), None, None).ok()? };
    Some(free)
}

/// Thư mục Videos, trừ khi OneDrive đang đồng bộ nó: video quay game rất nặng, tải lên mây sẽ
/// chiếm mạng ngay lúc chơi. Khi đó chọn ổ cứng còn trống nhiều nhất.
pub fn default_output() -> String {
    if let Some(v) = known_folder(&FOLDERID_Videos) {
        if !v.to_lowercase().contains(r"\onedrive") {
            return v + r"\QuayManHinh";
        }
    }
    let drives = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|i| drives >> i & 1 == 1)
        .map(|i| format!("{}:\\", (b'A' + i as u8) as char))
        .filter(|d| unsafe { GetDriveTypeW(&HSTRING::from(d.as_str())) } == 3) // DRIVE_FIXED
        .max_by_key(|d| free_space(d).unwrap_or(0))
        .map_or_else(data_folder, |d| d + "QuayManHinh")
}

pub fn timestamp() -> String {
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02}_{:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}
