#![windows_subsystem = "windows"]
//! Glance: machine metrics, wireless device batteries, quick actions and region capture for Windows.

mod actions;
mod alerts;
mod app;
mod config;
mod elevate;
mod gfx;
mod imageio;
mod keyhook;
mod ocr;
mod preview;
mod settings;
mod state;
mod taskstrip;
mod tray;
mod ui;
mod views;
mod win;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Appends a line to %APPDATA%\Glance\glance.log (kept under 512 KB).
pub fn log(line: &str) {
    use std::io::Write;
    let dir = config::Config::dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("glance.log");
    if std::fs::metadata(&path).map(|m| m.len() > 512 * 1024).unwrap_or(false) {
        let _ = std::fs::rename(&path, dir.join("glance.old.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{} {line}", state::now_unix());
    }
}

/// Private bytes of this process in MB (for the log).
pub fn private_mb() -> f64 {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    unsafe { let _ = GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as _, c.cb); }
    c.PrivateUsage as f64 / 1048576.0
}

/// Update now downloads the setup into %TEMP% and Glance quits while it runs: remove setups (and
/// unfinished downloads) left there, a minute after start so a setup that is still closing is free.
fn remove_old_installers() {
    let _ = std::thread::Builder::new().name("cleanup".into()).spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(60));
        let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_lowercase();
            if name.starts_with("glance-setup") && (name.ends_with(".exe") || name.ends_with(".part")) && e.path().is_file() {
                match std::fs::remove_file(e.path()) {
                    Ok(()) => log(&format!("cleanup: removed {name}")),
                    Err(err) => log(&format!("cleanup: {name} kept ({err})")),
                }
            }
        }
    });
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let no_elevate = args.iter().any(|a| a == "--no-elevate");
    // glance.exe --preview <folder>: sample panel and bar as PNG files.
    if let Some(i) = args.iter().position(|a| a == "--preview") {
        unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
        if let Err(e) = preview::run(args.get(i + 1).map(String::as_str).unwrap_or("preview")) { eprintln!("preview: {e}"); std::process::exit(1); }
        return;
    }
    // glance.exe --diag: writes controller diagnostics to the Desktop and opens them (Glance may keep running).
    if args.iter().any(|a| a == "--diag") {
        let desktop = std::env::var("USERPROFILE").map(|p| std::path::PathBuf::from(p).join("Desktop")).unwrap_or_default();
        let file = desktop.join("glance-diag.txt");
        let text = format!("Glance {}\r\n{}", env!("CARGO_PKG_VERSION"), glance_battery::probe().replace('\n', "\r\n"));
        if std::fs::write(&file, text).is_ok() { let _ = std::process::Command::new("notepad.exe").arg(&file).spawn(); }
        return;
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    std::panic::set_hook(Box::new(|info| log(&format!("panic: {info}"))));

    // Already running: show its panel instead.
    let title = win::wide(app::MAIN_TITLE);
    if let Ok(existing) = unsafe { FindWindowW(win::CLASS, PCWSTR(title.as_ptr())) } {
        if !existing.is_invalid() {
            unsafe { let _ = PostMessageW(Some(existing), app::WM_APP_SHOW, WPARAM(0), LPARAM(0)); }
            return;
        }
    }
    // Started without rights (Start menu, Explorer): hand over to the elevated scheduled task.
    if !no_elevate && !elevate::is_elevated() && elevate::task_exists() && elevate::run_task() {
        return;
    }
    let _mutex = unsafe { CreateMutexW(None, true, w!("Local\\GlanceSingleInstance")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // Lost a start-up race with another copy.
        return;
    }
    log(&format!("start {} elevated={} mem={:.1}MB", env!("CARGO_PKG_VERSION"), elevate::is_elevated(), private_mb()));
    remove_old_installers();
    let shared = state::Shared::new();
    app::run(shared);
    log("exit");
}
