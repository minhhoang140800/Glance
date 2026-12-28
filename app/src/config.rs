//! User settings, stored in %APPDATA%\Glance\config.json. Never in the install dir, so updates keep it.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const SCHEMA: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MetricKind { Cpu, Ram, CpuTemp, GpuTemp }

impl MetricKind {
    pub const ALL: [MetricKind; 4] = [MetricKind::Cpu, MetricKind::Ram, MetricKind::CpuTemp, MetricKind::GpuTemp];
    pub fn label(self) -> &'static str {
        match self {
            MetricKind::Cpu => "CPU usage",
            MetricKind::Ram => "Memory",
            MetricKind::CpuTemp => "CPU temperature",
            MetricKind::GpuTemp => "GPU temperature",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MetricTile { pub kind: MetricKind, pub panel: bool, pub bar: bool }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceCfg {
    pub key: String,
    /// Last name seen, so hidden or sleeping devices are still listed in Settings.
    pub name: String,
    pub kind: String,
    pub panel: bool,
    pub bar: bool,
    /// Low-battery threshold in percent, 0 = no notification.
    pub threshold: u8,
    /// Own icon in the notification area (device glyph over its percentage).
    pub tray: bool,
    /// Icon chosen by the user (a kind name such as "gamepad"); None = from the device kind.
    pub icon: Option<String>,
    /// Name given by the user in Settings; None = the name the device reports.
    pub label: Option<String>,
}

impl Default for DeviceCfg {
    fn default() -> Self {
        DeviceCfg { key: String::new(), name: String::new(), kind: "other".into(), panel: true, bar: false, threshold: 20, tray: false, icon: None, label: None }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Action {
    App { path: String, label: String },
    Folder { path: String, label: String },
    Mute,
    PlayPause,
    NextTrack,
    Capture,
    /// Select a QR code on screen; its content is copied.
    QrScan,
    Text { text: String, label: String },
    /// `path` is a copy inside %APPDATA%\Glance\snippets.
    Image { path: String, label: String },
}

impl Action {
    pub fn title(&self) -> String {
        match self {
            Action::App { label, path } => non_empty(label).unwrap_or_else(|| file_stem(path)),
            Action::Folder { label, path } => non_empty(label).unwrap_or_else(|| file_stem(path)),
            Action::Mute => "Mute".into(),
            Action::PlayPause => "Play / pause".into(),
            Action::NextTrack => "Next track".into(),
            Action::Capture => "Capture region".into(),
            Action::QrScan => "Scan QR".into(),
            Action::Text { label, text } => non_empty(label).unwrap_or_else(|| short(text, 24)),
            Action::Image { label, path } => non_empty(label).unwrap_or_else(|| file_stem(path)),
        }
    }
}

fn non_empty(s: &str) -> Option<String> { let t = s.trim(); if t.is_empty() { None } else { Some(t.to_string()) } }
fn file_stem(p: &str) -> String {
    let p = p.trim_end_matches(['\\', '/']);
    std::path::Path::new(p).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string())
}
pub fn short(s: &str, n: usize) -> String {
    let one_line: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= n { one_line } else { one_line.chars().take(n.saturating_sub(1)).collect::<String>() + "…" }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hotkey { pub mods: u32, pub vk: u32 }

pub const MOD_ALT: u32 = 1;
pub const MOD_CONTROL: u32 = 2;
pub const MOD_SHIFT: u32 = 4;
pub const MOD_WIN: u32 = 8;

impl Hotkey {
    pub fn text(&self) -> String {
        let mut s = String::new();
        if self.mods & MOD_CONTROL != 0 { s += "Ctrl+"; }
        if self.mods & MOD_SHIFT != 0 { s += "Shift+"; }
        if self.mods & MOD_ALT != 0 { s += "Alt+"; }
        if self.mods & MOD_WIN != 0 { s += "Win+"; }
        s + &vk_name(self.vk)
    }
}

pub fn vk_name(vk: u32) -> String {
    match vk {
        0x2C => "Print Screen".into(),
        0x20 => "Space".into(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).unwrap().to_string(),
        0x60..=0x69 => format!("Num {}", vk - 0x60),
        0xC0 => "`".into(),
        _ => format!("Key {vk:#04x}"),
    }
}

/// Mouse buttons Glance can rebind in software (they reach Windows as these buttons).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MButton { Middle, Back, Forward, Dpi }

impl MButton {
    pub const ALL: [MButton; 4] = [MButton::Middle, MButton::Back, MButton::Forward, MButton::Dpi];
    pub fn label(self) -> &'static str {
        match self { MButton::Middle => "Middle button", MButton::Back => "Back button", MButton::Forward => "Forward button", MButton::Dpi => "DPI button" }
    }
}

/// What a mouse button does. `keys` uses the macro syntax of `crate::macros` ("Ctrl+C",
/// "Enter, P", "Shift+A, 100ms, \"text\"", "Capture"); empty = the button's normal action.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ButtonBind {
    pub keys: String,
    /// Repeat while the button is held (tap spam), every `interval_ms`.
    pub repeat: bool,
    pub interval_ms: u32,
}

impl Default for ButtonBind {
    fn default() -> Self { ButtonBind { keys: String::new(), repeat: false, interval_ms: 30 } }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MouseProfile {
    pub name: String,
    pub dpi: Vec<u32>,
    pub stage: u8,
    pub rate: u16,
    pub colors: Vec<u32>,
    pub options: std::collections::BTreeMap<String, u32>,
    /// Executable names (lower case, "game.exe") that switch to this profile. Ignored on profile 1,
    /// which applies to every other app.
    pub apps: Vec<String>,
    pub middle: ButtonBind,
    pub back: ButtonBind,
    pub forward: ButtonBind,
    /// Logitech G DPI button (empty = cycle DPI stages).
    pub dpi_button: ButtonBind,
}

impl Default for MouseProfile {
    fn default() -> Self {
        MouseProfile { name: String::new(), dpi: vec![800, 1600], stage: 0, rate: 1000, colors: Vec::new(), options: Default::default(), apps: Vec::new(), middle: Default::default(), back: Default::default(), forward: Default::default(), dpi_button: Default::default() }
    }
}

impl MouseProfile {
    pub fn bind(&self, b: MButton) -> &ButtonBind { match b { MButton::Middle => &self.middle, MButton::Back => &self.back, MButton::Forward => &self.forward, MButton::Dpi => &self.dpi_button } }
    pub fn bind_mut(&mut self, b: MButton) -> &mut ButtonBind { match b { MButton::Middle => &mut self.middle, MButton::Back => &mut self.back, MButton::Forward => &mut self.forward, MButton::Dpi => &mut self.dpi_button } }
}

pub const MOUSE_PROFILES: usize = 4;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MouseCfg {
    /// glance_mouse::Mouse::key (model, same on receiver and cable).
    pub key: String,
    pub name: String,
    /// Settings were read from the mouse once (first time it was seen).
    pub imported: bool,
    /// The DPI-button key stored in the mouse was read once (configs from 0.1.24 lacked it).
    pub dpi_imported: bool,
    pub profiles: Vec<MouseProfile>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedPos {
    /// Top-left in physical pixels.
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub schema: u32,
    pub metrics: Vec<MetricTile>,
    pub devices: Vec<DeviceCfg>,
    /// Device key whose percentage replaces the logo in the tray.
    pub tray_device: Option<String>,
    pub actions: Vec<Action>,
    pub panel_hotkey: Hotkey,
    pub capture_hotkey: Hotkey,
    pub panel_pos: Option<SavedPos>,
    pub bar_pos: Option<SavedPos>,
    pub pinned: bool,
    pub panel_visible: bool,
    pub bar_visible: bool,
    pub tray_capture: bool,
    pub hide_on_fullscreen: bool,
    pub save_dir: Option<PathBuf>,
    pub pen_color: u32,
    pub auto_update_check: bool,
    pub last_update_check: u64,
    /// Devices already notified for the current low-battery episode (kept across restarts).
    pub alerts_fired: Vec<String>,
    pub show_new_devices: bool,
    /// The first-run hint (tray icon may sit in the hidden-icons flyout) was shown.
    pub welcomed: bool,
    /// Tray devices as a strip on the taskbar (glyph beside "93%") instead of two tray icons each.
    pub tray_strip: bool,
    /// Mice configured in Settings › Mouse, four profiles each.
    pub mice: Vec<MouseCfg>,
    /// Keyboards with a per-key colour picture made in Glance.
    pub keyboards: Vec<KbdCfg>,
    /// Mice and keyboards (by key) Glance leaves to their own app: no settings, profiles or button
    /// bindings are sent; batteries still show.
    pub glance_off: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KbdCfg {
    pub key: String,
    /// 0xRRGGBB per key-map slot (128); 0 = off.
    pub colors: Vec<u32>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            schema: SCHEMA,
            metrics: vec![
                MetricTile { kind: MetricKind::Cpu, panel: true, bar: true },
                MetricTile { kind: MetricKind::Ram, panel: true, bar: true },
                MetricTile { kind: MetricKind::CpuTemp, panel: true, bar: false },
                MetricTile { kind: MetricKind::GpuTemp, panel: true, bar: true },
            ],
            devices: Vec::new(),
            tray_device: None,
            actions: vec![Action::Folder { path: String::new(), label: String::new() }, Action::Mute, Action::PlayPause, Action::NextTrack, Action::Capture],
            panel_hotkey: Hotkey { mods: MOD_CONTROL | MOD_SHIFT, vk: 0x47 },
            capture_hotkey: Hotkey { mods: 0, vk: 0x2C },
            panel_pos: None,
            bar_pos: None,
            pinned: false,
            panel_visible: true,
            bar_visible: false,
            tray_capture: true,
            hide_on_fullscreen: true,
            save_dir: None,
            pen_color: 0xE5484D,
            auto_update_check: true,
            last_update_check: 0,
            alerts_fired: Vec::new(),
            show_new_devices: true,
            welcomed: false,
            tray_strip: false,
            mice: Vec::new(),
            keyboards: Vec::new(),
            glance_off: Vec::new(),
        }
    }
}

impl Config {
    pub fn dir() -> PathBuf {
        let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        base.join("Glance")
    }
    pub fn path() -> PathBuf { Self::dir().join("config.json") }

    pub fn load() -> Config {
        let mut c = match std::fs::read(Self::path()) {
            Ok(bytes) => serde_json::from_slice::<Config>(&bytes).unwrap_or_else(|e| {
                crate::log(&format!("config.json unreadable ({e}), keeping a copy and using defaults"));
                let _ = std::fs::copy(Self::path(), Self::dir().join("config.broken.json"));
                Config::default()
            }),
            Err(_) => {
                let mut c = Config::default();
                // First run: point the folder tile at the user's Downloads.
                if let Some(home) = std::env::var_os("USERPROFILE") {
                    let dl = PathBuf::from(home).join("Downloads");
                    if let Some(Action::Folder { path, .. }) = c.actions.first_mut() { *path = dl.to_string_lossy().into_owned(); }
                }
                c
            }
        };
        c.normalize();
        c
    }

    /// Repairs lists edited by hand or written by an older version.
    pub fn normalize(&mut self) {
        self.schema = SCHEMA;
        for k in MetricKind::ALL {
            if !self.metrics.iter().any(|m| m.kind == k) { self.metrics.push(MetricTile { kind: k, panel: false, bar: false }); }
        }
        let mut seen = Vec::new();
        self.metrics.retain(|m| { let fresh = !seen.contains(&m.kind); seen.push(m.kind); fresh });
        let mut keys = Vec::new();
        self.devices.retain(|d| { let fresh = !d.key.is_empty() && !keys.contains(&d.key); keys.push(d.key.clone()); fresh });
        for d in &mut self.devices { d.threshold = d.threshold.min(90); }
        // 0.1.x kept a single tray device.
        if let Some(k) = self.tray_device.take() {
            if let Some(d) = self.devices.iter_mut().find(|d| d.key == k) { d.tray = true; }
        }
        self.actions.truncate(24);
        let mut mice = Vec::new();
        self.mice.retain(|m| { let fresh = !m.key.is_empty() && !mice.contains(&m.key); mice.push(m.key.clone()); fresh });
        for m in &mut self.mice {
            m.profiles.truncate(MOUSE_PROFILES);
            while m.profiles.len() < MOUSE_PROFILES { let p = m.profiles.first().cloned().map(|mut p| { p.apps.clear(); p }).unwrap_or_default(); m.profiles.push(p); }
            for p in &mut m.profiles {
                p.dpi.truncate(5);
                if p.dpi.is_empty() { p.dpi.push(800); }
                if p.stage as usize >= p.dpi.len() { p.stage = 0; }
                for a in &mut p.apps { *a = a.trim().to_lowercase(); }
                p.apps.retain(|a| !a.is_empty());
                for b in [&mut p.middle, &mut p.back, &mut p.forward, &mut p.dpi_button] { b.interval_ms = b.interval_ms.clamp(10, 1000); }
            }
        }
    }

    pub fn mouse(&self, key: &str) -> Option<&MouseCfg> { self.mice.iter().find(|m| m.key == key) }

    /// Whether Glance sets this mouse or keyboard (see `glance_off`).
    pub fn controls(&self, key: &str) -> bool { !self.glance_off.iter().any(|k| k == key) }

    /// The keyboard's picture settings, created (every key `fill`) on first use.
    pub fn keyboard_mut(&mut self, key: &str, fill: u32) -> &mut KbdCfg {
        if let Some(i) = self.keyboards.iter().position(|k| k.key == key) { let k = &mut self.keyboards[i]; k.colors.resize(128, fill); return k; }
        self.keyboards.push(KbdCfg { key: key.to_string(), colors: vec![fill; 128] });
        self.keyboards.last_mut().unwrap()
    }

    /// Profile index for the foreground app `exe` (lower case file name): the first profile 2..4 that
    /// lists it, else profile 1.
    pub fn mouse_profile_for(&self, key: &str, exe: &str) -> usize {
        self.mouse(key).and_then(|m| m.profiles.iter().enumerate().skip(1).find(|(_, p)| p.apps.iter().any(|a| a == exe)).map(|(i, _)| i)).unwrap_or(0)
    }

    pub fn save(&self) {
        let dir = Self::dir();
        let _ = std::fs::create_dir_all(&dir);
        let tmp = dir.join("config.json.tmp");
        match serde_json::to_vec_pretty(self) {
            Ok(bytes) => {
                if std::fs::write(&tmp, bytes).is_ok() {
                    let _ = std::fs::rename(&tmp, Self::path());
                }
            }
            Err(e) => crate::log(&format!("config save failed: {e}")),
        }
    }

    pub fn save_dir(&self) -> PathBuf {
        if let Some(p) = &self.save_dir { return p.clone(); }
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        home.join("Pictures").join("Glance")
    }

    pub fn device(&self, key: &str) -> Option<&DeviceCfg> { self.devices.iter().find(|d| d.key == key) }

    /// Shows the names given in Settings instead of the reported ones.
    pub fn apply_labels(&self, snap: &mut crate::state::Snapshot) {
        for d in &mut snap.devices {
            if let Some(l) = self.device(&d.key).and_then(|c| c.label.as_deref()).filter(|l| !l.trim().is_empty()) { d.name = l.trim().to_string(); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_roundtrip() {
        let c = Config::default();
        let s = serde_json::to_string(&c).unwrap();
        let back: Config = serde_json::from_str(&s).unwrap();
        assert_eq!(c, back);
        assert_eq!(c.panel_hotkey.text(), "Ctrl+Shift+G");
        assert_eq!(c.capture_hotkey.text(), "Print Screen");
        assert_eq!(c.pen_color, 0xE5484D);
    }

    #[test]
    fn old_or_partial_config_is_repaired() {
        let mut c: Config = serde_json::from_str(r#"{"metrics":[{"kind":"Cpu","panel":true,"bar":true},{"kind":"Cpu","panel":false,"bar":false}],
            "devices":[{"key":"a","threshold":200},{"key":"a"},{"key":""}]}"#).unwrap();
        c.normalize();
        assert_eq!(c.metrics.len(), 4);
        assert!(c.metrics[0].panel);
        assert_eq!(c.devices.len(), 1);
        assert_eq!(c.devices[0].threshold, 90);
        assert!(c.auto_update_check, "missing fields take defaults");
    }

    #[test]
    fn action_titles() {
        assert_eq!(Action::App { path: r"C:\Apps\Code.exe".into(), label: "".into() }.title(), "Code");
        assert_eq!(Action::Folder { path: r"C:\Users\me\Downloads\".into(), label: "".into() }.title(), "Downloads");
        assert_eq!(Action::Text { text: "hello\n  world".into(), label: "".into() }.title(), "hello world");
        assert_eq!(short("abcdefghij", 5), "abcd…");
    }
}
