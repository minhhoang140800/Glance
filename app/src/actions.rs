//! Quick actions: open apps / folders (de-elevated), mute, media keys, copy snippets.
use windows::core::{Interface, BSTR, PCWSTR};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::win::wide;

/// Opens a file, app or folder as the normal (non-elevated) user, through the desktop shell.
/// Falls back to a direct ShellExecute when the shell is not reachable.
pub fn open(path: &str) -> Result<(), String> {
    if path.trim().is_empty() { return Err("No path set".into()); }
    if crate::elevate::is_elevated() {
        match open_via_shell(path) {
            Ok(()) => return Ok(()),
            Err(e) => crate::log(&format!("shell launch failed ({e}), launching directly")),
        }
    }
    let p = wide(path);
    let r = unsafe { ShellExecuteW(None, windows::core::w!("open"), PCWSTR(p.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    if r.0 as isize > 32 { Ok(()) } else { Err(format!("Could not open {path}")) }
}

fn open_via_shell(path: &str) -> windows::core::Result<()> {
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        let loc = VARIANT::from(CSIDL_DESKTOP as i32);
        let empty = VARIANT::default();
        let mut hwnd = 0i32;
        let disp = windows.FindWindowSW(&loc, &empty, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)?;
        let sp: windows::Win32::System::Com::IServiceProvider = disp.cast()?;
        let browser: IShellBrowser = sp.QueryService(&SID_STopLevelBrowser)?;
        let view = browser.QueryActiveShellView()?;
        let bg: windows::Win32::System::Com::IDispatch = view.GetItemObject(SVGIO_BACKGROUND)?;
        let folder_view: IShellFolderViewDual = bg.cast()?;
        let app = folder_view.Application()?;
        let shell: IShellDispatch2 = app.cast()?;
        let dir = std::path::Path::new(path).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        shell.ShellExecute(&BSTR::from(path), &VARIANT::from(""), &VARIANT::from(dir.as_str()), &VARIANT::from("open"), &VARIANT::from(SW_SHOWNORMAL.0))?;
        Ok(())
    }
}

fn endpoint() -> windows::core::Result<IAudioEndpointVolume> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
        dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
    }
}

pub fn is_muted() -> bool { endpoint().and_then(|e| unsafe { e.GetMute() }).map(|b| b.as_bool()).unwrap_or(false) }

pub fn toggle_mute() -> Result<bool, String> {
    let e = endpoint().map_err(|e| format!("No audio output: {e}"))?;
    unsafe {
        let m = e.GetMute().map(|b| b.as_bool()).unwrap_or(false);
        e.SetMute(!m, std::ptr::null()).map_err(|e| e.to_string())?;
        Ok(!m)
    }
}

pub fn media_key(vk: VIRTUAL_KEY) {
    let mk = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    };
    let inputs = [mk(KEYEVENTF_EXTENDEDKEY), mk(KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP)];
    unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32); }
}

pub fn play_pause() { media_key(VK_MEDIA_PLAY_PAUSE) }
pub fn next_track() { media_key(VK_MEDIA_NEXT_TRACK) }

struct Clip;
impl Clip {
    fn open(owner: HWND) -> Result<Clip, String> {
        for _ in 0..10 {
            if unsafe { OpenClipboard(Some(owner)) }.is_ok() {
                unsafe { let _ = EmptyClipboard(); }
                return Ok(Clip);
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        Err("The clipboard is busy".into())
    }
    fn put(&self, format: u32, bytes: &[u8]) -> Result<(), String> {
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| e.to_string())?;
            let p = GlobalLock(h) as *mut u8;
            if p.is_null() { let _ = GlobalFree(Some(h)); return Err("GlobalLock failed".into()); }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            let _ = GlobalUnlock(h);
            // On success the clipboard owns the block; on failure it is still ours to free.
            if let Err(e) = SetClipboardData(format, Some(HANDLE(h.0))) { let _ = GlobalFree(Some(h)); return Err(e.to_string()); }
            Ok(())
        }
    }
}
impl Drop for Clip { fn drop(&mut self) { unsafe { let _ = CloseClipboard(); } } }

pub fn copy_text(owner: HWND, text: &str) -> Result<(), String> {
    let w: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = unsafe { std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2) };
    let c = Clip::open(owner)?;
    c.put(CF_UNICODETEXT.0 as u32, bytes)
}

/// Copies an image file: CF_DIB (32-bit) for every app, plus the original bytes as "PNG" when it is one.
pub fn copy_image(owner: HWND, path: &str) -> Result<(), String> {
    let (w, h, bgra) = crate::imageio::load_bgra(path)?;
    let mut dib = Vec::with_capacity(40 + bgra.len());
    let header = windows::Win32::Graphics::Gdi::BITMAPINFOHEADER {
        biSize: 40, biWidth: w as i32, biHeight: h as i32, biPlanes: 1, biBitCount: 32,
        biCompression: 0, biSizeImage: (w * h * 4) as u32, ..Default::default()
    };
    dib.extend_from_slice(unsafe { std::slice::from_raw_parts(&header as *const _ as *const u8, 40) });
    for row in (0..h).rev() { dib.extend_from_slice(&bgra[row * w * 4..(row + 1) * w * 4]); }
    let png = std::fs::read(path).ok().filter(|b| b.starts_with(b"\x89PNG"));
    let c = Clip::open(owner)?;
    c.put(windows::Win32::System::Ole::CF_DIB.0 as u32, &dib)?;
    if let Some(png) = png {
        let fmt = unsafe { RegisterClipboardFormatW(windows::core::w!("PNG")) };
        if fmt != 0 { let _ = c.put(fmt, &png); }
    }
    Ok(())
}

/// Large shell icon of a file (cached by the caller). Caller owns the HICON.
pub fn file_icon(path: &str) -> Option<HICON> {
    if path.trim().is_empty() { return None; }
    let p = wide(path);
    let mut info = SHFILEINFOW::default();
    let r = unsafe {
        SHGetFileInfoW(PCWSTR(p.as_ptr()), windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(0), Some(&mut info), std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | SHGFI_LARGEICON)
    };
    if r == 0 || info.hIcon.is_invalid() { None } else { Some(info.hIcon) }
}

pub fn _bstr(_: &BSTR) {}
