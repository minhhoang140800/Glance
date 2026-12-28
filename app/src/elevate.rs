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

pub fn schtasks(args: &[&str]) -> bool {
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

/// Runs `exe args` elevated through a one-shot scheduled task, so it lives outside Glance's own task
/// job (a child process would be killed when Glance exits) and needs no UAC prompt.
pub fn run_detached(exe: &std::path::Path, args: &str) -> Result<(), String> {
    const NAME: &str = "Glance Update";
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    // schtasks rejects an XML encoding declaration in a UTF-8 file, so none is written.
    let xml = format!(
        r#"<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Principals><Principal id="U"><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><ExecutionTimeLimit>PT1H</ExecutionTimeLimit></Settings>
  <Actions Context="U"><Exec><Command>{}</Command><Arguments>{}</Arguments></Exec></Actions>
</Task>"#,
        esc(&exe.to_string_lossy()),
        esc(args)
    );
    let file = std::env::temp_dir().join("glance-update-task.xml");
    std::fs::write(&file, xml).map_err(|e| e.to_string())?;
    let file_s = file.to_string_lossy().into_owned();
    let ok = schtasks(&["/Create", "/TN", NAME, "/XML", &file_s, "/F"]) && schtasks(&["/Run", "/TN", NAME]);
    let _ = std::fs::remove_file(&file);
    if ok { Ok(()) } else { Err("Could not start the installer".into()) }
}
