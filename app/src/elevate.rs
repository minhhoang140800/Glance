//! Elevation: Glance runs elevated through the scheduled task "Glance" (created by the installer),
//! so it starts at sign-in and from the Start menu without a UAC prompt.
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// On-demand task (no trigger): used to start Glance elevated from the Start menu.
pub const TASK_NAME: &str = "Glance";
/// Logon-trigger task: autostart. Disabled when the user turns autostart off.
pub const AUTOSTART_TASK: &str = "Glance Autostart";

pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() { return false; }
        let mut e = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(token, TokenElevation, Some(&mut e as *mut _ as _), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut len).is_ok();
        let _ = CloseHandle(token);
        ok && e.TokenIsElevated != 0
    }
}

fn schtasks(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("schtasks.exe")
        .args(args)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn task_exists() -> bool { schtasks(&["/Query", "/TN", TASK_NAME]) }

/// Starts the elevated copy through the task. True when the task ran.
pub fn run_task() -> bool { schtasks(&["/Run", "/TN", TASK_NAME]) }

/// Enables or disables autostart (the on-demand task stays, so Start-menu launches keep working).
pub fn set_autostart(on: bool) -> bool {
    schtasks(&["/Change", "/TN", AUTOSTART_TASK, if on { "/ENABLE" } else { "/DISABLE" }])
}

pub fn autostart_enabled() -> Option<bool> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("schtasks.exe")
        .args(["/Query", "/TN", AUTOSTART_TASK, "/FO", "CSV", "/NH"])
        .creation_flags(0x0800_0000)
        .output()
        .ok()?;
    if !out.status.success() { return None; }
    let s = String::from_utf8_lossy(&out.stdout).to_lowercase();
    Some(!s.contains("disabled"))
}
