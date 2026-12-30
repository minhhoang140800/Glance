//! The UI thread: owns every window, the config, the tray icon and the hotkeys.
use crate::config::{Action, Config, MetricKind};
use crate::gfx::{self, Icon};
use crate::state::Shared;
use crate::tray::{Tray, TrayFace, WM_TRAY};
use crate::ui::{Id, Surface};
use crate::views::{self, ActionItem, Toast, ToastKind, View};
use crate::{actions, alerts, win};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;

pub const WM_APP_DATA: u32 = WM_APP + 2;
pub const WM_APP_CAPTURE_DONE: u32 = WM_APP + 3;
pub const WM_APP_UPDATE: u32 = WM_APP + 4;
pub const WM_APP_SHOW: u32 = WM_APP + 5;

const HK_PANEL: i32 = 1;
const HK_CAPTURE: i32 = 2;

const T_FULLSCREEN: usize = 1;
const T_TIP: usize = 2;
const T_TOAST: usize = 3;
const T_FLASH: usize = 4;
const T_UPDATE_CHECK: usize = 5;
/// A single click that opens the panel waits this long for a possible double click (opens Settings).
const T_CLICK: usize = 6;
/// Device arrivals come in bursts: one mouse scan after the last of them.
const T_MOUSE_SCAN: usize = 7;

pub const MAIN_TITLE: &str = "Glance (main)";

#[derive(Clone, Debug, PartialEq)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(glance_update::Release),
    Downloading(u64, Option<u64>),
    Installing,
    Error(String),
}

type Deferred = Box<dyn FnOnce()>;

pub struct App {
    pub main: HWND,
    pub shared: Arc<Shared>,
    pub cfg: Config,
    pub panel: Surface,
    pub bar: Surface,
    pub toast: Surface,
    pub tip: Surface,
    pub settings: Option<crate::settings::Settings>,
    pub mice: crate::mouse::Mice,
    pub tray: Tray,
    pub strip: crate::taskstrip::Strip,
    pub view: View,
    toast_data: Option<Toast>,
    pending_toasts: Vec<(Toast, Instant)>,
    /// Profile each mouse was last shown in (a change pops a short notice).
    profile_shown: std::collections::HashMap<String, usize>,
    tip_text: String,
    tip_owner: (HWND, Id),
    muted: bool,
    flash: Option<usize>,
    icons: HashMap<String, Option<HICON>>,
    fullscreen_hidden: bool,
    pub hotkey_errors: Vec<String>,
    pub update: Arc<Mutex<UpdateState>>,
    capturing: bool,
    panel_before_capture: bool,
    capture_result: Arc<Mutex<Option<Result<glance_capture::CaptureOutcome, String>>>>,
    /// Text read by "Copy text" (OCR runs on the capture thread after the overlay closes).
    ocr_result: Arc<Mutex<Option<Result<String, String>>>>,
    wm_taskbar_created: u32,
    last_hide: Instant,
    open_started: Option<Instant>,
    /// The bar is hidden because the panel took its place (only one of the two is shown).
    bar_swapped: bool,
    /// Last processed cursor position per window, to ignore synthetic WM_MOUSEMOVE.
    last_move: (HWND, (i32, i32)),
    deferred: Vec<Deferred>,
    /// Panel opening held back until the double-click time has passed.
    pending_show: bool,
    /// The release that ends a double click on the strip must not count as a new click.
    swallow_up: bool,
    last_dbl: Instant,
    /// Single click on the bar (time, screen point, Settings page): the panel opens at once and a second
    /// click on it at the same spot within the double-click time counts as a double click on the bar.
    bar_click: Option<(Instant, (i32, i32), usize)>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app if it is not already borrowed (re-entrant messages fall back to DefWindowProc).
pub fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| match a.try_borrow_mut() {
        Ok(mut g) => g.as_mut().map(f),
        Err(_) => None,
    })
}

fn run_deferred() {
    loop {
        let jobs = with_app(|a| std::mem::take(&mut a.deferred)).unwrap_or_default();
        if jobs.is_empty() { break; }
        for j in jobs { j(); }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let r = with_app(|a| a.handle(hwnd, msg, wp, lp)).flatten();
    run_deferred();
    match r {
        Some(v) => v,
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

pub fn run(shared: Arc<Shared>) {
    win::register_class(Some(wndproc));
    let main = win::popup(MAIN_TITLE, WINDOW_EX_STYLE(0), None);
    let panel = win::popup("Glance", WS_EX_TOPMOST, None);
    let bar = win::popup("Glance bar", WS_EX_TOPMOST | WS_EX_NOACTIVATE, None);
    let toast = win::popup("Glance notification", WS_EX_TOPMOST | WS_EX_NOACTIVATE, None);
    let tip = win::popup("Glance tooltip", WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT, None);
    for h in [panel, bar, toast, tip] { win::style_dark(h, true); }
    let cfg = Config::load();
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    unsafe { let _ = ChangeWindowMessageFilterEx(main, taskbar_created, MSGFLT_ALLOW, None); let _ = ChangeWindowMessageFilterEx(main, WM_APP_SHOW, MSGFLT_ALLOW, None); }
    let app = App {
        main,
        shared: shared.clone(),
        cfg,
        panel: Surface::new(panel),
        bar: Surface::new(bar),
        toast: Surface::new(toast),
        tip: Surface::new(tip),
        settings: None,
        mice: crate::mouse::Mice::start(main),
        tray: Tray::new(main),
        strip: crate::taskstrip::Strip::new(),
        view: View::default(),
        toast_data: None,
        pending_toasts: Vec::new(),
        profile_shown: Default::default(),
        tip_text: String::new(),
        tip_owner: (HWND::default(), Id::None),
        muted: actions::is_muted(),
        flash: None,
        icons: HashMap::new(),
        fullscreen_hidden: false,
        hotkey_errors: Vec::new(),
        update: Arc::new(Mutex::new(UpdateState::Idle)),
        capturing: false,
        panel_before_capture: false,
        capture_result: Arc::new(Mutex::new(None)),
        ocr_result: Arc::new(Mutex::new(None)),
        wm_taskbar_created: taskbar_created,
        last_hide: Instant::now() - Duration::from_secs(5),
        open_started: None,
        bar_swapped: false,
        last_move: (HWND::default(), (i32::MIN, i32::MIN)),
        deferred: Vec::new(),
        pending_show: false,
        swallow_up: false,
        last_dbl: Instant::now() - Duration::from_secs(5),
        bar_click: None,
    };
    APP.with(|a| *a.borrow_mut() = Some(app));
    with_app(|a| a.start());
    let main_raw = main.0 as isize;
    crate::state::start(shared, move || unsafe {
        let _ = PostMessageW(Some(HWND(main_raw as _)), WM_APP_DATA, WPARAM(0), LPARAM(0));
    });
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if !crate::settings::pre_translate(&msg) {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    with_app(|a| a.shutdown());
    APP.with(|a| a.borrow_mut().take());
}

impl App {
    fn start(&mut self) {
        crate::log(&format!("ui created, mem {:.1} MB", crate::private_mb()));
        self.register_hotkeys();
        self.refresh(true);
        win::set_timer(self.main, T_FULLSCREEN, 1000);
        if self.cfg.bar_visible { self.show_bar(true); }
        // First update check a minute after start, then daily.
        if self.cfg.auto_update_check { win::set_timer(self.main, T_UPDATE_CHECK, 60_000); }
        if !crate::elevate::is_elevated() {
            crate::log("running without administrator rights: CPU temperature unavailable");
        }
        // Test hooks: --open panel | bar | settings:<page> | toast
        let args: Vec<String> = std::env::args().collect();
        for w in args.windows(2).filter(|w| w[0] == "--open") {
            match w[1].as_str() {
                "panel" => self.show_panel(),
                "bar" => self.show_bar(true),
                "capture" => self.start_capture(false),
                "toast" => self.push_toast(Toast { kind: ToastKind::LowBattery { device_icon: Icon::Gamepad }, title: "Low battery".into(), line: "Controller · 12%".into() }),
                p if p.starts_with("settings:") => { let n = p[9..].parse().unwrap_or(0); self.open_settings(Some(n)); }
                _ => {}
            }
        }
        self.cfg.welcomed = true;
        if !self.hotkey_errors.is_empty() {
            let line = self.hotkey_errors.join(", ");
            self.push_toast(Toast { kind: ToastKind::Warning, title: "Shortcut unavailable".into(), line: line.clone() });
        }
    }

    fn shutdown(&mut self) {
        crate::keyhook::uninstall();
        self.shared.stop();
        self.cfg.save();
        self.tray.remove();
        unsafe {
            let _ = UnregisterHotKey(Some(self.main), HK_PANEL);
            let _ = UnregisterHotKey(Some(self.main), HK_CAPTURE);
        }
        for (_, i) in self.icons.drain() { if let Some(i) = i { unsafe { let _ = DestroyIcon(i); } } }
    }

    pub fn defer(&mut self, f: impl FnOnce() + 'static) { self.deferred.push(Box::new(f)); }

    // ------------------------------------------------------------ hotkeys

    pub fn register_hotkeys(&mut self) {
        self.hotkey_errors.clear();
        unsafe {
            let _ = UnregisterHotKey(Some(self.main), HK_PANEL);
            let _ = UnregisterHotKey(Some(self.main), HK_CAPTURE);
            for (id, hk, what) in [(HK_PANEL, self.cfg.panel_hotkey, "Open panel"), (HK_CAPTURE, self.cfg.capture_hotkey, "Capture region")] {
                if hk.vk == 0 { continue; }
                let mods = HOT_KEY_MODIFIERS(hk.mods) | MOD_NOREPEAT;
                if RegisterHotKey(Some(self.main), id, mods, hk.vk).is_err() {
                    // Plain Print Screen is usually held by Snipping Tool: catch it with a keyboard hook.
                    if id == HK_CAPTURE && hk.mods == 0 && hk.vk == VK_SNAPSHOT.0 as u32 && crate::keyhook::install(self.main) {
                        crate::log("Print Screen taken by another app: using the keyboard hook");
                        continue;
                    }
                    crate::log(&format!("RegisterHotKey failed for {what} ({})", hk.text()));
                    self.hotkey_errors.push(format!("{} ({what})", hk.text()));
                }
            }
        }
        if !(self.cfg.capture_hotkey.mods == 0 && self.cfg.capture_hotkey.vk == VK_SNAPSHOT.0 as u32) { crate::keyhook::uninstall(); }
    }

    /// Tries a new hotkey; keeps the old one if Windows refuses it.
    pub fn try_hotkey(&mut self, capture: bool, hk: crate::config::Hotkey) -> Result<(), String> {
        let old = if capture { self.cfg.capture_hotkey } else { self.cfg.panel_hotkey };
        if capture { self.cfg.capture_hotkey = hk } else { self.cfg.panel_hotkey = hk }
        self.register_hotkeys();
        let failed = self.hotkey_errors.iter().any(|e| e.starts_with(&hk.text()));
        if failed {
            if capture { self.cfg.capture_hotkey = old } else { self.cfg.panel_hotkey = old }
            self.register_hotkeys();
            return Err(format!("{} is used by Windows or another app", hk.text()));
        }
        self.cfg.save();
        Ok(())
    }

    // ------------------------------------------------------------ view

    fn metric_mask(&self) -> u32 {
        let panel_vis = win::is_visible(self.panel.hwnd);
        let bar_vis = win::is_visible(self.bar.hwnd);
        let mut m = 0;
        for t in &self.cfg.metrics {
            if (t.panel && panel_vis) || (t.bar && bar_vis) {
                m |= match t.kind { MetricKind::Cpu => 1, MetricKind::Ram => 2, MetricKind::CpuTemp => 4, MetricKind::GpuTemp => 8 };
            }
        }
        m
    }

    pub fn update_demand(&self) {
        let mask = self.metric_mask();
        self.shared.set_visible(mask != 0, mask);
    }

    fn app_icon(&mut self, path: &str) -> Option<HICON> {
        if let Some(i) = self.icons.get(path) { return *i; }
        let i = actions::file_icon(path);
        self.icons.insert(path.to_string(), i);
        i
    }

    /// Rebuilds the view from config + snapshot and repaints what is visible.
    pub fn refresh(&mut self, layout: bool) {
        let mut snap = self.shared.snapshot();
        // Register devices seen for the first time, so Settings can list and order them.
        let mut cfg_changed = false;
        for d in &snap.devices {
            if let Some(c) = self.cfg.devices.iter_mut().find(|c| c.key == d.key) {
                if c.name != d.name && !d.name.is_empty() { c.name = d.name.clone(); cfg_changed = true; }
            } else {
                self.cfg.devices.push(crate::config::DeviceCfg { key: d.key.clone(), name: d.name.clone(), kind: d.kind.clone(), panel: self.cfg.show_new_devices, ..Default::default() });
                cfg_changed = true;
            }
        }
        self.cfg.apply_labels(&mut snap);
        let mut v = View { pinned: self.cfg.pinned, ..Default::default() };
        for t in &self.cfg.metrics {
            let item = views::metric_item(t.kind, &snap);
            if t.panel { v.metrics.push(item.clone()); }
            if t.bar { v.bar_metrics.push(item); }
        }
        for (d, panel, bar, threshold) in views::ordered_devices(&self.cfg, &snap) {
            let mut item = views::device_item(d, threshold);
            item.icon = views::device_icon(&self.cfg, &d.key, &d.kind);
            if panel { v.devices.push(item.clone()); }
            if bar { v.bar_devices.push(item); }
        }
        if v.devices.is_empty() {
            v.device_note = Some(if !snap.battery_ready { "Looking for wireless devices…".into() } else { "No wireless devices found".into() });
        }
        let actions_cfg = self.cfg.actions.clone();
        for (i, a) in actions_cfg.iter().enumerate() {
            let mut item = ActionItem { icon: Icon::Apps, hicon: None, tip: a.title(), active: false, flash: self.flash == Some(i), image: None };
            match a {
                Action::App { path, .. } => { item.hicon = self.app_icon(path); item.tip = format!("Open {}", a.title()); }
                Action::Folder { path, .. } => {
                    item.icon = Icon::Folder;
                    item.tip = if path.is_empty() { "Open folder\nChoose a folder in Settings".into() } else { format!("Open {}\n{}", a.title(), path) };
                }
                Action::Mute => { item.icon = if self.muted { Icon::Mute } else { Icon::Volume }; item.active = self.muted; item.tip = if self.muted { "Unmute".into() } else { "Mute".into() }; }
                Action::PlayPause => { item.icon = Icon::PlayPause; item.tip = "Play / pause".into(); }
                Action::NextTrack => { item.icon = Icon::Next; item.tip = "Next track".into(); }
                Action::Capture => { item.icon = Icon::Capture; item.tip = format!("Capture region\n{}", self.cfg.capture_hotkey.text()); }
                Action::QrScan => { item.icon = Icon::Qr; item.tip = "Scan QR\nCopies the content of a QR code".into(); }
                Action::Text { text, .. } => { item.icon = Icon::Text; item.tip = format!("Copy text\n{}", crate::config::short(text, 60)); }
                Action::Image { path, .. } => { item.icon = Icon::Image; item.image = Some(path.clone()); item.tip = format!("Copy image\n{}", a.title()); }
            }
            v.actions.push(item);
        }
        v.panel_visible = self.cfg.panel_visible;
        v.update_dot = matches!(*self.update.lock().unwrap(), UpdateState::Available(_));
        // Re-place only the window whose size really changed: moving a window under the cursor makes
        // Windows send WM_MOUSELEAVE, which would close an open tooltip on every value update.
        let panel_changed = layout || views::panel_size(&v) != views::panel_size(&self.view);
        let bar_changed = layout || views::bar_width(&v) != views::bar_width(&self.view);
        self.view = v;
        if cfg_changed { self.cfg.save(); }
        if panel_changed && win::is_visible(self.panel.hwnd) { self.layout_panel(false); }
        if bar_changed && win::is_visible(self.bar.hwnd) { self.layout_bar(); }
        win::invalidate(self.panel.hwnd);
        win::invalidate(self.bar.hwnd);
        self.update_tray(&snap);
        if let Some(s) = self.settings.as_ref() { win::invalidate(s.surface.hwnd); }
        self.refresh_tip_text();
    }

    fn update_tray(&mut self, snap: &crate::state::Snapshot) {
        let mut tip = String::from("Glance");
        for (d, _, _, _) in views::ordered_devices(&self.cfg, snap).iter().take(4) {
            let v = match (d.percent, &d.level_text) { (Some(p), _) => format!("{p}%"), (None, Some(t)) => t.clone(), _ => "—".into() };
            tip += &format!("\n{} {}{}", d.name, v, if d.charging && !d.stale { " (charging)" } else { "" });
        }
        // Devices chosen for the tray get two tray icons side by side: glyph, then percentage.
        let mut list = Vec::new();
        for c in self.cfg.devices.iter().filter(|c| c.tray) {
            let Some(d) = snap.devices.iter().find(|d| d.key == c.key) else { continue };
            // The percentage icon has room for the digits only ("100" still fits).
            let text = match (d.percent, &d.level_text) { (Some(p), _) => p.to_string(), (None, Some(t)) => t.chars().take(1).collect(), _ => "–".into() };
            let alert = views::battery_alert(d.percent, d.level_text.as_deref(), c.threshold, d.charging && !d.stale);
            let color = if d.charging && !d.stale { gfx::MINT } else if alert > 0 { views::alert_color(alert, 0) } else { 0 };
            let tip = format!("{} {}{}", d.name, match d.percent { Some(p) => format!("{p}%"), None => d.level_text.clone().unwrap_or_default() }, if d.charging && !d.stale { " (charging)" } else { "" });
            list.push(crate::tray::TrayDevice { key: c.key.clone(), icon: views::device_icon(&self.cfg, &c.key, &d.kind), text, color, tip });
        }
        if self.cfg.tray_strip {
            // Battery Monitor style: glyph and "93%" side by side in a strip on the taskbar.
            let items = list.iter().map(|d| crate::taskstrip::StripItem { icon: d.icon, text: if d.text.chars().all(|c| c.is_ascii_digit()) { format!("{}%", d.text) } else { d.text.clone() }, color: d.color }).collect();
            self.tray.set_devices(&[]);
            self.strip.set(items);
        } else {
            // Real tray icons: the taskbar keeps room for them and hides them under full-screen apps.
            self.strip.set(Vec::new());
            self.tray.set_devices(&list);
        }
        let face = TrayFace::Logo;
        self.tray.set(&face, &tip);
        self.tray.set_capture(self.cfg.tray_capture);
    }

    fn evaluate_alerts(&mut self) {
        let mut snap = {
            let mut s = self.shared.snap.lock().unwrap();
            if !s.fresh_poll { return; }
            s.fresh_poll = false;
            s.clone()
        };
        self.cfg.apply_labels(&mut snap);
        let mut fired = std::mem::take(&mut self.cfg.alerts_fired);
        let before = fired.clone();
        for d in snap.devices.iter().filter(|d| !d.stale) {
            let threshold = self.cfg.device(&d.key).map(|c| c.threshold).unwrap_or(20);
            let r = alerts::Reading { percent: d.percent, charging: d.charging, asleep: d.asleep, connected: d.connected };
            if alerts::evaluate(&d.key, r, threshold, &mut fired) {
                let p = d.percent.unwrap_or(0);
                let name = if d.name.is_empty() { "Device".to_string() } else { d.name.clone() };
                self.push_toast(Toast { kind: ToastKind::LowBattery { device_icon: Icon::for_kind(&d.kind) }, title: "Low battery".into(), line: format!("{name} · {p}%") });
            }
        }
        self.cfg.alerts_fired = fired;
        if self.cfg.alerts_fired != before { self.cfg.save(); }
    }

    // ------------------------------------------------------------ panel

    fn layout_panel(&mut self, reposition: bool) {
        let (w_dip, h_dip) = views::panel_size(&self.view);
        let hwnd = self.panel.hwnd;
        let visible = win::is_visible(hwnd);
        let (x, y, scale) = if reposition || !visible {
            let (cx, cy) = win::cursor();
            let m = win::monitor_at(cx, cy);
            let s = m.dpi / 96.0;
            let (w, h) = ((w_dip * s) as i32, (h_dip * s) as i32);
            match self.cfg.panel_pos.filter(|p| win::point_on_screen(p.x + 20, p.y + 20)) {
                Some(p) => {
                    let m2 = win::monitor_at(p.x + 20, p.y + 20);
                    let s2 = m2.dpi / 96.0;
                    let (x, y) = win::clamp_to_monitor(p.x, p.y, (w_dip * s2) as i32, (h_dip * s2) as i32);
                    (x, y, s2)
                }
                None => {
                    // Above the tray, inside the work area of the monitor with the cursor.
                    let margin = (12.0 * s) as i32;
                    let tray = self.tray.rect();
                    let anchor_x = tray.filter(|r| r.left >= m.rect.left && r.right <= m.rect.right).map(|r| (r.left + r.right) / 2 + w / 3).unwrap_or(m.work.right);
                    let x = (anchor_x - w).min(m.work.right - w - margin).max(m.work.left + margin);
                    let y = m.work.bottom - h - margin;
                    (x, y, s)
                }
            }
        } else {
            // Height changes (devices come and go): a panel in the lower half grows upwards.
            let r = win::window_rect(hwnd);
            let s = win::dpi_of(hwnd) / 96.0;
            let m = win::monitor_at((r.left + r.right) / 2, (r.top + r.bottom) / 2);
            let new_h = (h_dip * s).round() as i32;
            let y = if (r.top + r.bottom) / 2 > (m.rect.top + m.rect.bottom) / 2 { r.bottom - new_h } else { r.top };
            (r.left, y, s)
        };
        let (w, h) = ((w_dip * scale).round() as i32, (h_dip * scale).round() as i32);
        let (x, y) = win::clamp_to_monitor(x, y, w, h);
        win::place(hwnd, x, y, w, h, true, false);
        self.panel.resize_canvas();
        self.panel.size = (w_dip, h_dip);
    }

    pub fn show_panel(&mut self) {
        self.pending_show = false;
        if self.capturing { return; }
        self.open_started = Some(Instant::now());
        self.refresh(false);
        // The bar and the panel never show together: the panel opens where the bar was.
        let bar_rect = if win::is_visible(self.bar.hwnd) { Some(win::window_rect(self.bar.hwnd)) } else { None };
        if bar_rect.is_some() { win::hide(self.bar.hwnd); self.bar_swapped = true; crate::log("bar hidden: panel opened"); }
        self.layout_panel(true);
        if let Some(b) = bar_rect {
            let r = win::window_rect(self.panel.hwnd);
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let (x, y) = win::clamp_to_monitor(b.right - w, b.bottom - h, w, h);
            win::place(self.panel.hwnd, x, y, w, h, true, false);
        }
        unsafe {
            let _ = ShowWindow(self.panel.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.panel.hwnd);
        }
        self.panel.focus = None;
        self.update_demand();
        win::invalidate(self.panel.hwnd);
    }

    pub fn hide_panel(&mut self) {
        self.pending_show = false;
        if !win::is_visible(self.panel.hwnd) { return; }
        win::hide(self.panel.hwnd);
        self.hide_tip();
        self.last_hide = Instant::now();
        if self.bar_swapped {
            self.bar_swapped = false;
            if self.cfg.bar_visible && !self.fullscreen_hidden && !self.capturing {
                unsafe { let _ = ShowWindow(self.bar.hwnd, SW_SHOWNOACTIVATE); }
            }
        }
        self.update_demand();
    }

    /// Click on the strip or the tray icon: hide at once, but hold the opening back for a double click.
    fn click_toggle(&mut self) {
        if win::is_visible(self.panel.hwnd) || self.last_hide.elapsed() <= Duration::from_millis(250) { self.toggle_panel(); }
        else { self.defer_show(); }
    }

    fn defer_show(&mut self) {
        self.pending_show = true;
        win::set_timer(self.main, T_CLICK, unsafe { GetDoubleClickTime() });
    }

    /// Double click on the strip, the bar or the tray icon: Settings, on the page for what was clicked.
    fn double_click(&mut self, page: usize) {
        win::kill_timer(self.main, T_CLICK);
        self.pending_show = false;
        self.hide_tip();
        self.open_settings(Some(page));
    }

    /// Second press of a double click that started on the bar (the panel has replaced the bar by now).
    fn bar_double_click(&mut self) -> bool {
        let Some((at, (bx, by), page)) = self.bar_click.take() else { return false };
        let (cx, cy) = win::cursor();
        let (dx, dy) = unsafe { (GetSystemMetrics(SM_CXDOUBLECLK), GetSystemMetrics(SM_CYDOUBLECLK)) };
        if at.elapsed() > Duration::from_millis(unsafe { GetDoubleClickTime() } as u64) || (cx - bx).abs() > dx || (cy - by).abs() > dy { return false; }
        self.hide_panel();
        self.double_click(page);
        true
    }

    pub fn toggle_panel(&mut self) {
        if win::is_visible(self.panel.hwnd) { self.hide_panel(); }
        // A click on the tray icon first deactivates (hides) the panel: do not reopen it at once.
        else if self.last_hide.elapsed() > Duration::from_millis(250) { self.show_panel(); }
    }

    // ------------------------------------------------------------ bar

    fn layout_bar(&mut self) {
        let w_dip = views::bar_width(&self.view);
        let hwnd = self.bar.hwnd;
        let (x, y, s) = if win::is_visible(hwnd) {
            let r = win::window_rect(hwnd);
            (r.left, r.top, win::dpi_of(hwnd) / 96.0)
        } else {
            match self.cfg.bar_pos.filter(|p| win::point_on_screen(p.x + 10, p.y + 10)) {
                Some(p) => { let m = win::monitor_at(p.x + 10, p.y + 10); (p.x, p.y, m.dpi / 96.0) }
                None => {
                    let m = win::monitor_at(win::cursor().0, win::cursor().1);
                    let s = m.dpi / 96.0;
                    let (w, h) = ((w_dip * s) as i32, (views::BAR_H * s) as i32);
                    (m.work.right - w - (12.0 * s) as i32, m.work.bottom - h - (8.0 * s) as i32, s)
                }
            }
        };
        let (w, h) = ((w_dip * s).round() as i32, (views::BAR_H * s).round() as i32);
        let (x, y) = win::clamp_to_monitor(x, y, w, h);
        win::place(hwnd, x, y, w, h, true, false);
        self.bar.resize_canvas();
        self.bar.size = (w_dip, views::BAR_H);
    }

    pub fn show_bar(&mut self, on: bool) {
        self.cfg.bar_visible = on;
        if on {
            if win::is_visible(self.panel.hwnd) { self.hide_panel(); }
            self.refresh(false);
            self.layout_bar();
            unsafe { let _ = ShowWindow(self.bar.hwnd, SW_SHOWNOACTIVATE); }
        } else {
            win::hide(self.bar.hwnd);
        }
        self.cfg.save();
        self.update_demand();
    }

    /// Keeps a dropped window on screen (taskbar area allowed) and snaps it to a nearby edge:
    /// screen edges, or the top edge of the taskbar.
    fn drop_window(&mut self, hwnd: HWND) {
        let r = win::window_rect(hwnd);
        let m = win::monitor_at((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        let s = m.dpi / 96.0;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let snap = (16.0 * s) as i32;
        let (mut x, mut y) = (r.left, r.top);
        // Over a top or bottom taskbar: centre it in the taskbar band and keep x free (snapping to the
        // band's edges made any spot except flush with the bottom unreachable).
        let cy = (r.top + r.bottom) / 2;
        let band = if cy >= m.work.bottom && m.rect.bottom > m.work.bottom { Some((m.work.bottom, m.rect.bottom)) }
            else if cy < m.work.top && m.work.top > m.rect.top { Some((m.rect.top, m.work.top)) } else { None };
        if let Some((top, bottom)) = band {
            y = if h <= bottom - top { top + (bottom - top - h) / 2 } else if cy >= m.work.bottom { m.rect.bottom - h } else { m.rect.top };
        } else {
            for edge in [m.rect.bottom, m.work.bottom] { if (edge - r.bottom).abs() < snap { y = edge - h; } }
            for edge in [m.rect.top, m.work.top] { if (r.top - edge).abs() < snap { y = edge; } }
        }
        for edge in [m.rect.right, m.work.right] { if (edge - r.right).abs() < snap { x = edge - w; } }
        for edge in [m.rect.left, m.work.left] { if (r.left - edge).abs() < snap { x = edge; } }
        let (x, y) = win::clamp_to_monitor(x, y, w, h);
        win::place(hwnd, x, y, w, h, true, false);
        let pos = Some(crate::config::SavedPos { x, y });
        if hwnd == self.bar.hwnd { self.cfg.bar_pos = pos; } else { self.cfg.panel_pos = pos; }
        self.cfg.save();
        // Dropped on a monitor with another DPI: rebuild the canvas and size for it.
        if let Some(surf) = self.surface(hwnd) {
            if surf.canvas.as_ref().map(|c| (c.dpi - win::dpi_of(hwnd)).abs() > 0.5).unwrap_or(false) {
                if hwnd == self.bar.hwnd { self.bar.canvas = None; self.layout_bar(); } else { self.panel.canvas = None; self.layout_panel(false); }
                win::invalidate(hwnd);
            }
        }
    }

    /// The taskbar is topmost too and wins z-order when clicked: put our windows back on top.
    fn keep_on_top(&self) {
        let mut raised = false;
        for h in [self.bar.hwnd, self.panel.hwnd] {
            if !win::is_visible(h) { continue; }
            let r = win::window_rect(h);
            let work = win::monitor_at((r.left + r.right) / 2, (r.top + r.bottom) / 2).work;
            let over_taskbar = r.bottom > work.bottom || r.top < work.top || r.left < work.left || r.right > work.right;
            if over_taskbar {
                unsafe { let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); }
                raised = true;
            }
        }
        // Raising the panel or bar would put it over an open tooltip or toast (it closed "after a second").
        if raised {
            for h in [self.toast.hwnd, self.tip.hwnd] {
                if win::is_visible(h) {
                    unsafe { let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); }
                }
            }
        }
    }

    fn check_fullscreen(&mut self) {
        if self.capturing { return; }
        let ours = [self.panel.hwnd, self.bar.hwnd, self.toast.hwnd, self.tip.hwnd, self.main, self.strip.hwnd];
        let full = win::fullscreen_monitors(&ours);
        let bar_mon = win::monitor_of(self.bar.hwnd).handle;
        let should_hide = self.cfg.hide_on_fullscreen && self.cfg.bar_visible && full.contains(&bar_mon);
        if should_hide && !self.fullscreen_hidden {
            self.fullscreen_hidden = true;
            crate::log(&format!("bar hidden: full-screen window on its monitor (foreground: {})", win::class_of(unsafe { GetForegroundWindow() })));
            win::hide(self.bar.hwnd);
            self.update_demand();
        } else if !should_hide && self.fullscreen_hidden {
            self.fullscreen_hidden = false;
            if self.cfg.bar_visible && !self.bar_swapped { unsafe { let _ = ShowWindow(self.bar.hwnd, SW_SHOWNOACTIVATE); } }
            self.update_demand();
        }
        // The strip is a child of the taskbar (hidden with it under full-screen apps); follow the tray's edge.
        self.strip.update();
        if full.is_empty() { self.next_toast(); }
    }

    /// Shows the next queued toast unless one is open or an app is full screen.
    fn next_toast(&mut self) {
        if self.toast_data.is_some() || self.pending_toasts.is_empty() { return; }
        let ours = [self.panel.hwnd, self.bar.hwnd, self.toast.hwnd, self.tip.hwnd, self.main, self.strip.hwnd];
        if win::fullscreen_app_active(&ours).is_some() { return; }
        while !self.pending_toasts.is_empty() {
            let (t, queued_at) = self.pending_toasts.remove(0);
            if !matches!(t.kind, ToastKind::LowBattery { .. }) && queued_at.elapsed() > Duration::from_secs(10) {
                continue;
            }
            self.show_toast(t);
            break;
        }
    }

    // ------------------------------------------------------------ toast & tooltip

    pub fn push_toast(&mut self, t: Toast) {
        let ours = [self.panel.hwnd, self.bar.hwnd, self.toast.hwnd, self.tip.hwnd, self.main, self.strip.hwnd];
        if self.toast_data.is_some() || win::fullscreen_app_active(&ours).is_some() {
            if matches!(t.kind, ToastKind::Info) {
                self.pending_toasts.retain(|(p, _)| !matches!(p.kind, ToastKind::Info));
            }
            self.pending_toasts.push((t, Instant::now()));
            return;
        }
        self.show_toast(t);
    }

    fn show_toast(&mut self, t: Toast) {
        // Place notifications at Windows' default toast position: bottom-right of the primary monitor work area.
        let m = win::monitor_info(unsafe { windows::Win32::Graphics::Gdi::MonitorFromWindow(GetDesktopWindow(), windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTOPRIMARY) });
        let s = m.dpi / 96.0;
        let (w, h) = ((views::TOAST_W * s) as i32, (views::TOAST_H * s) as i32);
        let margin = (16.0 * s) as i32;
        let mut x = m.work.right - w - margin;
        let mut y = m.work.bottom - h - margin;
        let bar_shown = self.cfg.bar_visible && win::is_visible(self.bar.hwnd);
        if matches!(t.kind, ToastKind::Profile) && bar_shown {
            // Beside the bar, on its screen: under it when it sits in the top half, else above it.
            let br = win::window_rect(self.bar.hwnd);
            let bm = win::monitor_info(unsafe { windows::Win32::Graphics::Gdi::MonitorFromWindow(self.bar.hwnd, windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST) });
            let gap = (8.0 * bm.dpi / 96.0) as i32;
            x = (br.right - w).clamp(bm.work.left + gap, bm.work.right - w - gap);
            y = if (br.top + br.bottom) / 2 < (bm.work.top + bm.work.bottom) / 2 { br.bottom + gap } else { br.top - h - gap };
        } else if bar_shown {
            let br = win::window_rect(self.bar.hwnd);
            if br.bottom > y && br.top < y + h && br.right > x && br.left < x + w { y = br.top - h - margin / 2; }
        }
        win::place(self.toast.hwnd, x, y, w, h, true, false);
        self.toast.resize_canvas();
        let timeout_ms = match t.kind { ToastKind::LowBattery { .. } => 10_000, ToastKind::Profile => 1_500, _ => 2_000 };
        self.toast_data = Some(t);
        unsafe { let _ = ShowWindow(self.toast.hwnd, SW_SHOWNOACTIVATE); }
        win::invalidate(self.toast.hwnd);
        win::kill_timer(self.main, T_TOAST);
        win::set_timer(self.main, T_TOAST, timeout_ms);
    }

    fn close_toast(&mut self) {
        win::kill_timer(self.main, T_TOAST);
        win::hide(self.toast.hwnd);
        self.toast_data = None;
        self.next_toast();
    }

    fn schedule_tip(&mut self, hwnd: HWND, id: Id, immediate: bool) {
        if self.tip_owner == (hwnd, id) && (win::is_visible(self.tip.hwnd) || !immediate) { return; }
        self.tip_owner = (hwnd, id);
        win::hide(self.tip.hwnd);
        if id == Id::None || id == Id::Drag { win::kill_timer(self.main, T_TIP); return; }
        if immediate { self.show_tip(); } else { win::set_timer(self.main, T_TIP, 450); }
    }

    fn surface_mut(&mut self, hwnd: HWND) -> Option<&mut Surface> {
        if hwnd == self.panel.hwnd { Some(&mut self.panel) }
        else if hwnd == self.bar.hwnd { Some(&mut self.bar) }
        else if hwnd == self.toast.hwnd { Some(&mut self.toast) }
        else if let Some(s) = self.settings.as_mut().filter(|s| s.surface.hwnd == hwnd) { Some(&mut s.surface) }
        else { None }
    }

    fn surface(&self, hwnd: HWND) -> Option<&Surface> {
        if hwnd == self.panel.hwnd { Some(&self.panel) }
        else if hwnd == self.bar.hwnd { Some(&self.bar) }
        else if hwnd == self.toast.hwnd { Some(&self.toast) }
        else if let Some(s) = self.settings.as_ref().filter(|s| s.surface.hwnd == hwnd) { Some(&s.surface) }
        else { None }
    }

    fn show_tip(&mut self) {
        win::kill_timer(self.main, T_TIP);
        let (hwnd, id) = self.tip_owner;
        let Some(surf) = self.surface(hwnd) else { return };
        let Some(hit) = surf.hit(id) else { return };
        if hit.tip.is_empty() || !win::is_visible(hwnd) { return; }
        let text = hit.tip.clone();
        let Some((x, y, w, h)) = surf.screen_rect(id) else { return };
        let m = win::monitor_at(x + w / 2, y + h / 2);
        let s = m.dpi / 96.0;
        let (tw, th) = views::tip_size(&text);
        let (tw, th) = ((tw * s) as i32, (th * s) as i32);
        let gap = (6.0 * s) as i32;
        let mut ty = y - th - gap;
        if ty < m.work.top { ty = y + h + gap; }
        let tx = (x + w / 2 - tw / 2).max(m.work.left + gap).min(m.work.right - tw - gap);
        self.tip_text = text;
        win::place(self.tip.hwnd, tx, ty, tw, th, true, false);
        self.tip.resize_canvas();
        unsafe { let _ = ShowWindow(self.tip.hwnd, SW_SHOWNOACTIVATE); }
        win::invalidate(self.tip.hwnd);
    }

    /// Live values change while a tooltip is open: keep its text current.
    fn refresh_tip_text(&mut self) {
        if !win::is_visible(self.tip.hwnd) { return; }
        let (hwnd, id) = self.tip_owner;
        let new = self.surface(hwnd).and_then(|s| s.hit(id)).map(|h| h.tip.clone());
        if let Some(t) = new { if t != self.tip_text { self.show_tip(); } }
    }

    pub fn hide_tip(&mut self) {
        win::kill_timer(self.main, T_TIP);
        win::hide(self.tip.hwnd);
        self.tip_owner = (HWND::default(), Id::None);
    }

    // ------------------------------------------------------------ actions

    pub fn start_capture(&mut self, from_panel: bool) { self.start_capture_mode(from_panel, false) }

    /// `qr_only`: scan mode, the content of the QR code the user drags over is copied.
    pub fn start_capture_mode(&mut self, from_panel: bool, qr_only: bool) {
        if self.capturing { return; }
        self.capturing = true;
        // Dragging the area uses the default mouse profile, also over a game that has its own.
        self.mice.capture.store(true, std::sync::atomic::Ordering::Relaxed);
        self.apply_mouse(None);
        self.panel_before_capture = from_panel && self.cfg.pinned && win::is_visible(self.panel.hwnd);
        self.hide_panel();
        self.hide_tip();
        if self.toast_data.is_some() { win::hide(self.toast.hwnd); }
        let opts = glance_capture::CaptureOptions { default_color: self.cfg.pen_color, accent: gfx::MINT, save_dir: self.cfg.save_dir(), qr_only };
        let result = self.capture_result.clone();
        let ocr_result = self.ocr_result.clone();
        let mouse_capture = self.mice.capture.clone();
        let main = self.main.0 as isize;
        let delay = if from_panel { 180 } else { 30 };
        std::thread::Builder::new().name("capture".into()).spawn(move || {
            // Let DWM remove the panel from the screen before it is frozen.
            std::thread::sleep(Duration::from_millis(delay));
            unsafe {
                use windows::Win32::System::Com::*;
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            let mut r = std::panic::catch_unwind(|| glance_capture::run(&opts)).unwrap_or_else(|_| Err("capture crashed".into()));
            // The app behind gets its mouse profile back now, not after the text is read.
            mouse_capture.store(false, std::sync::atomic::Ordering::Relaxed);
            unsafe { let _ = PostMessageW(Some(HWND(main as _)), crate::mouse::WM_APP_FOREGROUND, WPARAM(0), LPARAM(0)); }
            if let Ok(glance_capture::CaptureOutcome::Text { width, height, grey }) = &mut r {
                let text = crate::ocr::extract(*width, *height, grey);
                *ocr_result.lock().unwrap() = Some(text);
                *grey = Vec::new();
            }
            *result.lock().unwrap() = Some(r);
            unsafe { let _ = PostMessageW(Some(HWND(main as _)), WM_APP_CAPTURE_DONE, WPARAM(0), LPARAM(0)); }
        }).ok();
    }

    fn capture_done(&mut self) {
        self.capturing = false;
        let r = self.capture_result.lock().unwrap().take();
        match r {
            Some(Ok(glance_capture::CaptureOutcome::Saved(p))) => {
                let shown = p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
                self.push_toast(Toast { kind: ToastKind::Info, title: "Saved".into(), line: crate::config::short(&shown, 40) });
            }
            Some(Ok(glance_capture::CaptureOutcome::QrCopied(text))) => {
                // Show links only; other content (Wi-Fi passwords, codes) stays off the screen.
                let link = text.trim();
                let lower = link.to_ascii_lowercase();
                let host = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")).and_then(|r| r.split(['/', '?', '#']).next()).unwrap_or("");
                let line = if !host.is_empty() && !link.contains(char::is_whitespace) { link.to_string() } else { "Content is on the clipboard".into() };
                self.push_toast(Toast { kind: ToastKind::Info, title: "QR copied".into(), line: crate::config::short(&line, 40) });
            }
            Some(Ok(glance_capture::CaptureOutcome::Text { .. })) => {
                let text = self.ocr_result.lock().unwrap().take().unwrap_or_else(|| Err("No text found".into()));
                match text.and_then(|t| actions::copy_text(self.main, &t).map(|_| t)) {
                    // The text itself stays off the screen (it may be a password or a code).
                    Ok(t) => self.push_toast(Toast { kind: ToastKind::Info, title: "Text copied".into(), line: format!("{} characters on the clipboard", t.chars().count()) }),
                    Err(e) => self.push_toast(Toast { kind: ToastKind::Warning, title: "Copy text".into(), line: crate::config::short(&e, 40) }),
                }
            }
            Some(Ok(glance_capture::CaptureOutcome::Copied)) => {
                self.push_toast(Toast { kind: ToastKind::Info, title: "Copied".into(), line: "Image is on the clipboard".into() });
            }
            Some(Err(e)) => {
                crate::log(&format!("capture failed: {e}"));
                self.push_toast(Toast { kind: ToastKind::Warning, title: "Capture failed".into(), line: crate::config::short(&e, 40) });
            }
            _ => {}
        }
        if self.toast_data.is_some() { unsafe { let _ = ShowWindow(self.toast.hwnd, SW_SHOWNOACTIVATE); } }
        if self.panel_before_capture { self.show_panel(); }
        else if self.cfg.bar_visible && !self.fullscreen_hidden && !win::is_visible(self.bar.hwnd) {
            unsafe { let _ = ShowWindow(self.bar.hwnd, SW_SHOWNOACTIVATE); }
            self.update_demand();
        }
    }

    fn run_action(&mut self, i: usize) {
        let Some(a) = self.cfg.actions.get(i).cloned() else { return };
        let result: Result<bool, String> = match &a {
            Action::App { path, .. } | Action::Folder { path, .. } => {
                let r = actions::open(path).map(|_| false);
                if r.is_ok() && !self.cfg.pinned { self.hide_panel(); }
                r
            }
            Action::Mute => actions::toggle_mute().map(|m| { self.muted = m; false }),
            Action::PlayPause => { actions::play_pause(); Ok(false) }
            Action::NextTrack => { actions::next_track(); Ok(false) }
            Action::Capture => { self.start_capture(true); Ok(false) }
            Action::QrScan => { self.start_capture_mode(true, true); Ok(false) }
            Action::Text { text, .. } => actions::copy_text(self.main, text).map(|_| true),
            Action::Image { path, .. } => actions::copy_image(self.main, path).map(|_| true),
        };
        match result {
            Ok(true) => { self.flash = Some(i); win::set_timer(self.main, T_FLASH, 900); self.refresh(false); }
            Ok(false) => self.refresh(false),
            Err(e) => {
                crate::log(&format!("action failed: {e}"));
                self.push_toast(Toast { kind: ToastKind::Warning, title: a.title(), line: crate::config::short(&e, 44) });
            }
        }
    }

    fn click(&mut self, hwnd: HWND, id: Id) {
        if hwnd == self.panel.hwnd {
            match id {
                Id::Pin => { self.cfg.pinned = !self.cfg.pinned; self.cfg.save(); self.refresh(false); }
                Id::Collapse => { self.hide_panel(); self.show_bar(true); }
                Id::Close => { self.hide_panel(); }
                Id::Gear => { self.open_settings(None); }
                Id::Action(i) => self.run_action(i as usize),
                Id::Device(_) | Id::Metric(_) => { let o = self.tip_owner; if o.1 != id { self.schedule_tip(hwnd, id, true); } }
                _ => {}
            }
        } else if hwnd == self.bar.hwnd {
            match id {
                Id::Expand | Id::Metric(_) | Id::Device(_) => {
                    let page = match id { Id::Device(_) => crate::settings::PAGE_DEVICES, Id::Metric(_) => crate::settings::PAGE_PANEL, _ => crate::settings::PAGE_GENERAL };
                    self.bar_click = Some((Instant::now(), win::cursor(), page));
                    self.show_panel();
                }
                _ => {}
            }
        } else if hwnd == self.toast.hwnd {
            match id {
                Id::Close => self.close_toast(),
                Id::Body => {
                    let low = matches!(self.toast_data.as_ref().map(|t| &t.kind), Some(ToastKind::LowBattery { .. }));
                    let saved = self.toast_data.as_ref().map(|t| t.title == "Saved").unwrap_or(false);
                    self.close_toast();
                    if low { self.show_panel(); }
                    if saved { let _ = actions::open(&self.cfg.save_dir().to_string_lossy()); }
                }
                _ => {}
            }
        }
    }

    pub fn open_settings(&mut self, page: Option<usize>) {
        if !self.cfg.pinned { self.hide_panel(); }
        if self.settings.is_none() { self.settings = Some(crate::settings::Settings::create(self)); }
        if let Some(p) = page { if let Some(s) = self.settings.as_mut() { s.page = p; } }
        if let Some(s) = self.settings.as_mut() { s.show(); }
    }

    // ------------------------------------------------------------ updates

    pub fn check_updates(&mut self, manual: bool) {
        {
            let mut u = self.update.lock().unwrap();
            if matches!(*u, UpdateState::Checking | UpdateState::Downloading(..) | UpdateState::Installing) { return; }
            *u = UpdateState::Checking;
        }
        self.cfg.last_update_check = crate::state::now_unix();
        self.cfg.save();
        let st = self.update.clone();
        let main = self.main.0 as isize;
        std::thread::spawn(move || {
            let r = glance_update::check_latest(env!("CARGO_PKG_VERSION"));
            *st.lock().unwrap() = match r {
                Ok(Some(rel)) => UpdateState::Available(rel),
                Ok(None) => UpdateState::UpToDate,
                Err(e) => if manual { UpdateState::Error(e) } else { UpdateState::Idle },
            };
            unsafe { let _ = PostMessageW(Some(HWND(main as _)), WM_APP_UPDATE, WPARAM(0), LPARAM(0)); }
        });
    }

    pub fn install_update(&mut self) {
        let rel = match &*self.update.lock().unwrap() { UpdateState::Available(r) => r.clone(), _ => return };
        *self.update.lock().unwrap() = UpdateState::Downloading(0, None);
        let st = self.update.clone();
        let main = self.main.0 as isize;
        std::thread::spawn(move || {
            let post = || unsafe { let _ = PostMessageW(Some(HWND(main as _)), WM_APP_UPDATE, WPARAM(0), LPARAM(0)); };
            let mut last = Instant::now();
            let mut progress = |done: u64, total: Option<u64>| {
                if last.elapsed() > Duration::from_millis(200) {
                    last = Instant::now();
                    *st.lock().unwrap() = UpdateState::Downloading(done, total);
                    post();
                }
            };
            if crate::elevate::is_elevated() && rel.light_url.is_some() {
                let light = std::env::current_exe().map_err(|err| format!("Find executable: {err}"))
                    .and_then(|exe| {
                        let outcome = glance_update::try_light_update(&rel, &exe, &mut progress)?;
                        Ok((exe, outcome))
                    });
                match light {
                    Ok((exe, glance_update::LightOutcome::Updated { registry_error })) => {
                        if let Some(err) = registry_error {
                            crate::log(&format!("update: {err}"));
                        }
                        crate::log(&format!("update: light update to {}", rel.version));
                        // A detached task runs the new exe with --relaunch: it waits for this process to end, then
                        // starts Glance through its task (retrying), without any console window.
                        let args = format!("--relaunch {}", std::process::id());
                        match crate::elevate::run_detached(&exe, &args) {
                            Ok(_) => {
                                *st.lock().unwrap() = UpdateState::Installing;
                                post();
                                return;
                            }
                            Err(err) => {
                                crate::log(&format!("update: light update restart failed ({err}), using installer"));
                            }
                        }
                    }
                    Ok((_, glance_update::LightOutcome::Ineligible(reason))) => {
                        crate::log(&format!("update: light update skipped ({reason})"));
                    }
                    Err(err) => crate::log(&format!("update: light update failed ({err})")),
                }
            }
            // Installing makes the UI thread quit, so it is set only once the installer is running on its
            // own: setting it earlier ended the process while the installer task was still being created.
            let r = glance_update::download(&rel, &mut progress).and_then(|path| {
                crate::log(&format!("update: downloaded {}, starting installer", path.display()));
                if crate::elevate::is_elevated() {
                    // The setup runs straight from the task (no cmd window); its [Run] step starts Glance again.
                    crate::elevate::run_detached(&path, "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOCHECK")
                } else {
                    glance_update::launch_installer(&path)
                }
            });
            match r {
                Ok(()) => { crate::log("update: installer started"); *st.lock().unwrap() = UpdateState::Installing; post(); }
                Err(e) => { crate::log(&format!("update failed: {e}")); *st.lock().unwrap() = UpdateState::Error(e); post(); }
            }
        });
    }

    fn update_changed(&mut self) {
        let state = self.update.lock().unwrap().clone();
        if state == UpdateState::Installing {
            // The installer closes Glance (CloseApplications); quit ourselves so files are free.
            self.cfg.save();
            unsafe { PostQuitMessage(0); }
            return;
        }
        self.refresh(false);
    }

    // ------------------------------------------------------------ tray menu

    fn tray_menu(&mut self) {
        let update = match &*self.update.lock().unwrap() { UpdateState::Available(r) => Some(r.version.clone()), _ => None };
        let bar_on = self.cfg.bar_visible;
        let capture_key = self.cfg.capture_hotkey.text();
        let panel_key = self.cfg.panel_hotkey.text();
        let main = self.main;
        self.defer(move || unsafe {
            let m = CreatePopupMenu().unwrap_or_default();
            let add = |id: usize, text: &str, flags: MENU_ITEM_FLAGS| { let t = win::wide(text); let _ = AppendMenuW(m, flags, id, windows::core::PCWSTR(t.as_ptr())); };
            add(1, &format!("Open panel\t{panel_key}"), MF_STRING);
            add(2, "Compact bar", if bar_on { MF_STRING | MF_CHECKED } else { MF_STRING });
            add(3, &format!("Capture region\t{capture_key}"), MF_STRING);
            add(0, "", MF_SEPARATOR);
            add(4, "Settings", MF_STRING);
            if let Some(v) = &update { add(5, &format!("Update to {v}"), MF_STRING); }
            add(0, "", MF_SEPARATOR);
            add(9, "Exit Glance", MF_STRING);
            let _ = SetForegroundWindow(main);
            let (x, y) = win::cursor();
            let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, x, y, None, main, None);
            let _ = DestroyMenu(m);
            let _ = PostMessageW(Some(main), WM_NULL, WPARAM(0), LPARAM(0));
            with_app(|a| match cmd.0 {
                1 => a.show_panel(),
                2 => a.show_bar(!a.cfg.bar_visible),
                3 => a.start_capture(false),
                4 => a.open_settings(None),
                5 => { a.open_settings(Some(crate::settings::PAGE_ABOUT)); a.install_update(); }
                9 => PostQuitMessage(0),
                _ => {}
            });
        });
    }

    // ------------------------------------------------------------ messages

    fn paint(&mut self, hwnd: HWND) {
        let mut ps = PAINTSTRUCT::default();
        unsafe { BeginPaint(hwnd, &mut ps); }
        let view = self.view.clone();
        let toast = self.toast_data.clone();
        let tip_text = self.tip_text.clone();
        let is_tip = hwnd == self.tip.hwnd;
        let (panel_h, bar_h, toast_h) = (self.panel.hwnd, self.bar.hwnd, self.toast.hwnd);
        let opened = if hwnd == panel_h { self.open_started.take() } else { None };
        let surf: &mut Surface = if is_tip { &mut self.tip } else if let Some(s) = self.surface_mut(hwnd) { s } else { unsafe { let _ = EndPaint(hwnd, &ps); } return; };
        if surf.ensure_canvas() {
            let (hover, focus) = (surf.hover, surf.focused());
            let focus_id = focus;
            let mut hits = std::mem::take(&mut surf.hits);
            let c = surf.canvas.as_mut().unwrap();
            let bg = if is_tip { 0x20242C } else { gfx::BG };
            c.begin(bg);
            if hwnd == panel_h { views::draw_panel(c, &view, &mut hits, hover, focus); }
            else if hwnd == bar_h { views::draw_bar(c, &view, &mut hits, hover); }
            else if hwnd == toast_h { if let Some(t) = &toast { views::draw_toast(c, t, &mut hits, hover); } }
            else if is_tip { views::draw_tip(c, &tip_text); }
            let ok = c.end();
            if let Some(t) = opened { crate::log(&format!("panel shown in {} ms", t.elapsed().as_millis())); }
            surf.hits = hits;
            surf.keep_focus(focus_id);
            if !ok { surf.canvas = None; win::invalidate(hwnd); }
        }
        unsafe { let _ = EndPaint(hwnd, &ps); }
    }

    fn handle(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        if let Some(s) = self.settings.as_ref() {
            if s.owns(hwnd) { return crate::settings::handle(self, hwnd, msg, wp, lp); }
        }
        if hwnd == self.main { return self.handle_main(msg, wp, lp); }
        if hwnd == self.strip.hwnd {
            return match msg {
                WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
                // A new press starts a new click; the release of a double click is swallowed.
                WM_LBUTTONDOWN => { self.swallow_up = false; Some(LRESULT(0)) }
                WM_LBUTTONUP => { if !std::mem::take(&mut self.swallow_up) { self.click_toggle(); } Some(LRESULT(0)) }
                WM_LBUTTONDBLCLK => { self.swallow_up = true; self.double_click(crate::settings::PAGE_DEVICES); Some(LRESULT(0)) }
                WM_RBUTTONUP => { self.tray_menu(); Some(LRESULT(0)) }
                _ => None,
            };
        }
        match msg {
            WM_PAINT => { self.paint(hwnd); Some(LRESULT(0)) }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_SIZE => { if let Some(s) = self.surface_mut(hwnd) { s.resize_canvas(); } if hwnd == self.tip.hwnd { self.tip.resize_canvas(); } None }
            WM_DPICHANGED => {
                if hwnd == self.panel.hwnd { self.panel.canvas = None; self.layout_panel(false); }
                else if hwnd == self.bar.hwnd { self.bar.canvas = None; self.layout_bar(); }
                else if let Some(s) = self.surface_mut(hwnd) { s.canvas = None; }
                win::invalidate(hwnd);
                Some(LRESULT(0))
            }
            WM_MOUSEACTIVATE if hwnd == self.bar.hwnd || hwnd == self.toast.hwnd || hwnd == self.tip.hwnd => Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_WINDOWPOSCHANGING if hwnd == self.bar.hwnd && self.cfg.bar_visible && !self.fullscreen_hidden => {
                let pos = unsafe { &mut *(lp.0 as *mut WINDOWPOS) };
                if (pos.flags & SWP_NOZORDER).0 == 0 && pos.hwndInsertAfter != HWND_TOPMOST {
                    pos.hwndInsertAfter = HWND_TOPMOST;
                }
                Some(LRESULT(0))
            }
            WM_NCHITTEST if hwnd == self.tip.hwnd => Some(LRESULT(HTTRANSPARENT as isize)),
            WM_MOUSEMOVE => { self.mouse_move(hwnd, lp); Some(LRESULT(0)) }
            WM_MOUSELEAVE => {
                // Spurious leave (window moved or resized under a still cursor): keep hover and tooltip.
                let (cx, cy) = win::cursor();
                let r = win::window_rect(hwnd);
                if cx >= r.left && cx < r.right && cy >= r.top && cy < r.bottom {
                    if let Some(s) = self.surface_mut(hwnd) { s.tracking = false; }
                    win::track_leave(hwnd);
                    if let Some(s) = self.surface_mut(hwnd) { s.tracking = true; }
                    return Some(LRESULT(0));
                }
                if let Some(s) = self.surface_mut(hwnd) { s.tracking = false; s.hover = Id::None; }
                win::invalidate(hwnd);
                if self.tip_owner.0 == hwnd { self.hide_tip(); }
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN if hwnd == self.panel.hwnd && self.bar_double_click() => Some(LRESULT(0)),
            WM_LBUTTONDOWN => {
                let (x, y) = win::lparam_xy(lp);
                let wr = win::window_rect(hwnd);
                let is_bar = hwnd == self.bar.hwnd;
                if let Some(s) = self.surface_mut(hwnd) {
                    let id = s.id_at(x, y);
                    s.pressed = id;
                    s.moved = false;
                    // Bar: drag from anywhere. Panel: header, gaps and the value cells (buttons click).
                    if is_bar || matches!(id, Id::Drag | Id::Metric(_) | Id::Device(_)) {
                        s.drag = Some((win::cursor(), (wr.left, wr.top)));
                        unsafe { SetCapture(hwnd); }
                    }
                }
                self.hide_tip();
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (x, y) = win::lparam_xy(lp);
                let mut clicked = None;
                let mut dragged = false;
                if let Some(s) = self.surface_mut(hwnd) {
                    if s.drag.take().is_some() { unsafe { let _ = ReleaseCapture(); } dragged = s.moved; }
                    let id = s.id_at(x, y);
                    if !dragged && id == s.pressed && id != Id::None && id != Id::Drag { clicked = Some(id); }
                    s.pressed = Id::None;
                }
                if dragged && (hwnd == self.bar.hwnd || hwnd == self.panel.hwnd) { self.drop_window(hwnd); }
                if let Some(id) = clicked { self.click(hwnd, id); }
                Some(LRESULT(0))
            }
            WM_RBUTTONUP if hwnd == self.bar.hwnd => { self.tray_menu(); Some(LRESULT(0)) }
            WM_LBUTTONDBLCLK if hwnd == self.bar.hwnd => {
                let (x, y) = win::lparam_xy(lp);
                let id = self.bar.id_at(x, y);
                let page = match id {
                    Id::Device(_) => crate::settings::PAGE_DEVICES,
                    Id::Metric(_) => crate::settings::PAGE_PANEL,
                    _ => crate::settings::PAGE_GENERAL,
                };
                self.double_click(page);
                Some(LRESULT(0))
            }
            WM_KEYDOWN if hwnd == self.panel.hwnd => {
                let vk = VIRTUAL_KEY(wp.0 as u16);
                match vk {
                    VK_ESCAPE => self.hide_panel(),
                    VK_TAB | VK_RIGHT | VK_LEFT | VK_DOWN | VK_UP => {
                        let back = vk == VK_LEFT || vk == VK_UP || (vk == VK_TAB && unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0);
                        self.panel.move_focus(back);
                        let f = self.panel.focused();
                        self.schedule_tip(hwnd, f, true);
                        win::invalidate(hwnd);
                    }
                    VK_RETURN | VK_SPACE => { let f = self.panel.focused(); if f != Id::None { self.click(hwnd, f); } }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_ACTIVATE if hwnd == self.panel.hwnd => {
                if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE && !self.cfg.pinned {
                    let next = HWND(lp.0 as _);
                    let to_settings = self.settings.as_ref().map(|s| s.owns(next)).unwrap_or(false);
                    if !to_settings { self.hide_panel(); }
                }
                None
            }
            WM_CAPTURECHANGED | WM_CANCELMODE => {
                let moved = self.surface_mut(hwnd).map(|s| { let was = s.drag.take().is_some() && s.moved; s.pressed = Id::None; was }).unwrap_or(false);
                if moved && (hwnd == self.bar.hwnd || hwnd == self.panel.hwnd) { self.drop_window(hwnd); }
                None
            }
            WM_CLOSE => { if hwnd == self.panel.hwnd { self.hide_panel(); } Some(LRESULT(0)) }
            _ => None,
        }
    }

    fn mouse_move(&mut self, hwnd: HWND, lp: LPARAM) {
        let (x, y) = win::lparam_xy(lp);
        // Windows re-sends WM_MOUSEMOVE when a window moves or resizes under a still cursor (values
        // updating every second). Those must not change the hover or close the tooltip.
        let screen = win::cursor();
        let dragging = self.surface(hwnd).map(|s| s.drag.is_some()).unwrap_or(false);
        if !dragging && self.last_move == (hwnd, screen) { return; }
        self.last_move = (hwnd, screen);
        let mut new_hover = Id::None;
        let mut moved_to = None;
        if let Some(s) = self.surface_mut(hwnd) {
            if !s.tracking { win::track_leave(hwnd); s.tracking = true; }
            if let Some((start, origin)) = s.drag {
                let (cx, cy) = win::cursor();
                let (dx, dy) = (cx - start.0, cy - start.1);
                if dx.abs() + dy.abs() > 3 || s.moved {
                    s.moved = true;
                    moved_to = Some((origin.0 + dx, origin.1 + dy));
                }
            }
            new_hover = s.id_at(x, y);
            if new_hover != s.hover { s.hover = new_hover; win::invalidate(hwnd); }
        }
        if let Some((nx, ny)) = moved_to {
            // Stay above the taskbar (also topmost) while dragged over it.
            unsafe { let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), nx, ny, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE); }
            self.hide_tip();
            return;
        }
        self.schedule_tip(hwnd, new_hover, false);
    }

    fn handle_main(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_APP_DATA => { self.evaluate_alerts(); self.refresh(false); Some(LRESULT(0)) }
            WM_APP_SHOW => { self.show_panel(); Some(LRESULT(0)) }
            WM_APP_CAPTURE_DONE => { self.capture_done(); Some(LRESULT(0)) }
            WM_APP_UPDATE => { self.update_changed(); Some(LRESULT(0)) }
            WM_TRAY => {
                let ev = (lp.0 & 0xFFFF) as u32;
                let uid = ((lp.0 >> 16) & 0xFFFF) as u32;
                match ev {
                    // Version 4 icons send NIN_SELECT for a left click (raw button messages too: ignored).
                    NIN_KEYSELECT_ => {
                        if uid == crate::tray::CAPTURE_UID { self.start_capture(false); }
                        else { self.toggle_panel(); }
                    }
                    NIN_SELECT_ => {
                        if uid == crate::tray::CAPTURE_UID {
                            self.start_capture(false);
                        } else if self.last_dbl.elapsed() > Duration::from_millis(unsafe { GetDoubleClickTime() } as u64) {
                            self.click_toggle();
                        }
                    }
                    WM_LBUTTONDBLCLK => {
                        if uid != crate::tray::CAPTURE_UID {
                            // HIWORD = icon id: a device icon opens the Devices page.
                            self.double_click(if uid >= crate::tray::DEVICE_UID { crate::settings::PAGE_DEVICES } else { crate::settings::PAGE_GENERAL });
                            self.last_dbl = Instant::now();
                        }
                    }
                    WM_CONTEXTMENU => self.tray_menu(),
                    _ => {}
                }
                Some(LRESULT(0))
            }
            crate::keyhook::WM_APP_PRTSC => { self.start_capture(false); Some(LRESULT(0)) }
            WM_HOTKEY => {
                match wp.0 as i32 {
                    HK_PANEL => self.toggle_panel_hotkey(),
                    HK_CAPTURE => self.start_capture(false),
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_TIMER => {
                match wp.0 {
                    T_FULLSCREEN => { self.check_fullscreen(); self.keep_on_top(); }
                    T_TIP => self.show_tip(),
                    T_CLICK => { win::kill_timer(self.main, T_CLICK); if std::mem::take(&mut self.pending_show) { self.show_panel(); } }
                    T_TOAST => self.close_toast(),
                    T_MOUSE_SCAN => { win::kill_timer(self.main, T_MOUSE_SCAN); self.mice.rescan(); }
                    T_FLASH => { win::kill_timer(self.main, T_FLASH); self.flash = None; self.refresh(false); }
                    T_UPDATE_CHECK => {
                        win::set_timer(self.main, T_UPDATE_CHECK, 3_600_000);
                        if self.cfg.auto_update_check && crate::state::now_unix().saturating_sub(self.cfg.last_update_check) > 86_400 { self.check_updates(false); }
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_POWERBROADCAST => {
                const PBT_APMRESUMEAUTOMATIC: usize = 0x12;
                if wp.0 == PBT_APMRESUMEAUTOMATIC { self.shared.refresh_battery(); }
                Some(LRESULT(1))
            }
            WM_DEVICECHANGE => { self.shared.refresh_battery(); win::set_timer(self.main, T_MOUSE_SCAN, 1500); Some(LRESULT(1)) }
            crate::mouse::WM_APP_MOUSE => { self.mouse_changed(); Some(LRESULT(0)) }
            crate::mouse::WM_APP_FOREGROUND => {
                let exe = crate::mouse::foreground_exe();
                if !exe.is_empty() && exe != "glance.exe" && exe != self.mice.last_app {
                    // Shell windows are not apps a profile would follow.
                    const SHELL: [&str; 6] = ["explorer.exe", "searchhost.exe", "startmenuexperiencehost.exe", "shellexperiencehost.exe", "applicationframehost.exe", "lockapp.exe"];
                    if !SHELL.contains(&exe.as_str()) { self.mice.recent.retain(|e| *e != exe); self.mice.recent.insert(0, exe.clone()); self.mice.recent.truncate(6); }
                    self.mice.last_app = exe;
                }
                // Also when only Glance's own window came or left the front: Settings rules only while
                // it is the active window.
                self.apply_mouse(None);
                Some(LRESULT(0))
            }
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
                if win::is_visible(self.bar.hwnd) { self.layout_bar(); }
                self.strip.update();
                self.tray.readd();
                self.refresh(false);
                None
            }
            WM_ENDSESSION => { self.cfg.save(); None }
            m if m == self.wm_taskbar_created => { self.tray.readd(); self.strip.update(); self.refresh(false); Some(LRESULT(0)) }
            _ => None,
        }
    }

    /// New mouse state from the worker: adopt first-seen mice, resend profiles, redraw Settings.
    fn mouse_changed(&mut self) {
        if crate::mouse::take_imports(&self.mice.state, &mut self.cfg) { self.cfg.save(); }
        self.apply_mouse(None);
        if let Some(s) = self.settings.as_mut() {
            if s.message.as_ref().map(|m| m.0 == "Scanning…").unwrap_or(false) { s.message = None; }
            if s.page == crate::settings::PAGE_MOUSE { win::invalidate(s.surface.hwnd); }
        }
    }

    /// Sends each mouse the profile it should use now and arms that profile's button macros.
    /// `stored` = key of a mouse whose profile was just edited (written to the mouse).
    pub fn apply_mouse(&mut self, stored: Option<&str>) {
        // The profile tab open in Settings › Mouse is the one in use while Settings is shown.
        self.mice.editing = self.settings.as_ref()
            .filter(|s| s.page == crate::settings::PAGE_MOUSE && win::is_visible(s.surface.hwnd) && unsafe { GetForegroundWindow() } == s.surface.hwnd)
            .and_then(|s| self.cfg.mice.get(s.mouse_sel).map(|m| (m.key.clone(), s.mouse_tab)));
        self.mice.sync(&self.cfg, stored);
        self.profile_notice();
        let p = self.mice.bindings(&self.cfg);
        let pick = |b: crate::config::MButton| p.as_ref().map(|p| p.bind(b).clone()).filter(|x| !x.keys.trim().is_empty());
        use crate::config::MButton::*;
        // A DPI-button key the mouse sends by itself needs no macro.
        let dpi = pick(Dpi).filter(|b| crate::mouse::dpi_direct(b).is_none());
        // On a Logitech G mouse a single key or shortcut lives in the mouse: no software binding.
        let onboard = self.mice.bindings_family(&self.cfg) == Some(glance_mouse::Family::Logitech);
        let soft = |b: crate::config::MButton| pick(b).filter(|x| !(onboard && crate::mouse::dpi_direct(x).is_some()));
        crate::macros::set(self.main, [(Middle, soft(Middle)), (Back, soft(Back)), (Forward, soft(Forward)), (Dpi, dpi)]);
    }

    /// A short notice near the bar when a mouse switches profile because another app came to the
    /// front (not while its profiles are being edited in Settings, nor for the first profile seen).
    fn profile_notice(&mut self) {
        // A screenshot borrows profile 1 for a moment: nothing to tell.
        if self.mice.capture.load(std::sync::atomic::Ordering::Relaxed) { return; }
        if self.mice.editing.is_some() { self.profile_shown.clear(); return; }
        let mut changed = None;
        for l in self.mice.snapshot().mice {
            let key = l.mouse.key.clone();
            if self.cfg.mouse(&key).is_none() || !self.cfg.controls(&key) { continue; }
            let want = self.mice.wanted(&self.cfg, &key);
            if let Some(old) = self.profile_shown.insert(key, want) { if old != want { changed = Some((l.mouse.name.clone(), want)); } }
        }
        let Some((name, p)) = changed else { return };
        let app = if p == 0 { "Default".to_string() } else { self.mice.last_app.trim_end_matches(".exe").to_string() };
        let t = Toast { kind: ToastKind::Profile, title: format!("Profile {}", p + 1), line: crate::config::short(&format!("{name} · {app}"), 40) };
        // A low-battery notice stays; this one waits behind it. Anything else gives way, even over a game.
        if matches!(self.toast_data.as_ref().map(|t| &t.kind), Some(ToastKind::LowBattery { .. })) {
            self.pending_toasts.retain(|(q, _)| !matches!(q.kind, ToastKind::Profile));
            self.pending_toasts.push((t, Instant::now()));
        } else {
            self.show_toast(t);
        }
    }

    fn toggle_panel_hotkey(&mut self) {
        if win::is_visible(self.panel.hwnd) {
            // Visible but behind another window: bring it forward instead of hiding.
            if unsafe { GetForegroundWindow() } != self.panel.hwnd { unsafe { let _ = SetForegroundWindow(self.panel.hwnd); } } else { self.hide_panel(); }
        } else {
            self.show_panel();
        }
    }
}

// NIN_SELECT = WM_USER + 0, NIN_KEYSELECT = NIN_SELECT | 1 (shellapi.h)
const NIN_SELECT_: u32 = WM_USER;
const NIN_KEYSELECT_: u32 = WM_USER + 1;
