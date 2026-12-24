#![cfg_attr(windows, windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod catalog;
mod cursor;
mod hotkeys;
mod replay;
mod settings;
mod timeline;
mod view;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    win::main();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("App này chỉ chạy trên Windows.");
}
