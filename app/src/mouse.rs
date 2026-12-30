//! Mouse configuration at run time: one worker thread owns the glance_mouse calls (they block), the
//! UI thread decides which profile each mouse should use (foreground app, or the tab being edited
//! in Settings) and sends it over. The worker also re-applies the profile when a mouse comes back
//! (power cycle, receiver or cable plugged) and keeps the onboard slot of ATK mice in sync.
use crate::config::{MouseCfg, MouseProfile};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_APP_MOUSE: u32 = WM_APP + 41;
pub const WM_APP_FOREGROUND: u32 = WM_APP + 42;

#[derive(Clone, Debug)]
pub struct Live {
    pub mouse: glance_mouse::Mouse,
    /// Profile index (0-based) last applied by Glance.
    pub active: usize,
    pub status: glance_mouse::Status,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub mice: Vec<Live>,
    pub scanned: bool,
    /// Settings read from a mouse seen for the first time: (key, name, one per onboard slot).
    pub imports: Vec<(String, String, Vec<glance_mouse::Settings>)>,
    /// Keyboards whose lighting Glance sets, with what they show now.
    pub keyboards: Vec<KbdLive>,
    /// BIGBIG WON controllers: settings as read and as being edited.
    pub pads: Vec<PadLive>,
}

#[derive(Clone, Debug)]
pub struct PadLive {
    pub pad: glance_mouse::bigbig::Pad,
    /// As read from the controller (None until read).
    pub now: Option<glance_mouse::bigbig::Config>,
    /// Edited in Settings, sent with "Save to controller".
    pub edit: Option<glance_mouse::bigbig::Config>,
    pub busy: Option<String>,
    pub error: Option<String>,
}

impl PadLive {
    pub fn changed(&self) -> bool { self.edit.is_some() && self.edit != self.now }
}

#[derive(Clone, Debug)]
pub struct KbdLive {
    pub kb: glance_mouse::akko::Keyboard,
    pub light: Option<glance_mouse::akko::Light>,
    pub error: Option<String>,
    /// Key map of the active profile once read: base and Fn layers (edited in place until saved),
    /// and the layers as they were before Glance changed anything (from the backup).
    pub profile: Option<u8>,
    pub base: Option<Vec<glance_mouse::akko::KeyCode>>,
    pub fnl: Option<Vec<glance_mouse::akko::KeyCode>>,
    pub orig_base: Option<Vec<glance_mouse::akko::KeyCode>>,
    pub orig_fn: Option<Vec<glance_mouse::akko::KeyCode>>,
    /// A long operation in progress ("Reading keys…").
    pub busy: Option<String>,
    /// (Fn layer, slot) changed in `base` / `fnl` and not yet confirmed written.
    pub pending: Vec<(bool, u8)>,
}

impl KbdLive {
    pub fn new(kb: glance_mouse::akko::Keyboard, light: Result<glance_mouse::akko::Light, String>) -> KbdLive {
        // Boards whose lighting Glance does not set have no lighting error to show.
        let error = if glance_mouse::akko::has_lighting(&kb) { light.as_ref().err().cloned() } else { None };
        KbdLive { kb, light: light.as_ref().ok().copied(), error, profile: None, base: None, fnl: None, orig_base: None, orig_fn: None, busy: None, pending: Vec::new() }
    }
}

/// Key-map layer as saved before Glance's first change (kept in %APPDATA%\Glance\akko-backup).
/// Err when no backup could be kept on disk: the layer is then not written (the original would be
/// lost). Keyboards have no serial number, so the backup is per model and profile.
fn layer_backup(kb: &glance_mouse::akko::Keyboard, profile: u8, fn_layer: bool, now: &[glance_mouse::akko::KeyCode]) -> Result<Vec<glance_mouse::akko::KeyCode>, String> {
    let dir = crate::config::Config::dir().join("akko-backup");
    let file = dir.join(format!("{}-p{}-{}.bin", kb.key.replace(':', "_"), profile, if fn_layer { "fn" } else { "base" }));
    if let Ok(b) = std::fs::read(&file) { if b.len() == 512 { return Ok(b.chunks(4).map(|c| [c[0], c[1], c[2], c[3]]).collect()); } }
    std::fs::create_dir_all(&dir).map_err(|e| format!("backup folder: {e}"))?;
    let bytes: Vec<u8> = now.iter().flatten().copied().collect();
    std::fs::write(&file, &bytes).map_err(|e| format!("backup: {e}"))?;
    if std::fs::read(&file).ok().as_deref() != Some(&bytes[..]) { return Err("backup did not read back".into()); }
    Ok(now.to_vec())
}

enum Cmd {
    Scan,
    /// Make `profile` active on mouse `key` with these settings; `store` = the user edited it,
    /// `temp` = only while a screenshot is taken (the DPI stage in use comes back afterwards).
    Apply { key: String, profile: usize, s: glance_mouse::Settings, store: bool, temp: bool },
    /// Glance stops setting mouse `key` (it is not given its profile again when it comes back).
    Release { key: String },
    /// New lighting for keyboard `key`.
    Light { kb: glance_mouse::akko::Keyboard, light: glance_mouse::akko::Light },
    KbdLoad { kb: glance_mouse::akko::Keyboard },
    KbdSave { kb: glance_mouse::akko::Keyboard, base: Option<Vec<glance_mouse::akko::KeyCode>>, fnl: Option<Vec<glance_mouse::akko::KeyCode>> },
    KbdPicture { kb: glance_mouse::akko::Keyboard, colors: Vec<u32> },
    PadRead { key: String },
    PadSave { key: String, now: glance_mouse::bigbig::Config, want: glance_mouse::bigbig::Config },
}

pub struct Mice {
    tx: Sender<Cmd>,
    pub state: Arc<Mutex<State>>,
    /// Lower-case exe of the last foreground app that is not Glance.
    pub last_app: String,
    /// Apps that were in front lately, newest first (quick picks for profiles).
    pub recent: Vec<String>,
    /// Settings › Mouse is showing this (mouse key, profile tab): it wins over the foreground rule.
    pub editing: Option<(String, usize)>,
    /// The screenshot overlay is up: profile 1 is used whatever app is behind it.
    pub capture: Arc<AtomicBool>,
}

pub fn to_settings(p: &MouseProfile) -> glance_mouse::Settings {
    // Glance plays the button bindings itself, so the mouse sends plain buttons.
    let dpi_button = if p.dpi_button.keys.trim().is_empty() { None } else { Some(dpi_direct(&p.dpi_button).unwrap_or((0, F13_USAGE))) };
    // Logitech G mice store a single key or shortcut themselves (works without Glance, no hook);
    // other mice ignore this and Glance plays the binding.
    let mut button_keys = std::collections::BTreeMap::new();
    for (name, b) in [("middle", &p.middle), ("back", &p.back), ("forward", &p.forward)] {
        if !b.keys.trim().is_empty() { if let Some(k) = dpi_direct(b) { button_keys.insert(name.to_string(), k); } }
    }
    // One colour per DPI stage: colours left over from a removed stage would make the mouse refuse it.
    let mut colors = p.colors.clone();
    colors.truncate(p.dpi.len());
    glance_mouse::Settings { dpi: p.dpi.clone(), stage: p.stage, rate: p.rate, colors, options: p.options.clone(), std_buttons: true, dpi_button, button_keys, ..Default::default() }
}

/// The DPI button sends this key when its binding needs Glance (sequence, repeat, text...); the
/// keyboard hook turns it into the macro.
pub const F13_USAGE: u8 = 0x68;

pub fn vk_usage(vk: u16) -> Option<u8> {
    Some(match vk {
        0x41..=0x5A => (vk - 0x41 + 0x04) as u8,
        0x31..=0x39 => (vk - 0x31 + 0x1E) as u8,
        0x30 => 0x27,
        0x70..=0x7B => (vk - 0x70 + 0x3A) as u8,
        0x7C..=0x87 => (vk - 0x7C + 0x68) as u8,
        0x0D => 0x28, 0x1B => 0x29, 0x08 => 0x2A, 0x09 => 0x2B, 0x20 => 0x2C, 0x2C => 0x46, 0x2D => 0x49, 0x24 => 0x4A,
        0x21 => 0x4B, 0x2E => 0x4C, 0x23 => 0x4D, 0x22 => 0x4E, 0x27 => 0x4F, 0x25 => 0x50, 0x28 => 0x51, 0x26 => 0x52,
        _ => return None,
    })
}

/// A DPI-button binding the mouse can send by itself (one key combo, no repeat): (modifiers, usage).
pub fn dpi_direct(b: &crate::config::ButtonBind) -> Option<(u8, u8)> {
    if b.repeat { return None; }
    let steps = crate::macros::parse(&b.keys).ok()?;
    let [crate::macros::Step::Combo { mods, key }] = steps.as_slice() else { return None };
    let mut m = 0u8;
    for v in mods {
        m |= match v { 0x11 | 0xA2 | 0xA3 => 0x01, 0x10 | 0xA0 | 0xA1 => 0x02, 0x12 | 0xA4 | 0xA5 => 0x04, 0x5B | 0x5C => 0x08, _ => return None };
    }
    Some((m, vk_usage(*key)?))
}

pub fn from_settings(s: &glance_mouse::Settings, into: &mut MouseProfile) {
    into.dpi = s.dpi.clone();
    into.stage = s.stage;
    into.rate = s.rate;
    into.colors = s.colors.clone();
    into.options = s.options.clone();
    for b in crate::config::MButton::ALL {
        let k = match b { crate::config::MButton::Middle => "middle", crate::config::MButton::Back => "back", crate::config::MButton::Forward => "forward", crate::config::MButton::Dpi => "dpi" };
        if let Some(t) = s.binds.get(k) { into.bind_mut(b).keys = t.clone(); }
    }
}

/// Same settings for the purpose of syncing (fields the mouse does not report are ignored).
fn same(m: &glance_mouse::Mouse, a: &glance_mouse::Settings, b: &glance_mouse::Settings) -> bool {
    a.dpi == b.dpi && a.stage == b.stage && a.rate == b.rate && (!m.caps.stage_colors || a.colors == b.colors)
        && m.caps.options.iter().all(|o| a.options.get(&o.id) == b.options.get(&o.id))
        // ATK: a profile slot whose side buttons ATK HUB turned into a macro / shortcut is rewritten.
        && (m.family != glance_mouse::Family::Atk || !b.std_buttons || a.std_buttons)
}

impl Mice {
    pub fn start(main: HWND) -> Mice {
        let (tx, rx) = channel();
        let state = Arc::new(Mutex::new(State::default()));
        let st = state.clone();
        let main_raw = main.0 as isize;
        std::thread::spawn(move || worker(rx, st, main_raw));
        let _ = tx.send(Cmd::Scan);
        unsafe {
            // Out of context: the callback runs on this (UI) thread's message loop.
            let _ = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_foreground), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        }
        MAIN.store(main_raw, std::sync::atomic::Ordering::Relaxed);
        // The app in front when Glance starts (after an update, often a game) counts at once.
        let first = foreground_exe();
        let last_app = if first == "glance.exe" { String::new() } else { first };
        Mice { tx, state, last_app, recent: Vec::new(), editing: None, capture: Default::default() }
    }

    pub fn rescan(&self) { let _ = self.tx.send(Cmd::Scan); }
    pub fn release(&self, key: &str) { let _ = self.tx.send(Cmd::Release { key: key.to_string() }); }

    pub fn set_light(&self, kb: &glance_mouse::akko::Keyboard, light: glance_mouse::akko::Light) { let _ = self.tx.send(Cmd::Light { kb: kb.clone(), light }); }
    pub fn load_keys(&self, kb: &glance_mouse::akko::Keyboard) { self.busy(kb, "reading the keys…"); let _ = self.tx.send(Cmd::KbdLoad { kb: kb.clone() }); }
    pub fn save_keys(&self, kb: &glance_mouse::akko::Keyboard, base: Option<Vec<glance_mouse::akko::KeyCode>>, fnl: Option<Vec<glance_mouse::akko::KeyCode>>) { self.busy(kb, "saving the keys…"); let _ = self.tx.send(Cmd::KbdSave { kb: kb.clone(), base, fnl }); }
    pub fn send_picture(&self, kb: &glance_mouse::akko::Keyboard, colors: Vec<u32>) { self.busy(kb, "sending the colours…"); let _ = self.tx.send(Cmd::KbdPicture { kb: kb.clone(), colors }); }
    fn busy(&self, kb: &glance_mouse::akko::Keyboard, what: &str) { if let Ok(mut st) = self.state.lock() { if let Some(k) = st.keyboards.iter_mut().find(|k| &k.kb == kb) { k.busy = Some(what.to_string()); k.error = None; } } }

    pub fn pad_read(&self, key: &str) { self.pad_busy(key, "reading the controller…"); let _ = self.tx.send(Cmd::PadRead { key: key.to_string() }); }
    pub fn pad_save(&self, key: &str, now: glance_mouse::bigbig::Config, want: glance_mouse::bigbig::Config) { self.pad_busy(key, "saving to the controller…"); let _ = self.tx.send(Cmd::PadSave { key: key.to_string(), now, want }); }
    fn pad_busy(&self, key: &str, what: &str) { if let Ok(mut st) = self.state.lock() { if let Some(p) = st.pads.iter_mut().find(|p| p.pad.key == key) { p.busy = Some(what.to_string()); p.error = None; } } }
    /// Edit the settings of controller `key` in place (starts from what was read).
    pub fn pad_edit(&self, key: &str, f: impl FnOnce(&mut glance_mouse::bigbig::Config)) {
        if let Ok(mut st) = self.state.lock() {
            if let Some(p) = st.pads.iter_mut().find(|p| p.pad.key == key) {
                // Not while a save is running: it would clear the newer edit when it ends.
                if p.busy.is_some() { return; }
                if p.edit.is_none() { p.edit = p.now.clone(); }
                if let Some(e) = p.edit.as_mut() { f(e); }
            }
        }
    }
    pub fn pad_undo(&self, key: &str) { if let Ok(mut st) = self.state.lock() { if let Some(p) = st.pads.iter_mut().find(|p| p.pad.key == key) { p.edit = None; p.error = None; } } }

    pub fn snapshot(&self) -> State { self.state.lock().unwrap_or_else(|e| e.into_inner()).clone() }

    /// Profile each connected mouse should use now.
    pub fn wanted(&self, cfg: &crate::config::Config, key: &str) -> usize {
        if self.capture.load(Ordering::Relaxed) { return 0; }
        if let Some((k, p)) = &self.editing { if k == key { return *p; } }
        cfg.mouse_profile_for(key, &self.last_app)
    }

    /// Sends every connected mouse its wanted profile (only when it changes, unless `force_key`).
    pub fn sync(&self, cfg: &crate::config::Config, store_key: Option<&str>) {
        let st = self.snapshot();
        for l in &st.mice {
            let Some(mc) = cfg.mouse(&l.mouse.key) else { continue };
            if !cfg.controls(&l.mouse.key) { continue; }
            let want = self.wanted(cfg, &l.mouse.key);
            let store = store_key == Some(l.mouse.key.as_str());
            if want != l.active || store {
                if let Some(p) = mc.profiles.get(want) {
                    let _ = self.tx.send(Cmd::Apply { key: l.mouse.key.clone(), profile: want, s: to_settings(p), store, temp: self.capture.load(Ordering::Relaxed) });
                }
            }
        }
    }

    /// Button bindings of the profile in use on the first connected, configured mouse.
    /// Family of the mouse whose bindings are in use (see `bindings`).
    pub fn bindings_family(&self, cfg: &crate::config::Config) -> Option<glance_mouse::Family> {
        self.snapshot().mice.iter().find(|l| cfg.mouse(&l.mouse.key).is_some() && cfg.controls(&l.mouse.key)).map(|l| l.mouse.family)
    }

    pub fn bindings(&self, cfg: &crate::config::Config) -> Option<MouseProfile> {
        let st = self.snapshot();
        st.mice.iter().filter(|l| cfg.controls(&l.mouse.key)).find_map(|l| cfg.mouse(&l.mouse.key).and_then(|m| m.profiles.get(self.wanted(cfg, &l.mouse.key)).cloned()))
    }
}

static MAIN: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    let h = MAIN.load(std::sync::atomic::Ordering::Relaxed);
    unsafe { let _ = PostMessageW(Some(HWND(h as _)), WM_APP_FOREGROUND, WPARAM(0), LPARAM(0)); }
}

/// Lower-case file name of the foreground window's process ("" when unknown).
pub fn foreground_exe() -> String {
    unsafe {
        let w = GetForegroundWindow();
        let mut pid = 0u32;
        GetWindowThreadProcessId(w, Some(&mut pid));
        if pid == 0 { return String::new(); }
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        if !ok { return String::new(); }
        let p = String::from_utf16_lossy(&buf[..n as usize]);
        p.rsplit(['\\', '/']).next().unwrap_or("").to_lowercase()
    }
}

// ---------------------------------------------------------------- worker

fn post(main: isize) { unsafe { let _ = PostMessageW(Some(HWND(main as _)), WM_APP_MOUSE, WPARAM(0), LPARAM(0)); } }

fn locked<R>(f: impl FnOnce() -> R) -> R { glance_battery::exclusive(f) }

fn worker(rx: Receiver<Cmd>, state: Arc<Mutex<State>>, main: isize) {
    // Settings each mouse should have, so a mouse that comes back gets them again.
    let mut wanted: std::collections::HashMap<String, (usize, glance_mouse::Settings)> = Default::default();
    // Mice on profile 1 for a screenshot: the profile they had, and the DPI in use on single-slot mice.
    let mut before_capture: std::collections::HashMap<String, (usize, Option<u32>)> = Default::default();
    let mut last_check = Instant::now();
    let mut last_scan = Instant::now();
    let mut online: std::collections::HashMap<String, bool> = Default::default();
    // Commands for other mice that arrived while a burst was being merged.
    let mut pending: Vec<Cmd> = Vec::new();
    loop {
        let mut cmd = if !pending.is_empty() { Some(pending.remove(0)) } else {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        // Clicks in Settings come faster than a mouse takes a profile: only the newest one per mouse
        // is sent (an edit anywhere in the burst still stores it).
        if let Some(Cmd::Apply { .. }) = &cmd {
            while let Ok(next) = rx.try_recv() {
                match (&mut cmd, next) {
                    (Some(Cmd::Apply { key, profile, s, store, temp }), Cmd::Apply { key: k2, profile: p2, s: s2, store: st2, temp: t2 }) if *key == k2 => { *profile = p2; *s = s2; *store |= st2; *temp = t2; }
                    (_, Cmd::Scan) => { scan(&state, &mut wanted, main); }
                    (_, other) => { pending.push(other); }
                }
            }
        }
        match cmd {
            Some(Cmd::Scan) => { scan(&state, &mut wanted, main); last_scan = Instant::now(); }
            Some(Cmd::KbdLoad { kb }) => {
                let r = locked(|| -> Result<_, String> {
                    let p = glance_mouse::akko::profile(&kb)?;
                    Ok((p, glance_mouse::akko::read_layer(&kb, p, false)?, glance_mouse::akko::read_layer(&kb, p, true)?))
                });
                let mut st = state.lock().unwrap();
                if let Some(k) = st.keyboards.iter_mut().find(|k| k.kb == kb) {
                    k.busy = None;
                    match r {
                        Ok((p, b, f)) => {
                            let (ob, of) = (layer_backup(&kb, p, false, &b), layer_backup(&kb, p, true, &f));
                            k.error = ob.as_ref().err().or(of.as_ref().err()).map(|e| format!("{e}; keys will not be written"));
                            k.orig_base = ob.ok();
                            k.orig_fn = of.ok();
                            k.profile = Some(p); k.base = Some(b); k.fnl = Some(f); k.pending.clear();
                        }
                        Err(e) => { crate::log(&format!("keyboard {}: key map not read: {e}", kb.name)); k.error = Some(e); }
                    }
                }
                drop(st);
                post(main);
            }
            Some(Cmd::KbdSave { kb, base, fnl }) => {
                let (p, have_ob, have_of) = state.lock().unwrap().keyboards.iter().find(|k| k.kb == kb).map(|k| (k.profile, k.orig_base.is_some(), k.orig_fn.is_some())).unwrap_or((None, false, false));
                let mut done = (false, false);
                let r = locked(|| -> Result<(), String> {
                    let p = p.ok_or("read the keys first")?;
                    if (base.is_some() && !have_ob) || (fnl.is_some() && !have_of) { return Err("no backup of the original keys, nothing written".into()); }
                    // The layers were read from profile p: write only while the keyboard still uses it.
                    let now = glance_mouse::akko::profile(&kb)?;
                    if now != p { return Err(format!("the keyboard switched to profile {}; read the keys again", now + 1)); }
                    if let Some(b) = &base { glance_mouse::akko::write_layer(&kb, p, false, b)?; done.0 = true; }
                    if let Some(f) = &fnl { glance_mouse::akko::write_layer(&kb, p, true, f)?; done.1 = true; }
                    Ok(())
                });
                if let Err(e) = &r { crate::log(&format!("keyboard {}: keys not saved: {e}", kb.name)); }
                let mut st = state.lock().unwrap();
                if let Some(k) = st.keyboards.iter_mut().find(|k| k.kb == kb) {
                    // Only layers written and read back lose their "changed" marks.
                    k.pending.retain(|(f, _)| if *f { !done.1 } else { !done.0 });
                    k.busy = None;
                    k.error = r.err();
                }
                drop(st);
                post(main);
            }
            Some(Cmd::KbdPicture { kb, colors }) => {
                let r = locked(|| glance_mouse::akko::write_picture(&kb, &colors).and_then(|_| glance_mouse::akko::read_light(&kb)));
                if let Err(e) = &r { crate::log(&format!("keyboard {}: colours not sent: {e}", kb.name)); }
                let mut st = state.lock().unwrap();
                if let Some(k) = st.keyboards.iter_mut().find(|k| k.kb == kb) {
                    k.busy = None;
                    match r { Ok(l) => { k.light = Some(l); k.error = None; } Err(e) => k.error = Some(e) }
                }
                drop(st);
                post(main);
            }
            Some(Cmd::Light { kb, mut light }) => {
                // Only the newest of a burst of clicks for this keyboard is sent.
                while let Ok(next) = rx.try_recv() {
                    match next { Cmd::Light { kb: k2, light: l2 } if k2 == kb => light = l2, other => pending.push(other) }
                }
                let r = locked(|| glance_mouse::akko::write_light(&kb, &light).and_then(|_| glance_mouse::akko::read_light(&kb)));
                // On failure show what the keyboard really has (or keep the last confirmed state).
                let shown = match &r { Ok(l) => Some(*l), Err(e) => { crate::log(&format!("keyboard {}: lighting not set: {e}", kb.name)); locked(|| glance_mouse::akko::read_light(&kb)).ok() } };
                let mut st = state.lock().unwrap();
                if let Some(k) = st.keyboards.iter_mut().find(|k| k.kb == kb) {
                    if let Some(l) = shown { k.light = Some(l); }
                    k.error = r.err();
                }
                drop(st);
                post(main);
            }
            Some(Cmd::PadRead { key }) => {
                let pad = state.lock().unwrap().pads.iter().find(|p| p.pad.key == key).map(|p| p.pad.clone());
                let r = match pad { Some(p) => locked(|| glance_mouse::bigbig::read(&p)), None => Err("controller not connected".into()) };
                if let Err(e) = &r { crate::log(&format!("controller {key}: not read: {e}")); }
                let mut st = state.lock().unwrap();
                if let Some(p) = st.pads.iter_mut().find(|p| p.pad.key == key) {
                    p.busy = None;
                    match r { Ok(c) => { p.now = Some(c); p.edit = None; p.error = None; } Err(e) => p.error = Some(e) }
                }
                drop(st);
                post(main);
            }
            Some(Cmd::PadSave { key, now, want }) => {
                let pad = state.lock().unwrap().pads.iter().find(|p| p.pad.key == key).map(|p| p.pad.clone());
                let r = match pad {
                    Some(_) if pad_app_running() => Err("BIGBIG WON Assistants is running: quit it so the two do not overwrite each other".to_string()),
                    Some(ref p) => locked(|| { pad_backup(p, &now)?; glance_mouse::bigbig::write(p, &now, &want) }),
                    None => Err("controller not connected".into()),
                };
                // After a failed save show what the controller really holds now (part may be written);
                // the edit is kept so it can be saved again.
                let fresh = if r.is_err() { pad.as_ref().and_then(|p| locked(|| glance_mouse::bigbig::read(p)).ok()) } else { None };
                match &r { Ok(_) => crate::log(&format!("controller {key}: settings saved")), Err(e) => crate::log(&format!("controller {key}: not saved: {e}")) }
                let mut st = state.lock().unwrap();
                if let Some(p) = st.pads.iter_mut().find(|p| p.pad.key == key) {
                    p.busy = None;
                    match r { Ok(c) => { p.now = Some(c); p.edit = None; p.error = None; } Err(e) => { if let Some(c) = fresh { p.now = Some(c); } p.error = Some(e) } }
                }
                drop(st);
                post(main);
            }
            Some(Cmd::Release { key }) => { wanted.remove(&key); }
            Some(Cmd::Apply { key, profile, s, store, temp }) => {
                let live = state.lock().unwrap().mice.iter().find(|l| l.mouse.key == key).cloned();
                // Sent twice while the first one was being applied: a second pass would undo the kept stage.
                if !store && live.as_ref().is_some_and(|l| l.active == profile && l.error.is_none()) && wanted.get(&key).is_some_and(|w| w.0 == profile && w.1 == s) { continue; }
                let active = live.as_ref().map(|l| l.active);
                let m = live.map(|l| l.mouse);
                // Back from a screenshot: the DPI stage picked with the mouse's button stays.
                let mut back = None;
                if temp {
                    if let (Some(m), Some(a)) = (&m, active) {
                        if !before_capture.contains_key(&key) {
                            // Onboard slots remember their stage; other mice are asked before the change.
                            let dpi = if m.caps.profiles > 1 { None } else { locked(|| glance_mouse::read(m)).ok().and_then(|r| r.dpi.get(r.stage as usize).copied()) };
                            before_capture.insert(key.clone(), (a, dpi));
                        }
                    }
                } else if let Some((p, dpi)) = before_capture.remove(&key) {
                    if p == profile && !store { back = Some(dpi); }
                }
                wanted.insert(key.clone(), (profile, s.clone()));
                if let Some(m) = m {
                    let r = match back {
                        Some(dpi) => {
                            let resume = || locked(|| resume(&m, profile, &s, dpi));
                            // Once more on a radio hiccup: the game must not stay on profile 1.
                            resume().or_else(|_| { std::thread::sleep(Duration::from_millis(150)); resume() })
                        }
                        None => locked(|| apply(&m, profile, &s, store)),
                    };
                    if let Err(e) = &r { crate::log(&format!("mouse {}: profile {} not applied: {e}", m.name, profile + 1)); }
                    let mut st = state.lock().unwrap();
                    if let Some(l) = st.mice.iter_mut().find(|l| l.mouse.key == key) { l.active = profile; l.error = r.err(); }
                    drop(st);
                    post(main);
                }
            }
            None => {
                // Every 15 s: a mouse that stopped answering (switched off, asleep) and answers again
                // gets its profile again; ATK mice also get their slot back if something switched it.
                if last_check.elapsed() > Duration::from_secs(15) {
                    last_check = Instant::now();
                    let mice: Vec<_> = state.lock().unwrap().mice.iter().map(|l| l.mouse.clone()).collect();
                    for m in mice {
                        let stat = locked(|| glance_mouse::status(&m));
                        let up = stat.battery.is_some() || stat.profile.is_some();
                        let was_up = online.insert(m.key.clone(), up).unwrap_or(true);
                        let slot_moved = m.caps.profiles > 1 && up && wanted.get(&m.key).map(|(p, _)| stat.profile.map(|x| x as usize != *p).unwrap_or(false)).unwrap_or(false);
                        if let Some(l) = state.lock().unwrap().mice.iter_mut().find(|l| l.mouse.key == m.key) { l.status = stat; }
                        if up && (!was_up || slot_moved) {
                            if let Some((p, s)) = wanted.get(&m.key).cloned() {
                                crate::log(&format!("mouse {}: back online, applying profile {} again", m.name, p + 1));
                                let _ = locked(|| apply(&m, p, &s, false));
                            }
                        }
                    }
                    post(main);
                }
                if last_scan.elapsed() > Duration::from_secs(120) { scan(&state, &mut wanted, main); last_scan = Instant::now(); }
            }
        }
    }
}

/// Vendor software that sets the same mouse: while it runs, Glance only reads (two writers fight).
fn vendor_running(family: glance_mouse::Family) -> Option<&'static str> {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    let names: &[(&str, &str)] = match family {
        glance_mouse::Family::Logitech => &[("lghub_agent.exe", "G HUB"), ("lghub.exe", "G HUB"), ("lcore.exe", "Logitech Gaming Software")],
        glance_mouse::Family::Atk => &[("atk hub.exe", "ATK HUB"), ("atkhub.exe", "ATK HUB"), ("vxe hub.exe", "VXE HUB"), ("vgn vhub.exe", "VGN HUB"), ("vhub.exe", "VGN HUB")],
    };
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = None;
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                let exe = String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase();
                if let Some((_, v)) = names.iter().find(|(x, _)| *x == exe) { found = Some(*v); break; }
                if Process32NextW(snap, &mut e).is_err() { break; }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
}

fn process_running(names: &[&str]) -> bool {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = false;
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                let exe = String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase();
                if names.contains(&exe.as_str()) { found = true; break; }
                if Process32NextW(snap, &mut e).is_err() { break; }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
}

/// BIGBIG WON Assistants keeps its own copy and writes it back on Save: one writer at a time.
pub fn pad_app_running() -> bool { process_running(&["bigbigwonassistant.exe"]) }

/// Profile and macros as they were before Glance's first write (kept in %APPDATA%\Glance\pad-backup).
fn pad_backup(p: &glance_mouse::bigbig::Pad, now: &glance_mouse::bigbig::Config) -> Result<(), String> {
    let dir = crate::config::Config::dir().join("pad-backup");
    let file = dir.join(format!("{}.bin", p.key.replace([':', '/', '\\'], "_")));
    // An existing backup counts only when it starts with a whole, sealed profile.
    if let Ok(b) = std::fs::read(&file) {
        let n = glance_mouse::bigbig::PROFILE_LEN;
        if b.len() > n && glance_mouse::bigbig::crc16(&b[2..n]) == u16::from_be_bytes([b[0], b[1]]) { return Ok(()); }
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("backup folder: {e}"))?;
    let mut bytes = now.profile.clone();
    for m in &now.macros { bytes.extend(m.record()); }
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, &bytes).map_err(|e| format!("backup: {e}"))?;
    if std::fs::read(&tmp).ok().as_deref() != Some(&bytes[..]) { return Err("backup did not read back".into()); }
    std::fs::rename(&tmp, &file).map_err(|e| format!("backup: {e}"))?;
    Ok(())
}

fn apply(m: &glance_mouse::Mouse, profile: usize, s: &glance_mouse::Settings, store: bool) -> Result<(), String> {
    if let Some(v) = vendor_running(m.family) { return Err(format!("{v} is running: quit it so Glance can set this mouse")); }
    if m.caps.profiles > 1 {
        glance_mouse::select_profile(m, profile as u8)?;
        // The slot keeps its own settings; write only when they differ from the profile.
        let cur = glance_mouse::read(m)?;
        if store || !same(m, &cur, s) { glance_mouse::write(m, s)?; }
        Ok(())
    } else if profile == 0 && store {
        // Single-slot mice: profile 1 lives in the mouse (used without Glance), the others are live only.
        glance_mouse::write(m, s)
    } else {
        glance_mouse::apply_live(m, s)
    }
}

/// `apply` after a screenshot, keeping the DPI stage that was in use: the one the onboard slot
/// remembers, or the one with `dpi` (read before the screenshot) on single-slot mice.
fn resume(m: &glance_mouse::Mouse, profile: usize, s: &glance_mouse::Settings, dpi: Option<u32>) -> Result<(), String> {
    let mut s = s.clone();
    if m.caps.profiles > 1 {
        if let Some(v) = vendor_running(m.family) { return Err(format!("{v} is running: quit it so Glance can set this mouse")); }
        glance_mouse::select_profile(m, profile as u8)?;
        let cur = glance_mouse::read(m)?;
        if cur.dpi == s.dpi { s.stage = cur.stage; }
    } else if let Some(i) = dpi.and_then(|d| s.dpi.iter().position(|x| *x == d)) {
        s.stage = i as u8;
    }
    apply(m, profile, &s, false)
}

fn scan(state: &Arc<Mutex<State>>, wanted: &mut std::collections::HashMap<String, (usize, glance_mouse::Settings)>, main: isize) {
    let found = locked(glance_mouse::scan);
    let mut kbs: Vec<KbdLive> = locked(|| glance_mouse::scan_keyboards().into_iter().map(|kb| { let r = glance_mouse::akko::read_light(&kb); KbdLive::new(kb, r) }).collect());
    let mut st = state.lock().unwrap();
    // A key map already read (and maybe being edited) survives a rescan of the same keyboard.
    for k in &mut kbs {
        if let Some(o) = st.keyboards.iter().find(|o| o.kb == k.kb) {
            k.profile = o.profile; k.base = o.base.clone(); k.fnl = o.fnl.clone(); k.orig_base = o.orig_base.clone(); k.orig_fn = o.orig_fn.clone(); k.busy = o.busy.clone(); k.pending = o.pending.clone();
        }
    }
    for k in &kbs { if !st.keyboards.iter().any(|o| o.kb.key == k.kb.key) { crate::log(&format!("keyboard found: {} [{}] firmware {}", k.kb.name, k.kb.key, k.kb.firmware)); } }
    st.keyboards = kbs;
    // Controllers: settings are read once per connection (a few short requests).
    let pads = locked(glance_mouse::bigbig::scan);
    let mut pl: Vec<PadLive> = Vec::new();
    for pad in pads {
        if let Some(o) = st.pads.iter().find(|o| o.pad == pad) { pl.push(o.clone()); continue; }
        crate::log(&format!("controller found: {} [{}]", pad.name, pad.key));
        pl.push(PadLive { pad, now: None, edit: None, busy: None, error: None });
    }
    st.pads = pl;
    let unread: Vec<glance_mouse::bigbig::Pad> = st.pads.iter().filter(|p| p.now.is_none() && p.busy.is_none()).map(|p| p.pad.clone()).collect();
    drop(st);
    for pad in unread {
        let r = locked(|| glance_mouse::bigbig::read(&pad));
        if let Err(e) = &r { crate::log(&format!("controller {}: not read: {e}", pad.name)); }
        if let Some(p) = state.lock().unwrap().pads.iter_mut().find(|p| p.pad == pad) { match r { Ok(c) => p.now = Some(c), Err(e) => p.error = Some(e) } }
    }
    let mut st = state.lock().unwrap();
    let before: Vec<String> = st.mice.iter().map(|l| l.mouse.key.clone()).collect();
    let mut mice = Vec::new();
    let mut fresh = Vec::new();
    for m in found {
        let old = st.mice.iter().find(|l| l.mouse.key == m.key);
        // A mouse that (re)appeared gets its profile applied again (usize::MAX forces the UI to resend).
        let active = match old { Some(l) if before.contains(&m.key) && l.mouse.link == m.link => l.active, _ => usize::MAX };
        if active == usize::MAX { fresh.push(m.clone()); }
        mice.push(Live { mouse: m, active, status: Default::default(), error: None });
    }
    // A mouse that did not answer (asleep) while its receiver or cable is still plugged in stays:
    // dropping it cleared the button bindings until the next scan found it again.
    for l in &st.mice {
        if !mice.iter().any(|n| n.mouse.key == l.mouse.key) && glance_mouse::present(&l.mouse) { mice.push(l.clone()); }
    }
    st.mice = mice;
    st.scanned = true;
    drop(st);
    for m in fresh {
        crate::log(&format!("mouse found: {} [{}] {:?}", m.name, m.key, m.link));
        // Remember what the mouse holds so a first-time mouse starts from its own settings.
        let mut slots = Vec::new();
        locked(|| {
            if m.caps.profiles > 1 {
                let orig = glance_mouse::status(&m).profile;
                for i in 0..m.caps.profiles {
                    if glance_mouse::select_profile(&m, i).is_ok() { if let Ok(s) = glance_mouse::read(&m) { slots.push(s); } }
                }
                if let Some(o) = orig { let _ = glance_mouse::select_profile(&m, o); }
            } else if let Ok(s) = glance_mouse::read(&m) {
                slots.push(s);
            }
        });
        let stat = locked(|| glance_mouse::status(&m));
        let mut st = state.lock().unwrap();
        if let Some(l) = st.mice.iter_mut().find(|l| l.mouse.key == m.key) { l.status = stat; }
        if !slots.is_empty() { st.imports.push((m.key.clone(), m.name.clone(), slots)); }
        wanted.remove(&m.key);
    }
    post(main);
}

/// Adds mice seen for the first time to the config, with the settings they hold. Returns true when
/// the config changed.
pub fn take_imports(state: &Arc<Mutex<State>>, cfg: &mut crate::config::Config) -> bool {
    let imports = std::mem::take(&mut state.lock().unwrap().imports);
    let mut changed = false;
    for (key, name, slots) in imports {
        if let Some(m) = cfg.mice.iter_mut().find(|m| m.key == key) {
            if m.name != name { m.name = name.clone(); changed = true; }
            if m.imported {
                if !m.dpi_imported {
                    m.dpi_imported = true;
                    if let Some(t) = slots.first().and_then(|s| s.binds.get("dpi")) {
                        for p in &mut m.profiles { if p.dpi_button.keys.trim().is_empty() { p.dpi_button.keys = t.clone(); } }
                    }
                    changed = true;
                }
                continue;
            }
        }
        let mut mc = MouseCfg { key: key.clone(), name, imported: true, dpi_imported: true, profiles: Vec::new() };
        for i in 0..crate::config::MOUSE_PROFILES {
            let mut p = MouseProfile::default();
            if let Some(s) = slots.get(i).or(slots.first()) { from_settings(s, &mut p); }
            mc.profiles.push(p);
        }
        cfg.mice.retain(|m| m.key != key);
        cfg.mice.push(mc);
        changed = true;
    }
    if changed { cfg.normalize(); }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ButtonBind;

    fn b(k: &str, repeat: bool) -> ButtonBind { ButtonBind { keys: k.into(), repeat, interval_ms: 30 } }

    #[test]
    fn dpi_button_keys() {
        assert_eq!(dpi_direct(&b("PrintScreen", false)), Some((0, 0x46)));
        assert_eq!(dpi_direct(&b("Ctrl+Shift+S", false)), Some((0x03, 0x16)));
        assert_eq!(dpi_direct(&b("F13", false)), Some((0, 0x68)));
        assert_eq!(dpi_direct(&b("Enter, P", false)), None);
        assert_eq!(dpi_direct(&b("Ctrl+C", true)), None);
        let mut p = crate::config::MouseProfile::default();
        p.dpi_button = b("Enter, P", false);
        assert_eq!(to_settings(&p).dpi_button, Some((0, F13_USAGE)));
        p.dpi_button = b("", false);
        assert_eq!(to_settings(&p).dpi_button, None);
    }

    #[test]
    fn screenshot_uses_the_default_profile() {
        let mut cfg = crate::config::Config::default();
        let mut game = crate::config::MouseProfile::default();
        game.apps = vec!["gta5_enhanced.exe".into()];
        cfg.mice.push(MouseCfg { key: "m".into(), name: "M".into(), imported: true, dpi_imported: true, profiles: vec![Default::default(), game] });
        let (tx, _rx) = channel();
        let mice = Mice { tx, state: Default::default(), last_app: "gta5_enhanced.exe".into(), recent: Vec::new(), editing: None, capture: Default::default() };
        assert_eq!(mice.wanted(&cfg, "m"), 1);
        mice.capture.store(true, Ordering::Relaxed);
        assert_eq!(mice.wanted(&cfg, "m"), 0);
        mice.capture.store(false, Ordering::Relaxed);
        assert_eq!(mice.wanted(&cfg, "m"), 1);
    }
}
