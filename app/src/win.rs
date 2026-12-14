//! Small Win32 helpers: window class, popup creation, DPI, monitors, DWM styling.
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("GlanceWindow");

/// Window class name (for log lines).
pub fn class_of(h: HWND) -> String {
    let mut cls = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut cls) };
    String::from_utf16_lossy(&cls[..n.max(0) as usize])
}

pub fn hinstance() -> HINSTANCE { unsafe { GetModuleHandleW(None).map(|h| HINSTANCE(h.0)).unwrap_or_default() } }

pub fn register_class(proc_: WNDPROC) {
    unsafe {
        let icon = LoadIconW(Some(hinstance()), PCWSTR(1 as _)).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: proc_,
            hInstance: hinstance(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: icon,
            hIconSm: icon,
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

pub fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() }

/// Creates a hidden borderless popup (tool window: no taskbar button).
pub fn popup(title: &str, ex: WINDOW_EX_STYLE, owner: Option<HWND>) -> HWND {
    let t = wide(title);
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | ex,
            CLASS,
            PCWSTR(t.as_ptr()),
            WS_POPUP | WS_CLIPCHILDREN,
            0, 0, 100, 100,
            owner,
            None,
            Some(hinstance()),
            None,
        )
        .unwrap_or_default()
    }
}

/// Dark, rounded Windows 11 frame for a popup (no-op on Windows 10).
pub fn style_dark(hwnd: HWND, rounded: bool) {
    unsafe {
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
        let pref = if rounded { DWMWCP_ROUND } else { DWMWCP_DONOTROUND };
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &pref as *const _ as _, 4);
        let border: u32 = 0x00372F2A; // COLORREF 0x00BBGGRR of #2A2F37
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border as *const _ as _, 4);
    }
}

pub fn dpi_of(hwnd: HWND) -> f32 { unsafe { GetDpiForWindow(hwnd).max(96) as f32 } }

pub fn monitor_dpi(mon: HMONITOR) -> f32 {
    let (mut x, mut y) = (96u32, 96u32);
    unsafe { let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut x, &mut y); }
    x.max(96) as f32
}

#[derive(Clone, Copy, Debug)]
pub struct MonitorInfo { pub handle: HMONITOR, pub rect: RECT, pub work: RECT, pub dpi: f32 }

pub fn monitor_at(x: i32, y: i32) -> MonitorInfo {
    unsafe { monitor_info(MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST)) }
}

pub fn monitor_of(hwnd: HWND) -> MonitorInfo { unsafe { monitor_info(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)) } }

pub fn monitor_info(h: HMONITOR) -> MonitorInfo {
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { let _ = GetMonitorInfoW(h, &mut mi); }
    MonitorInfo { handle: h, rect: mi.rcMonitor, work: mi.rcWork, dpi: monitor_dpi(h) }
}

/// True when (x, y) lies on some connected monitor.
pub fn point_on_screen(x: i32, y: i32) -> bool {
    unsafe { !MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL).is_invalid() }
}

pub fn cursor() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe { let _ = GetCursorPos(&mut p); }
    (p.x, p.y)
}

pub fn window_rect(hwnd: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe { let _ = GetWindowRect(hwnd, &mut r); }
    r
}

pub fn place(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, topmost: bool, show: bool) {
    unsafe {
        let after = if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
        let mut flags = SWP_NOACTIVATE;
        if show { flags |= SWP_SHOWWINDOW; }
        let _ = SetWindowPos(hwnd, Some(after), x, y, w, h, flags);
    }
}

pub fn is_visible(hwnd: HWND) -> bool { unsafe { IsWindowVisible(hwnd).as_bool() } }

pub fn hide(hwnd: HWND) { unsafe { let _ = ShowWindow(hwnd, SW_HIDE); } }

/// Clamps a window into the whole monitor it mostly sits on (the taskbar area is allowed).
pub fn clamp_to_monitor(x: i32, y: i32, w: i32, h: i32) -> (i32, i32) {
    let m = monitor_at(x + w / 2, y + h / 2).rect;
    (x.max(m.left).min(m.right - w), y.max(m.top).min(m.bottom - h))
}


/// A window covers its whole monitor and is currently in the foreground (game, video, presentation).
/// Background windows, desktop hosts (wallpaper64, WorkerW, Progman) and Windows flyouts are ignored.
pub fn fullscreen_monitors(ours: &[HWND]) -> Vec<HMONITOR> {
    let mut full = Vec::new();
    unsafe {
        let fg = GetForegroundWindow();
        if !fg.is_invalid() && !ours.contains(&fg) && IsWindowVisible(fg).as_bool() && !IsIconic(fg).as_bool() {
            let ex = GetWindowLongW(fg, GWL_EXSTYLE) as u32;
            if ex & (WS_EX_TRANSPARENT.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) == 0 {
                let mut cloaked = 0u32;
                let _ = windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(
                    fg,
                    windows::Win32::Graphics::Dwm::DWMWA_CLOAKED,
                    &mut cloaked as *mut u32 as *mut _,
                    4,
                );
                if cloaked == 0 {
                    let cls = class_of(fg);
                    let ignored = matches!(
                        cls.as_str(),
                        "WorkerW"
                            | "Progman"
                            | "Shell_TrayWnd"
                            | "Shell_SecondaryTrayWnd"
                            | "Windows.UI.Core.CoreWindow"
                            | "XamlExplorerHostWindow"
                            | "NotifyIconOverflowWindow"
                            | "TopLevelWindowForOverflowXamlIsland"
                            | "ControlCenterWindow"
                    ) || cls.to_ascii_lowercase().contains("wallpaper");
                    if !ignored {
                        let r = window_rect(fg);
                        if r.right - r.left >= 200 && r.bottom - r.top >= 200 {
                            let m = monitor_of(fg);
                            let style = GetWindowLongW(fg, GWL_STYLE) as u32;
                            let covers = r.left <= m.rect.left
                                && r.top <= m.rect.top
                                && r.right >= m.rect.right
                                && r.bottom >= m.rect.bottom;
                            if covers && style & WS_CAPTION.0 != WS_CAPTION.0 {
                                full.push(m.handle);
                            }
                        }
                    }
                }
            }
        }
        // Exclusive full screen (D3D) or presentation mode: the foreground window's monitor.
        use windows::Win32::UI::Shell::*;
        if let Ok(state) = SHQueryUserNotificationState() {
            if state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE {
                let m = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
                if !full.contains(&m) { full.push(m); }
            }
        }
    }
    full
}

pub fn fullscreen_app_active(ours: &[HWND]) -> Option<HMONITOR> { fullscreen_monitors(ours).into_iter().next() }

/// Windows uses a light taskbar ("SystemUsesLightTheme" = 1).
pub fn light_taskbar() -> bool {
    use windows::Win32::System::Registry::*;
    let mut v: u32 = 0;
    let mut sz = 4u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut _ as _),
            Some(&mut sz),
        )
        .is_ok()
            && v == 1
    }
}

pub fn invalidate(hwnd: HWND) { unsafe { let _ = InvalidateRect(Some(hwnd), None, false); } }

pub fn set_timer(hwnd: HWND, id: usize, ms: u32) { unsafe { SetTimer(Some(hwnd), id, ms, None); } }
pub fn kill_timer(hwnd: HWND, id: usize) { unsafe { let _ = KillTimer(Some(hwnd), id); } }

pub fn track_leave(hwnd: HWND) {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
    unsafe { let _ = TrackMouseEvent(&mut t); }
}

pub fn lparam_xy(lp: LPARAM) -> (i32, i32) { ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32) }
