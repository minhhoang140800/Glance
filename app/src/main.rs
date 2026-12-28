#![windows_subsystem = "windows"]
//! Glance: machine metrics, wireless device batteries, quick actions and region capture for Windows.

mod actions;
mod alerts;
mod app;
mod apppick;
mod config;
mod elevate;
mod gfx;
mod imageio;
mod keyhook;
mod macros;
mod mouse;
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
    use std::fs::{File, OpenOptions};
    use std::io::Write;
    use std::sync::{Mutex, OnceLock};

    struct LogFile {
        file: Option<File>,
        size: u64,
    }

    static LOG: OnceLock<Mutex<LogFile>> = OnceLock::new();
    let lock = LOG.get_or_init(|| Mutex::new(LogFile { file: None, size: 0 }));
    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());

    let dir = config::Config::dir();
    let path = dir.join("glance.log");
    if state.file.is_some() && state.size > 512 * 1024 {
        state.file = None;
        let _ = std::fs::rename(&path, dir.join("glance.old.log"));
        state.size = 0;
    }
    if state.file.is_none() {
        let _ = std::fs::create_dir_all(&dir);
        let existing = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if existing > 512 * 1024 {
            let _ = std::fs::rename(&path, dir.join("glance.old.log"));
            state.size = 0;
        } else {
            state.size = existing;
        }
        state.file = OpenOptions::new().create(true).append(true).open(&path).ok();
    }
    if let Some(f) = state.file.as_mut() {
        let msg = format!("{} {line}\n", state::now_unix());
        if f.write_all(msg.as_bytes()).is_ok() {
            state.size += msg.len() as u64;
        } else {
            state.file = None;
        }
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
        if let Ok(exe) = std::env::current_exe() {
            for name in ["glance.exe.old", "glance.exe.new"] {
                match std::fs::remove_file(exe.with_file_name(name)) {
                    Ok(()) => log(&format!("cleanup: removed {name}")),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => log(&format!("cleanup: {name} kept ({err})")),
                }
            }
        }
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
    let cli: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(mode @ ("--base-id" | "--pack")) = cli.first().and_then(|arg| arg.to_str()) {
        use std::path::Path;
        let result = match (mode, cli.as_slice()) {
            ("--base-id", [_, redist, iss, output]) => {
                glance_update::base_id(Path::new(redist), Path::new(iss)).and_then(|id| {
                    std::fs::write(output, format!("{id}\n")).map_err(|err| format!("Write base id: {err}"))
                })
            }
            ("--pack", [_, input, output]) => glance_update::pack_exe(Path::new(input), Path::new(output)),
            _ => Err("Invalid packaging arguments".into()),
        };
        if let Err(err) = result {
            log(&format!("{mode}: {err}"));
            std::process::exit(1);
        }
        return;
    }
    let args: Vec<String> = std::env::args().collect();
    let no_elevate = args.iter().any(|a| a == "--no-elevate");
    // glance.exe --preview <folder>: sample panel and bar as PNG files.
    if let Some(i) = args.iter().position(|a| a == "--preview") {
        unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
        if let Err(e) = preview::run(args.get(i + 1).map(String::as_str).unwrap_or("preview")) { eprintln!("preview: {e}"); std::process::exit(1); }
        return;
    }
    // glance.exe --relaunch <pid>: after a light update, the new exe waits for the old process to end and
    // starts Glance through its task, retrying until the main window exists (a start right after the old
    // one ended can be dropped while the task still counts as running). No console window.
    if let Some(i) = args.iter().position(|a| a == "--relaunch") {
        let pid: u32 = args.get(i + 1).and_then(|p| p.parse().ok()).unwrap_or(0);
        unsafe {
            use windows::Win32::System::Threading::*;
            if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) { let _ = WaitForSingleObject(h, 20_000); let _ = CloseHandle(h); }
        }
        let title = win::wide(app::MAIN_TITLE);
        for n in 0..15 {
            if unsafe { FindWindowW(win::CLASS, PCWSTR(title.as_ptr())) }.map(|h| !h.is_invalid()).unwrap_or(false) { log(&format!("relaunch: Glance running after {n} tries")); return; }
            let ok = elevate::schtasks(&["/Run", "/TN", "Glance"]);
            if n == 0 || !ok { log(&format!("relaunch: schtasks /Run Glance -> {ok}")); }
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
        log("relaunch: Glance did not start");
        return;
    }
    // glance.exe --mouse-diag <file>: mouse settings dump only, no window (read-only).
    if let Some(i) = args.iter().position(|a| a == "--mouse-diag") {
        let _ = std::fs::write(args.get(i + 1).map(String::as_str).unwrap_or("mouse-diag.txt"), glance_mouse::diag());
        return;
    }
    // glance.exe --diag: writes controller diagnostics to the Desktop and opens them (Glance may keep running).
    if args.iter().any(|a| a == "--diag") {
        let desktop = std::env::var("USERPROFILE").map(|p| std::path::PathBuf::from(p).join("Desktop")).unwrap_or_default();
        let file = desktop.join("glance-diag.txt");
        let text = format!("Glance {}\r\n{}\r\n\r\n== Mice ==\r\n{}", env!("CARGO_PKG_VERSION"), glance_battery::probe().replace('\n', "\r\n"), glance_mouse::diag().replace('\n', "\r\n"));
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
