//! Low-level keyboard hook used only for plain Print Screen when another app (Snipping Tool) already
//! registered it as a hotkey. The hook swallows the key and posts WM_APP_PRTSC to the main window.
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_APP_PRTSC: u32 = WM_APP + 6;

static HOOK: AtomicIsize = AtomicIsize::new(0);
static TARGET: AtomicIsize = AtomicIsize::new(0);

fn down(vk: VIRTUAL_KEY) -> bool { (unsafe { GetAsyncKeyState(vk.0 as i32) } as u16) & 0x8000 != 0 }

unsafe extern "system" fn proc_(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        if k.vkCode == VK_SNAPSHOT.0 as u32 && !(down(VK_CONTROL) || down(VK_SHIFT) || down(VK_MENU) || down(VK_LWIN) || down(VK_RWIN)) {
            let msg = wp.0 as u32;
            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                let t = TARGET.load(Ordering::Relaxed);
                unsafe { let _ = PostMessageW(Some(HWND(t as _)), WM_APP_PRTSC, WPARAM(0), LPARAM(0)); }
            }
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

pub fn install(target: HWND) -> bool {
    TARGET.store(target.0 as isize, Ordering::Relaxed);
    if HOOK.load(Ordering::Relaxed) != 0 { return true; }
    match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(proc_), Some(crate::win::hinstance()), 0) } {
        Ok(h) => { HOOK.store(h.0 as isize, Ordering::Relaxed); true }
        Err(e) => { crate::log(&format!("keyboard hook failed: {e}")); false }
    }
}

pub fn uninstall() {
    let h = HOOK.swap(0, Ordering::Relaxed);
    if h != 0 { unsafe { let _ = UnhookWindowsHookEx(HHOOK(h as _)); } }
}
