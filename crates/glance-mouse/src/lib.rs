//! Gaming-mouse settings: DPI stages, polling rate, onboard profiles, lighting and the extra sensor
//! options of each family. Talks HID directly; no vendor software is needed (and vendor software
//! running at the same time will fight over the same settings).
//!
//! CONTRACT (used by the app, keep stable; add, do not rename):
//! - `scan()` lists connected mice we can configure. `Mouse::key` names the model, not the link: the
//!   same mouse on its receiver and on its charging cable has the same key, so one set of profiles
//!   follows it.
//! - `read(&m)` returns the settings of the profile active in the mouse right now.
//! - `write(&m, &s)` applies `s` to the active profile and stores it in the mouse when the mouse has
//!   writable onboard memory (only the fields that differ from what the mouse reports are sent).
//! - `select_profile(&m, i)` makes onboard slot `i` (0-based) active. Err when `caps.profiles` <= i.
//! - `apply_live(&m, &s)` sets DPI (current stage) and polling without touching onboard memory; used
//!   for per-app switching on mice with a single onboard slot (no flash wear).
//! - Blocking calls (tens to hundreds of ms): call from a worker thread, never the UI thread.
use std::collections::BTreeMap;

pub mod hid;
pub mod akko;
mod atk;
mod leobog;
pub mod bigbig;
mod logitech;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family { Logitech, Atk }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link { Receiver, Cable }

/// How the app should draw an extra option.
#[derive(Clone, Debug, PartialEq)]
pub enum OptKind {
    Toggle,
    /// (value, label) pairs, e.g. lift-off (1, "1 mm").
    Choice(Vec<(u32, String)>),
    Range { min: u32, max: u32, step: u32, unit: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct OptSpec {
    /// Stable id used as key in `Settings::options` and in the app config ("lod", "debounce",
    /// "motion_sync", "angle_snap", "ripple", "sleep", "sensor_mode", "led_effect", "led_brightness",
    /// "led_speed", ...).
    pub id: String,
    pub label: String,
    pub kind: OptKind,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Caps {
    pub dpi_min: u32,
    pub dpi_max: u32,
    pub dpi_step: u32,
    /// Maximum number of DPI stages the DPI button cycles through.
    pub max_stages: u8,
    /// Supported polling rates in Hz, ascending.
    pub rates: Vec<u16>,
    /// Onboard profile slots that `select_profile` can switch to (0 or 1 = no switching).
    pub profiles: u8,
    /// One RGB colour per DPI stage (the stage LED).
    pub stage_colors: bool,
    /// Family specific options, drawn in this order.
    pub options: Vec<OptSpec>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    /// DPI of each stage, in cycle order (len 1..=max_stages).
    pub dpi: Vec<u32>,
    /// Active / default stage (0-based).
    pub stage: u8,
    /// Hz
    pub rate: u16,
    /// 0xRRGGBB per stage when `caps.stage_colors`.
    pub colors: Vec<u32>,
    /// Values of `caps.options` by id.
    pub options: BTreeMap<String, u32>,
    /// Read only: key bindings stored in the mouse for "middle" / "back" / "forward", in the app's
    /// macro syntax ("Ctrl+C"), when they are not the plain button. Lets the app take them over.
    pub binds: BTreeMap<String, String>,
    /// Write: make middle / back / forward plain mouse buttons in the mouse's memory, so the app's
    /// own bindings (which need the plain buttons) take effect.
    pub std_buttons: bool,
    /// Logitech G: what the DPI button behind the wheel sends, stored in the mouse. None = cycle the
    /// DPI stages (factory), Some((modifiers, HID usage)) = that key (bit 0 Ctrl, 1 Shift, 2 Alt,
    /// 3 Win). Read back the same way.
    pub dpi_button: Option<(u8, u8)>,
    /// Logitech G: "middle" / "back" / "forward" stored in the mouse as a key or shortcut (same format
    /// as `dpi_button`), so it works without any software; absent = the plain button.
    pub button_keys: BTreeMap<String, (u8, u8)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mouse {
    pub key: String,
    pub name: String,
    pub family: Family,
    pub link: Link,
    pub caps: Caps,
    pub(crate) dev: DevRef,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DevRef {
    /// HID++ long-report collection, device index.
    Hidpp { path: Vec<u16>, index: u8, short_path: Option<Vec<u16>> },
    /// ATK / VXE vendor collection.
    Atk { path: Vec<u16>, pid: u16, model: u16 },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub battery: Option<u8>,
    pub charging: Option<bool>,
    /// Active onboard slot (0-based).
    pub profile: Option<u8>,
}

/// Connected mice we can configure. Takes up to ~1 s per receiver (sleeping mice are probed).
pub fn scan() -> Vec<Mouse> {
    let colls = hid::enumerate();
    let mut v = logitech::scan(&colls);
    v.extend(atk::scan(&colls));
    v
}

pub fn read(m: &Mouse) -> Result<Settings, String> {
    match m.family { Family::Logitech => logitech::read(m), Family::Atk => atk::read(m) }
}

pub fn write(m: &Mouse, s: &Settings) -> Result<(), String> {
    match m.family { Family::Logitech => logitech::write(m, s), Family::Atk => atk::write(m, s) }
}

pub fn apply_live(m: &Mouse, s: &Settings) -> Result<(), String> {
    match m.family { Family::Logitech => logitech::apply_live(m, s), Family::Atk => atk::apply_live(m, s) }
}

pub fn select_profile(m: &Mouse, i: u8) -> Result<(), String> {
    if i >= m.caps.profiles.max(1) { return Err("no such profile".into()); }
    match m.family { Family::Logitech => logitech::select_profile(m, i), Family::Atk => atk::select_profile(m, i) }
}

pub fn status(m: &Mouse) -> Status {
    match m.family { Family::Logitech => logitech::status(m), Family::Atk => atk::status(m) }
}

/// Human readable dump for `glance.exe --mouse-diag`: every mouse found, its caps and settings.
pub fn diag() -> String {
    let mut s = String::new();
    let colls = hid::enumerate();
    s.push_str(&format!("HID collections: {}\n", colls.len()));
    for c in colls.iter().filter(|c| c.page >= 0xFF00) {
        s.push_str(&format!("  {:04X}:{:04X} mi={:?} page {:04X} usage {:04X} in {} out {} feat {}\n", c.vid, c.pid, c.interface(), c.page, c.usage, c.in_len, c.out_len, c.feat_len));
    }
    let mice = scan();
    s.push_str(&format!("Mice: {}\n", mice.len()));
    for m in &mice {
        s.push_str(&format!("- {} [{}] {:?} {:?}\n  caps {:?}\n", m.name, m.key, m.family, m.link, m.caps));
        match read(m) { Ok(v) => s.push_str(&format!("  settings {v:?}\n")), Err(e) => s.push_str(&format!("  read failed: {e}\n")) }
        s.push_str(&format!("  status {:?}\n", status(m)));
    }
    s.push_str(&logitech::diag_extra(&mice));
    // Keyboards: identity and lighting only (reading the key map takes several seconds).
    for k in leobog::scan(&colls) { s.push_str(&format!("- keyboard {} [{}] key map {}\n", k.name, k.key, akko::read_layer(&k, 0, false).map(|l| format!("read, {} keys set", l.iter().filter(|c| **c != [0; 4]).count())).unwrap_or_else(|e| e))); }
    for k in akko::scan(&colls) { s.push_str(&format!("- keyboard {} [{}] firmware {} light {:?}\n", k.name, k.key, k.firmware, akko::read_light(&k))); }
    // Devices Glance may support next (Leobog / SinoWealth 258A, Compx 3554 / 373B, ATK 320F, BIGBIG WON 413D).
    for c in colls.iter().filter(|c| matches!(c.vid, 0x258A | 0x3554 | 0x413D | 0x373B | 0x320F)) {
        s.push_str(&format!("  {:04X}:{:04X} mi={:?} page {:04X} usage {:04X} in {} out {} feat {}\n", c.vid, c.pid, c.interface(), c.page, c.usage, c.in_len, c.out_len, c.feat_len));
    }
    s
}

/// Debug helper for examples: one HID++ 2.0 call on a Logitech mouse (feature id, function, params).
#[doc(hidden)]
pub fn raw_call(m: &Mouse, feature: u16, func: u8, params: &[u8]) -> Result<Vec<u8>, String> { logitech::raw_call(m, feature, func, params) }

/// Sample mice for screenshots of the settings page (`glance.exe --preview`); never talk to hardware.
#[doc(hidden)]
pub fn demo_mice() -> Vec<Mouse> {
    let opt = |id: &str, label: &str, kind: OptKind| OptSpec { id: id.into(), label: label.into(), kind };
    let ch = |v: &[(u32, &str)]| OptKind::Choice(v.iter().map(|(a, b)| (*a, b.to_string())).collect());
    vec![
        Mouse { key: "logi:g304".into(), name: "G304 Lightspeed Wireless Gaming Mouse".into(), family: Family::Logitech, link: Link::Receiver,
            caps: Caps { dpi_min: 200, dpi_max: 12000, dpi_step: 50, max_stages: 8, rates: vec![125, 250, 500, 1000], profiles: 1, stage_colors: false, options: vec![] },
            dev: DevRef::Hidpp { path: vec![0], index: 1, short_path: None } },
        Mouse { key: "atk:vxe-r1".into(), name: "VXE R1".into(), family: Family::Atk, link: Link::Receiver,
            caps: Caps { dpi_min: 50, dpi_max: 26000, dpi_step: 10, max_stages: 8, rates: vec![125, 250, 500, 1000], profiles: 4, stage_colors: true, options: vec![
                opt("lod", "Lift-off distance", ch(&[(1, "1 mm"), (2, "2 mm")])),
                opt("debounce", "Debounce", ch(&[(0, "0 ms"), (1, "1 ms"), (2, "2 ms"), (4, "4 ms"), (8, "8 ms"), (15, "15 ms"), (20, "20 ms")])),
                opt("motion_sync", "Motion sync", OptKind::Toggle),
                opt("angle_snap", "Angle snapping", OptKind::Toggle),
                opt("ripple", "Ripple control", OptKind::Toggle),
                opt("sleep", "Sleep after", OptKind::Range { min: 30, max: 1800, step: 30, unit: "s".into() }),
                opt("sensor_mode", "Sensor mode", ch(&[(0, "Basic"), (1, "Competitive"), (2, "MAX")])),
            ] },
            dev: DevRef::Atk { path: vec![0], pid: 0, model: 0 } },
    ]
}

/// Keyboards whose lighting Glance can set (Akko on RoYuan firmware).
pub fn scan_keyboards() -> Vec<akko::Keyboard> {
    let colls = hid::enumerate();
    let mut v = akko::scan(&colls);
    v.extend(leobog::scan(&colls));
    v
}

/// Whether the receiver or cable `m` was found on is still plugged in (the mouse itself may be asleep).
pub fn present(m: &Mouse) -> bool {
    let path = match &m.dev { DevRef::Hidpp { path, .. } | DevRef::Atk { path, .. } => path };
    hid::enumerate().iter().any(|c| &c.path == path)
}
