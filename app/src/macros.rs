//! Mouse button macros. A low-level mouse hook (own thread) swallows the middle / back / forward
//! button when the active mouse profile binds it, and a player thread sends the bound keys with
//! SendInput. Injected input (our own and other tools') is never intercepted.
//!
//! Syntax of a binding (steps separated by commas):
//!   Ctrl+C            one combo; held as long as the button is held
//!   Enter, P          several steps, played once per press
//!   Shift+A, 100ms    a pause
//!   "some text"       typed as text
//!   Click / RightClick / MiddleClick   mouse clicks
//!   Capture           Glance region capture
use crate::config::{ButtonBind, MButton};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Combo { mods: Vec<u16>, key: u16 },
    Delay(u32),
    Text(String),
    Click(u8),
    Capture,
}

const MODS: [(&str, u16); 8] = [("ctrl", 0x11), ("control", 0x11), ("shift", 0x10), ("alt", 0x12), ("win", 0x5B), ("lctrl", 0xA2), ("rctrl", 0xA3), ("lshift", 0xA0)];

fn key_vk(name: &str) -> Option<u16> {
    let n = name.trim().to_ascii_lowercase().replace(' ', "");
    if n.chars().count() == 1 {
        let c = n.chars().next()?;
        if c.is_ascii_alphanumeric() { return Some(c.to_ascii_uppercase() as u16); }
        return Some(match c { '-' => 0xBD, '=' => 0xBB, '[' => 0xDB, ']' => 0xDD, '\\' => 0xDC, ';' => 0xBA, '\'' => 0xDE, '.' => 0xBE, '/' => 0xBF, '`' => 0xC0, _ => return None });
    }
    if let Some(f) = n.strip_prefix('f').and_then(|d| d.parse::<u16>().ok()) { if (1..=24).contains(&f) { return Some(0x6F + f); } }
    if let Some(d) = n.strip_prefix("num").and_then(|d| d.parse::<u16>().ok()) { if d <= 9 { return Some(0x60 + d); } }
    Some(match n.as_str() {
        "enter" | "return" => 0x0D, "esc" | "escape" => 0x1B, "tab" => 0x09, "space" => 0x20, "backspace" => 0x08,
        "delete" | "del" => 0x2E, "insert" | "ins" => 0x2D, "home" => 0x24, "end" => 0x23, "pageup" | "pgup" => 0x21,
        "pagedown" | "pgdn" => 0x22, "up" => 0x26, "down" => 0x28, "left" => 0x25, "right" => 0x27,
        "printscreen" | "prtsc" | "prtscn" | "print" => 0x2C, "pause" => 0x13, "capslock" => 0x14, "numlock" => 0x90,
        "scrolllock" => 0x91, "menu" | "apps" => 0x5D, "comma" => 0xBC, "plus" => 0xBB, "minus" => 0xBD,
        "volumeup" | "volup" => 0xAF, "volumedown" | "voldown" => 0xAE, "mute" => 0xAD, "playpause" | "play" => 0xB3,
        "next" | "nexttrack" => 0xB0, "prev" | "previous" | "prevtrack" => 0xB1,
        _ => return MODS.iter().find(|(m, _)| *m == n).map(|(_, v)| *v),
    })
}

/// Parses a binding; Err names the part that is not understood.
pub fn parse(text: &str) -> Result<Vec<Step>, String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => { quoted = !quoted; cur.push(c); }
            ',' if !quoted => { parts.push(std::mem::take(&mut cur)); }
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    let mut steps = Vec::new();
    for raw in parts {
        let p = raw.trim();
        if p.is_empty() { continue; }
        let low = p.to_ascii_lowercase();
        if let Some(t) = p.strip_prefix('"') {
            steps.push(Step::Text(t.strip_suffix('"').unwrap_or(t).to_string()));
        } else if let Some(ms) = low.strip_suffix("ms").and_then(|n| n.trim().parse::<u32>().ok()) {
            steps.push(Step::Delay(ms.min(10_000)));
        } else if low == "capture" {
            steps.push(Step::Capture);
        } else if matches!(low.as_str(), "click" | "leftclick" | "lclick") {
            steps.push(Step::Click(0));
        } else if matches!(low.as_str(), "rightclick" | "rclick") {
            steps.push(Step::Click(1));
        } else if matches!(low.as_str(), "middleclick" | "mclick") {
            steps.push(Step::Click(2));
        } else {
            // "Ctrl+Shift+S"; a lone "+" key is written "Plus".
            let names: Vec<&str> = p.split('+').map(str::trim).filter(|s| !s.is_empty()).collect();
            if names.is_empty() { return Err(format!("\"{p}\"")); }
            let mut vks = Vec::new();
            for n in &names { vks.push(key_vk(n).ok_or_else(|| format!("\"{n}\""))?); }
            let key = vks.pop().unwrap();
            steps.push(Step::Combo { mods: vks, key });
        }
    }
    if steps.is_empty() { return Err("empty".into()); }
    Ok(steps)
}

/// Top-level steps of a binding as written ("Enter", "100ms", "\"a, b\""), for the step editor.
pub fn split(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => { quoted = !quoted; cur.push(c); }
            ',' if !quoted => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    parts.into_iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
}

/// Name of a virtual key in binding syntax (inverse of the parser), None for keys it cannot write.
pub fn vk_text(vk: u16) -> Option<String> {
    Some(match vk {
        0x41..=0x5A | 0x30..=0x39 => char::from_u32(vk as u32)?.to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x0D => "Enter".into(), 0x1B => "Esc".into(), 0x09 => "Tab".into(), 0x20 => "Space".into(), 0x08 => "Backspace".into(),
        0x2E => "Delete".into(), 0x2D => "Insert".into(), 0x24 => "Home".into(), 0x23 => "End".into(), 0x21 => "PageUp".into(),
        0x22 => "PageDown".into(), 0x26 => "Up".into(), 0x28 => "Down".into(), 0x25 => "Left".into(), 0x27 => "Right".into(),
        0x2C => "PrintScreen".into(), 0x13 => "Pause".into(), 0x14 => "CapsLock".into(), 0x5D => "Menu".into(),
        0xBD => "-".into(), 0xBB => "=".into(), 0xDB => "[".into(), 0xDD => "]".into(), 0xDC => "\\".into(), 0xBA => ";".into(),
        0xDE => "'".into(), 0xBE => ".".into(), 0xBF => "/".into(), 0xC0 => "`".into(), 0xBC => "Comma".into(),
        0xAF => "VolumeUp".into(), 0xAE => "VolumeDown".into(), 0xAD => "Mute".into(), 0xB3 => "PlayPause".into(), 0xB0 => "Next".into(), 0xB1 => "Prev".into(),
        _ => return None,
    })
}

// ---------------------------------------------------------------- playing

fn extended(vk: u16) -> bool { matches!(vk, 0x21..=0x28 | 0x2D | 0x2E | 0x5B | 0x5C | 0x5D | 0xA3 | 0xA5 | 0x90 | 0x2C | 0xAD..=0xB3) }

fn key_input(vk: u16, up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
    let mut flags = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
    if extended(vk) { flags |= KEYEVENTF_EXTENDEDKEY; }
    // Games that read the keyboard directly (raw input / DirectInput: GTA V...) ignore keys sent
    // as virtual-key codes; a scan code reaches them like a real key press.
    // Print Screen and media keys stay virtual-key codes (their scan codes map to other keys).
    let vk_field = if scan != 0 && !matches!(vk, 0x2C | 0xAD..=0xB3) { flags |= KEYEVENTF_SCANCODE; 0 } else { vk };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk_field), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

fn send(inputs: &[INPUT]) { if !inputs.is_empty() { unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32); } } }

fn combo(mods: &[u16], key: u16, down: bool, up: bool) {
    let mut v = Vec::new();
    if down { for m in mods { v.push(key_input(*m, false)); } v.push(key_input(key, false)); }
    if up { v.push(key_input(key, true)); for m in mods.iter().rev() { v.push(key_input(*m, true)); } }
    send(&v);
}

fn click(b: u8) {
    let (d, u) = match b { 1 => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP), 2 => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP), _ => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP) };
    let mk = |f| INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: f, ..Default::default() } } };
    send(&[mk(d), mk(u)]);
}

fn text(t: &str) {
    let mut v = Vec::new();
    for u in t.encode_utf16() {
        for up in [false, true] {
            let flags = KEYEVENTF_UNICODE | if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
            v.push(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: u, dwFlags: flags, time: 0, dwExtraInfo: 0 } } });
        }
    }
    send(&v);
}

fn play(steps: &[Step], stop: &AtomicBool) {
    for (i, s) in steps.iter().enumerate() {
        if stop.load(Ordering::Relaxed) && i > 0 { return; }
        match s {
            Step::Combo { mods, key } => combo(mods, *key, true, true),
            Step::Delay(ms) => std::thread::sleep(std::time::Duration::from_millis(*ms as u64)),
            Step::Text(t) => text(t),
            Step::Click(b) => click(*b),
            Step::Capture => post_capture(),
        }
        // Games poll input; a short gap keeps consecutive keys apart.
        if i + 1 < steps.len() && !matches!(s, Step::Delay(_)) { std::thread::sleep(std::time::Duration::from_millis(15)); }
    }
}

static MAIN: AtomicIsize = AtomicIsize::new(0);
fn post_capture() {
    let h = MAIN.load(Ordering::Relaxed);
    if h != 0 { unsafe { let _ = PostMessageW(Some(HWND(h as _)), crate::keyhook::WM_APP_PRTSC, WPARAM(0), LPARAM(0)); } }
}

struct Bound { steps: Vec<Step>, repeat: bool, interval: u32 }

static BINDS: RwLock<[Option<Arc<Bound>>; 4]> = RwLock::new([None, None, None, None]);
/// Buttons whose press we swallowed: their release must be swallowed too.
static HELD: [AtomicBool; 4] = [AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false)];
static EVENTS: OnceLock<Mutex<Sender<(usize, bool)>>> = OnceLock::new();
static HOOK_THREAD: OnceLock<u32> = OnceLock::new();

fn slot(b: MButton) -> usize { match b { MButton::Middle => 0, MButton::Back => 1, MButton::Forward => 2, MButton::Dpi => 3 } }

/// Bindings of the active profile (None = the button keeps its normal action). Starts the hook the
/// first time anything is bound.
/// The DPI button of a Logitech G mouse reaches Glance as F13 (written into the mouse).
pub fn set(main: HWND, binds: [(MButton, Option<ButtonBind>); 4]) {
    MAIN.store(main.0 as isize, Ordering::Relaxed);
    let mut any = false;
    let mut w = BINDS.write().unwrap();
    for (b, bind) in binds {
        w[slot(b)] = bind.and_then(|bb| {
            let steps = parse(&bb.keys).ok()?;
            any = true;
            Some(Arc::new(Bound { steps, repeat: bb.repeat, interval: bb.interval_ms.clamp(10, 1000) }))
        });
    }
    drop(w);
    if any { start(); }
}

fn start() {
    HOOK_THREAD.get_or_init(|| {
        let (tx, rx) = channel::<(usize, bool)>();
        let _ = EVENTS.set(Mutex::new(tx));
        std::thread::spawn(move || player(rx));
        let (idtx, idrx) = channel();
        std::thread::spawn(move || unsafe {
            let _ = idtx.send(GetCurrentThreadId());
            // Windows silently drops a low-level hook that answers too slowly (busy machine), and the
            // buttons fall back to back / forward. This thread only runs the hooks, at high priority,
            // and puts them in again every 15 s.
            use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
            let install = || {
                let m = SetWindowsHookExW(WH_MOUSE_LL, Some(hook_proc), Some(crate::win::hinstance()), 0);
                if let Err(e) = &m { crate::log(&format!("mouse hook failed: {e}")); }
                let k = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), Some(crate::win::hinstance()), 0);
                if let Err(e) = &k { crate::log(&format!("F13 hook failed: {e}")); }
                (m.ok(), k.ok())
            };
            let mut hooks = install();
            let _ = SetTimer(None, 0, 15_000, None);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_TIMER {
                    if let Some(h) = hooks.0 { let _ = UnhookWindowsHookEx(h); }
                    if let Some(h) = hooks.1 { let _ = UnhookWindowsHookEx(h); }
                    hooks = install();
                }
            }
        });
        idrx.recv().unwrap_or(0)
    });
}

unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let m = unsafe { &*(lp.0 as *const MSLLHOOKSTRUCT) };
        if m.flags & LLMHF_INJECTED == 0 {
            let msg = wp.0 as u32;
            let x = (m.mouseData >> 16) as u16;
            let ev = match msg {
                WM_MBUTTONDOWN => Some((0, true)),
                WM_MBUTTONUP => Some((0, false)),
                WM_XBUTTONDOWN | WM_XBUTTONUP => Some((if x == XBUTTON1 { 1 } else { 2 }, msg == WM_XBUTTONDOWN)),
                _ => None,
            };
            if let Some((s, down)) = ev {
                let bound = BINDS.read().map(|b| b[s].is_some()).unwrap_or(false);
                let take = if down { bound } else { HELD[s].load(Ordering::Relaxed) };
                if take {
                    HELD[s].store(down, Ordering::Relaxed);
                    if let Some(tx) = EVENTS.get() { let _ = tx.lock().map(|t| t.send((s, down))); }
                    return LRESULT(1);
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

unsafe extern "system" fn key_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        if k.vkCode == 0x7C && (k.flags.0 & LLKHF_INJECTED.0) == 0 && BINDS.read().map(|b| b[3].is_some()).unwrap_or(false) {
            let down = matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            // Auto-repeat of a held key: only the first press counts.
            if !(down && HELD[3].load(Ordering::Relaxed)) {
                HELD[3].store(down, Ordering::Relaxed);
                if let Some(tx) = EVENTS.get() { let _ = tx.lock().map(|t| t.send((3, down))); }
            }
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

fn player(rx: std::sync::mpsc::Receiver<(usize, bool)>) {
    // Per button: stop flag of the running repeat / held combo to release.
    let mut stops: [Option<Arc<AtomicBool>>; 4] = [None, None, None, None];
    let mut held: [Option<(Vec<u16>, u16)>; 4] = [None, None, None, None];
    while let Ok((s, down)) = rx.recv() {
        if !down {
            if let Some(f) = stops[s].take() { f.store(true, Ordering::Relaxed); }
            if let Some((mods, key)) = held[s].take() { combo(&mods, key, false, true); }
            continue;
        }
        let Some(b) = BINDS.read().ok().and_then(|b| b[s].clone()) else { continue };
        if b.repeat {
            let stop = Arc::new(AtomicBool::new(false));
            stops[s] = Some(stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    play(&b.steps, &stop);
                    std::thread::sleep(std::time::Duration::from_millis(b.interval as u64));
                }
            });
        } else if let [Step::Combo { mods, key }] = b.steps.as_slice() {
            if mods.is_empty() {
                // A single key behaves like the key itself: down with the button, up with it.
                combo(mods, *key, true, false);
                held[s] = Some((mods.clone(), *key));
            } else {
                // A shortcut (Ctrl+V...) is tapped at once, like G HUB does. Held with the button,
                // Ctrl stayed down long enough for other input (arrows sent by an IME such as EVKey)
                // to become Ctrl+arrow, which jumps to the edge of a sheet.
                combo(mods, *key, true, true);
            }
        } else {
            let b = b.clone();
            std::thread::spawn(move || play(&b.steps, &AtomicBool::new(false)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_combos_delays_text() {
        assert_eq!(parse("Ctrl+C").unwrap(), vec![Step::Combo { mods: vec![0x11], key: 0x43 }]);
        assert_eq!(parse("Enter, P").unwrap(), vec![Step::Combo { mods: vec![], key: 0x0D }, Step::Combo { mods: vec![], key: 0x50 }]);
        assert_eq!(parse("Shift+A, 100ms, \"a, b\"").unwrap(), vec![Step::Combo { mods: vec![0x10], key: 0x41 }, Step::Delay(100), Step::Text("a, b".into())]);
        assert_eq!(parse("print screen").unwrap(), vec![Step::Combo { mods: vec![], key: 0x2C }]);
        assert_eq!(parse("Capture, click").unwrap(), vec![Step::Capture, Step::Click(0)]);
        assert_eq!(parse("Ctrl+Shift+F13").unwrap(), vec![Step::Combo { mods: vec![0x11, 0x10], key: 0x7C }]);
        assert!(parse("Ctrl+Nope").is_err());
        assert!(parse("  ").is_err());
        assert_eq!(split("Enter, 50ms, \"a, b\", P"), vec!["Enter", "50ms", "\"a, b\"", "P"]);
        for vk in [0x41u16, 0x7C, 0x2C, 0x0D, 0xBC, 0xDC, 0xAF] { let t = vk_text(vk).unwrap(); assert_eq!(parse(&t).unwrap(), vec![Step::Combo { mods: vec![], key: vk }], "{t}"); }
    }
}
