use std::path::PathBuf;

use glance_capture::{run, CaptureOptions};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

fn main() -> Result<(), String> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
            .map_err(|error| format!("Set process DPI awareness: {error}"))?;
    }
    let profile = std::env::var_os("USERPROFILE").ok_or("USERPROFILE is missing")?;
    let options = CaptureOptions {
        default_color: 0xE5484D,
        accent: 0x72DDB5,
        save_dir: PathBuf::from(profile).join("Pictures").join("Glance"),
        qr_only: std::env::args_os().any(|a| a == "--qr"),
    };
    println!("{:?}", run(&options)?);
    Ok(())
}
