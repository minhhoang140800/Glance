//! Layout and drawing of the panel, the compact bar, the toast and the tooltip.
use crate::config::{Config, MetricKind};
use crate::gfx::*;
use crate::state::{DeviceView, Snapshot};
use crate::ui::{Hit, Id};
use glance_sensors::TempSource;
use windows::Win32::UI::WindowsAndMessaging::HICON;

#[derive(Clone, Debug)]
pub struct MetricItem {
    pub icon: Icon,
    /// Bar text ("34%", "14/16", "61°C").
    pub value: String,
    pub tip: String,
    pub muted: bool,
    /// Panel: big number, small unit after it, label under it.
    pub num: String,
    pub unit: String,
    pub label: &'static str,
    /// 0..1 for the level meter (None: no meter).
    pub level: Option<f32>,
    /// 0 normal, 1 warning (amber), 2 alert (red).
    pub alert: u8,
}

impl MetricItem {
    fn empty(icon: Icon, label: &'static str, tip: String) -> Self {
        MetricItem { icon, value: "—".into(), tip, muted: true, num: "—".into(), unit: String::new(), label, level: None, alert: 0 }
    }
    pub fn color(&self) -> u32 { if self.muted { MUTED } else { alert_color(self.alert, TEXT) } }
}

/// Number colour: normal, amber warning, red alert.
pub fn alert_color(alert: u8, normal: u32) -> u32 { match alert { 0 => normal, 1 => ORANGE, _ => RED } }

/// CPU / RAM: warning above 90%, red at 100%.
/// Judged on the shown (rounded) value, so colour and number change together.
fn load_alert(pct: f32) -> u8 { let p = pct.round(); if p >= 100.0 { 2 } else if p > 90.0 { 1 } else { 0 } }
/// Temperatures: warning from 80 °C.
fn temp_alert(t: f32) -> u8 { if t.round() >= 80.0 { 1 } else { 0 } }
#[derive(Clone, Debug)]
pub struct DeviceItem { pub icon: Icon, pub name: String, pub value: String, pub level: Option<f32>, pub charging: bool, pub low: bool, pub alert: u8, pub stale: bool, pub tip: String }
#[derive(Clone, Debug)]
pub struct ActionItem { pub icon: Icon, pub hicon: Option<HICON>, pub tip: String, pub active: bool, pub flash: bool, pub image: Option<String> }

#[derive(Clone, Debug, Default)]
pub struct View {
    pub metrics: Vec<MetricItem>,
    pub bar_metrics: Vec<MetricItem>,
    pub devices: Vec<DeviceItem>,
    pub bar_devices: Vec<DeviceItem>,
    /// Index into `devices` for each bar device (so a click opens the same tooltip data).
    pub device_note: Option<String>,
    pub actions: Vec<ActionItem>,
    pub pinned: bool,
    pub panel_visible: bool,
    pub update_dot: bool,
}

fn temp_item(icon: Icon, label: &'static str, v: Option<f32>, src: Option<TempSource>, what: &str) -> MetricItem {
    match v {
        Some(t) => MetricItem {
            icon, value: format!("{:.0}°C", t), tip: format!("{what}\n{:.0} °C", t), muted: false,
            num: format!("{:.0}", t), unit: "°C".into(), label, level: Some((t / 100.0).clamp(0.0, 1.0)), alert: temp_alert(t),
        },
        None => {
            let why = match src {
                Some(TempSource::NeedsDriver) => "PawnIO driver missing",
                Some(TempSource::NeedsAdmin) => "Needs administrator",
                Some(TempSource::Unsupported) => "Not available",
                _ => "Reading…",
            };
            MetricItem::empty(icon, label, format!("{what}\n{why}"))
        }
    }
}

pub fn gb(bytes: u64) -> f64 { bytes as f64 / (1024.0 * 1024.0 * 1024.0) }

pub fn metric_item(kind: MetricKind, s: &Snapshot) -> MetricItem {
    match kind {
        MetricKind::Cpu => match s.cpu {
            Some(v) => MetricItem {
                icon: Icon::Cpu, value: format!("{:.0}%", v), tip: format!("CPU usage\n{:.0}%", v), muted: false,
                num: format!("{:.0}", v), unit: "%".into(), label: "CPU", level: Some((v / 100.0).clamp(0.0, 1.0)), alert: load_alert(v),
            },
            None => MetricItem::empty(Icon::Cpu, "CPU", "CPU usage\nReading…".into()),
        },
        MetricKind::Ram => match s.ram {
            Some(m) => {
                let total = if m.installed_bytes > 0 { m.installed_bytes } else { m.total_bytes };
                let used = gb(m.used_bytes);
                let t = gb(total).round();
                let used_s = if t >= 10.0 { format!("{:.0}", used) } else { format!("{:.1}", used) };
                let pct = if m.total_bytes > 0 { m.used_bytes as f32 * 100.0 / m.total_bytes as f32 } else { 0.0 };
                MetricItem {
                    icon: Icon::Ram,
                    value: format!("{used_s}/{t:.0}"),
                    tip: format!("Memory\n{:.1} / {t:.0} GB · {pct:.0}%", used),
                    muted: false,
                    num: used_s,
                    unit: format!("/{t:.0}"),
                    label: "RAM",
                    level: Some((pct / 100.0).clamp(0.0, 1.0)),
                    alert: load_alert(pct),
                }
            }
            None => MetricItem::empty(Icon::Ram, "RAM", "Memory\nReading…".into()),
        },
        MetricKind::CpuTemp => temp_item(Icon::Thermo, "CPU", s.cpu_temp, s.cpu_temp_src, "CPU temperature"),
        MetricKind::GpuTemp => temp_item(Icon::Gpu, "GPU", s.gpu_temp, s.gpu_temp_src, "GPU temperature"),
    }
}

pub fn clock(unix: u64) -> String {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ft_val = (unix + 11_644_473_600) * 10_000_000;
    let ft = FILETIME { dwLowDateTime: ft_val as u32, dwHighDateTime: (ft_val >> 32) as u32 };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc).is_err() || SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err() { return String::new(); }
    }
    let today = crate::state::now_unix() / 86400 == unix / 86400;
    if today { format!("{:02}:{:02}", local.wHour, local.wMinute) } else { format!("{}/{} {:02}:{:02}", local.wDay, local.wMonth, local.wHour, local.wMinute) }
}

/// Battery colour step: 1 (amber) below the device's "Alert below" threshold, 2 (red) below 5%.
pub fn battery_alert(percent: Option<u8>, level_text: Option<&str>, threshold: u8, charging: bool) -> u8 {
    if charging { return 0; }
    match (percent, level_text) {
        (Some(p), _) if p < 5 => 2,
        (Some(p), _) if threshold > 0 && p < threshold => 1,
        (Some(_), _) => 0,
        (None, Some(t)) if t.eq_ignore_ascii_case("critical") => 2,
        (None, Some(t)) if t.eq_ignore_ascii_case("low") => 1,
        _ => 0,
    }
}

pub fn device_item(d: &DeviceView, threshold: u8) -> DeviceItem {
    let value = match (d.percent, &d.level_text) {
        (Some(p), _) => format!("{p}%"),
        (None, Some(t)) => t.clone(),
        _ => "—".into(),
    };
    let alert = battery_alert(d.percent, d.level_text.as_deref(), threshold, d.charging);
    let low = alert > 0;
    let mut tip = d.name.clone();
    if !d.via.is_empty() { tip += &format!(" · {}", d.via); }
    tip += "\n";
    tip += &value;
    if d.full { tip += " · Full"; } else if d.charging { tip += " · Charging"; }
    if !d.detail.is_empty() { tip += &format!(" · {}", d.detail); }
    if d.stale {
        let state = if d.asleep { "asleep" } else if !d.connected { "not connected" } else { "not answering" };
        if d.percent.is_some() || d.level_text.is_some() { tip += &format!("\nLast read {} · {state}", clock(d.read_at)); } else { tip += &format!("\n{state}"); }
    }
    let name = if d.name.is_empty() { d.key.clone() } else { d.name.clone() };
    DeviceItem { icon: Icon::for_kind(&d.kind), name, value, level: d.percent.map(|p| p as f32 / 100.0), charging: d.charging && !d.stale, low, alert, stale: d.stale, tip }
}

/// Devices in config order first, then new ones (when "show new devices" is on).
pub fn ordered_devices<'a>(cfg: &Config, snap: &'a Snapshot) -> Vec<(&'a DeviceView, bool, bool, u8)> {
    let mut out = Vec::new();
    for c in &cfg.devices {
        if let Some(d) = snap.devices.iter().find(|d| d.key == c.key) { out.push((d, c.panel, c.bar, c.threshold)); }
    }
    for d in &snap.devices {
        if !cfg.devices.iter().any(|c| c.key == d.key) && cfg.show_new_devices { out.push((d, true, false, 20)); }
    }
    out
}

/// The icon shown for a device: the user's choice, else its kind.
pub fn device_icon(cfg: &Config, key: &str, kind: &str) -> Icon {
    Icon::for_kind(cfg.device(key).and_then(|c| c.icon.as_deref()).unwrap_or(kind))
}

// ---------------------------------------------------------------- panel

pub const PANEL_W: f32 = 404.0;
const PAD: f32 = 16.0;
const HEADER_H: f32 = 44.0;
const METRICS_H: f32 = 66.0;
const DEV_ROW: f32 = 34.0;
/// Width of the battery level meter under a device's percentage.
const DEV_METER_W: f32 = 36.0;
const SECTION: f32 = 8.0;
const BTN_W: f32 = 44.0;
const BTN_H: f32 = 40.0;
/// Action slots per row; fewer actions keep the same spacing, left aligned.
const SLOTS: usize = 7;

fn action_rows(n: usize) -> usize { n.div_ceil(SLOTS) }
fn device_rows(v: &View) -> usize { if v.devices.is_empty() { 1 } else { v.devices.len().min(6) } }

pub fn panel_size(v: &View) -> (f32, f32) {
    let mut h = HEADER_H;
    if !v.metrics.is_empty() { h += METRICS_H + 1.0; }
    h += SECTION * 2.0 + device_rows(v) as f32 * DEV_ROW;
    let rows = action_rows(v.actions.len());
    if rows > 0 { h += 1.0 + SECTION + rows as f32 * BTN_H; }
    h += 12.0;
    (PANEL_W, h)
}

fn focus_ring(c: &Canvas, r: R, radius: f32) { c.stroke(r.inset(-2.0), radius + 2.0, MINT, 1.5); }

/// 3 px level meter: neutral grey, amber or red with the alert.
fn meter(c: &Canvas, r: R, level: f32, alert: u8) {
    c.fill(r, r.h / 2.0, TRACK);
    let w = (r.w * level.clamp(0.0, 1.0)).max(if level > 0.0 { r.h } else { 0.0 });
    if w > 0.0 { c.fill(R::new(r.x, r.y, w, r.h), r.h / 2.0, alert_color(alert, METER)); }
}

pub fn draw_panel(c: &mut Canvas, v: &View, hits: &mut Vec<Hit>, hover: Id, focus: Id) {
    let (w, total_h) = panel_size(v);
    hits.clear();
    // The whole panel background drags it; controls pushed later sit on top.
    hits.push(Hit { id: Id::Drag, r: R::new(0.0, 0.0, w, total_h), tip: String::new(), focusable: false });
    // Header
    c.logo(PAD + 9.0, HEADER_H / 2.0 + 1.0, 22.0);
    c.text("Glance", R::new(PAD + 28.0, 0.0, 120.0, HEADER_H + 2.0), Font::Title, TEXT, Align::Left);
    let collapse_btn = if v.panel_visible {
        (Id::Collapse, Icon::Collapse, "Compact bar")
    } else {
        (Id::Close, Icon::Close, "Close")
    };
    let btns = [
        (Id::Gear, Icon::Gear, "Settings"),
        collapse_btn,
        (Id::Pin, if v.pinned { Icon::PinFilled } else { Icon::Pin }, if v.pinned { "Unpin (close when clicking away)" } else { "Pin on top" }),
    ];
    let mut x = w - PAD - 28.0;
    for (id, icon, tip) in btns {
        let r = R::new(x - 2.0, (HEADER_H - 32.0) / 2.0 + 1.0, 32.0, 32.0);
        if hover == id || focus == id { c.fill(r, 8.0, CARD_HOVER); }
        let col = if id == Id::Pin && v.pinned { MINT } else { MUTED };
        c.icon(icon, r.cx(), r.cy(), 18.0, col);
        if id == Id::Gear && v.update_dot { c.circle(r.right() - 7.0, r.y + 7.0, 3.5, MINT, 0.0, true); }
        if focus == id { focus_ring(c, r, 8.0); }
        hits.push(Hit { id, r, tip: tip.into(), focusable: true });
        x -= 36.0;
    }
    let mut y = HEADER_H;
    let inner = w - 2.0 * PAD;
    // Metrics: number + unit, label, level meter; faint separators between columns.
    if !v.metrics.is_empty() {
        let n = v.metrics.len();
        let cw = inner / n as f32;
        for (i, m) in v.metrics.iter().enumerate() {
            let cell = R::new(PAD + cw * i as f32, y, cw, METRICS_H);
            let id = Id::Metric(i as u8);
            let (x0, x1) = (cell.x + if i == 0 { 0.0 } else { 12.0 }, cell.right() - if i + 1 == n { 0.0 } else { 12.0 });
            if hover == id || focus == id { c.fill(R::new(x0 - 6.0, cell.y + 2.0, x1 - x0 + 12.0, cell.h - 8.0), 8.0, CARD_HOVER); }
            let col = m.color();
            let nw = c.measure(&m.num, Font::Big);
            c.text(&m.num, R::new(x0, cell.y + 4.0, nw + 2.0, 28.0), Font::Big, col, Align::Left);
            if !m.unit.is_empty() {
                c.text(&m.unit, R::new(x0 + nw + 1.0, cell.y + 8.0, (x1 - x0 - nw).max(0.0), 24.0), Font::Label, MUTED, Align::Left);
            }
            c.text(m.label, R::new(x0, cell.y + 32.0, x1 - x0, 16.0), Font::Small, MUTED, Align::Left);
            if let Some(l) = m.level { meter(c, R::new(x0, cell.y + 52.0, x1 - x0, 3.0), l, m.alert); }
            if i > 0 { c.line(cell.x, cell.y + 6.0, cell.x, cell.y + 56.0, SEP, 1.0); }
            if focus == id { focus_ring(c, R::new(x0 - 6.0, cell.y + 2.0, x1 - x0 + 12.0, cell.h - 8.0), 8.0); }
            hits.push(Hit { id, r: cell, tip: m.tip.clone(), focusable: true });
        }
        y += METRICS_H;
        c.line(PAD, y + 0.5, w - PAD, y + 0.5, LINE, 1.0);
        y += 1.0;
    }
    // Devices: one row each (icon, name, percent).
    y += SECTION;
    if v.devices.is_empty() {
        let note = v.device_note.clone().unwrap_or_else(|| "No wireless devices found".into());
        let row = R::new(PAD, y, inner, DEV_ROW);
        c.icon(Icon::Battery, row.x + 9.0, row.cy(), 18.0, MUTED);
        c.text(&note, R::new(row.x + 30.0, row.y, row.w - 30.0, row.h), Font::Label, MUTED, Align::Left);
        hits.push(Hit { id: Id::Device(255), r: row, tip: String::new(), focusable: false });
    } else {
        for (i, d) in v.devices.iter().take(6).enumerate() {
            let row = R::new(PAD, y + i as f32 * DEV_ROW, inner, DEV_ROW);
            let id = Id::Device(i as u8);
            if hover == id || focus == id { c.fill(R::new(row.x - 6.0, row.y + 1.0, row.w + 12.0, row.h - 2.0), 8.0, CARD_HOVER); }
            let col = alert_color(d.alert, MUTED);
            c.icon(d.icon, row.x + 9.0, row.cy(), 18.0, col);
            // Percentage over a 3 px level meter (grey; amber below the alert threshold, red below 5%).
            let vw = c.measure(&d.value, Font::Label);
            let mw = vw.max(DEV_METER_W);
            let bolt = if d.charging { 14.0 } else { 0.0 };
            c.text(&d.name, R::new(row.x + 30.0, row.y, row.w - 30.0 - mw - bolt - 12.0, row.h), Font::Label, if d.stale { MUTED } else { TEXT }, Align::Left);
            c.text(&d.value, R::new(row.right() - vw - 2.0, row.y - 3.0, vw + 2.0, row.h), Font::Label, col, Align::Right);
            if let Some(l) = d.level { meter(c, R::new(row.right() - mw, row.cy() + 8.0, mw, 3.0), l, d.alert); }
            if d.charging { c.icon(Icon::Bolt, row.right() - mw - 9.0, row.cy(), 12.0, MINT); }
            if focus == id { focus_ring(c, R::new(row.x - 6.0, row.y + 1.0, row.w + 12.0, row.h - 2.0), 8.0); }
            hits.push(Hit { id, r: row, tip: d.tip.clone(), focusable: true });
        }
    }
    y += device_rows(v) as f32 * DEV_ROW + SECTION;
    // Actions: icons without tiles, evenly spaced slots; the tile shows on hover.
    if v.actions.is_empty() { return; }
    c.line(PAD, y + 0.5, w - PAD, y + 0.5, LINE, 1.0);
    y += 1.0 + SECTION;
    let slot = inner / SLOTS as f32;
    for (i, a) in v.actions.iter().enumerate() {
        let (row, col) = (i / SLOTS, i % SLOTS);
        let cx = PAD + slot * (col as f32 + 0.5);
        let r = R::new(cx - BTN_W / 2.0, y + row as f32 * BTN_H, BTN_W, BTN_H);
        let id = Id::Action(i as u8);
        let hot = hover == id || focus == id;
        if hot { c.fill(r, 8.0, CARD_HOVER); }
        if a.flash {
            c.icon(Icon::Check, r.cx(), r.cy(), 20.0, MINT);
        } else if let Some(img) = &a.image {
            if !c.draw_image_file(img, r.inset(10.0)) { c.icon(Icon::Image, r.cx(), r.cy(), 20.0, TEXT); }
        } else if let Some(h) = a.hicon {
            c.draw_hicon(h, R::new(r.cx() - 11.0, r.cy() - 11.0, 22.0, 22.0));
        } else {
            c.icon(a.icon, r.cx(), r.cy(), 20.0, if a.active { MINT } else { TEXT });
        }
        if focus == id { focus_ring(c, r, 8.0); }
        hits.push(Hit { id, r, tip: a.tip.clone(), focusable: true });
    }
}

// ---------------------------------------------------------------- bar

pub const BAR_H: f32 = 36.0;

/// (icon, text, text colour, charging, tip, id, level, alert)
type BarItem = (Icon, String, u32, bool, String, Id, Option<f32>, u8);

fn bar_items(v: &View) -> Vec<BarItem> {
    let mut items = Vec::new();
    for (i, m) in v.bar_metrics.iter().enumerate() {
        items.push((m.icon, m.value.clone(), m.color(), false, m.tip.clone(), Id::Metric(i as u8), m.level, m.alert));
    }
    for (i, d) in v.bar_devices.iter().enumerate() {
        let col = if d.alert > 0 { alert_color(d.alert, TEXT) } else if d.stale { MUTED } else { TEXT };
        items.push((d.icon, d.value.clone(), col, d.charging, d.tip.clone(), Id::Device(i as u8), d.level, d.alert));
    }
    items
}

pub fn bar_width(v: &View) -> f32 {
    let mut w = 12.0 + 20.0 + 12.0;
    for it in bar_items(v) { w += 1.0 + 12.0 + 18.0 + 6.0 + measure(&it.1, Font::ValueSmall) + if it.3 { 11.0 } else { 0.0 } + 12.0; }
    w
}

pub fn draw_bar(c: &mut Canvas, v: &View, hits: &mut Vec<Hit>, hover: Id) {
    hits.clear();
    let w = bar_width(v);
    hits.push(Hit { id: Id::Drag, r: R::new(0.0, 0.0, w, BAR_H), tip: String::new(), focusable: false });
    // The logo opens the panel (no separate expand arrow).
    let logo = R::new(4.0, 3.0, 36.0, BAR_H - 6.0);
    if hover == Id::Expand { c.fill(logo, 8.0, CARD_HOVER); }
    c.logo(12.0 + 10.0, BAR_H / 2.0, 19.0);
    hits.push(Hit { id: Id::Expand, r: logo, tip: "Open panel".into(), focusable: false });
    let mut x = 12.0 + 20.0 + 12.0;
    for (icon, val, col, ch, tip, id, level, alert) in bar_items(v) {
        c.line(x, 10.0, x, BAR_H - 10.0, SEP, 1.0);
        x += 1.0 + 12.0;
        let tw = c.measure(&val, Font::ValueSmall);
        let cell_w = 18.0 + 6.0 + tw + if ch { 11.0 } else { 0.0 };
        c.icon(icon, x + 9.0, BAR_H / 2.0, 17.0, if alert > 0 { col } else { MUTED });
        // Text a little above centre, the 2 px meter under it (same width as the text).
        c.text(&val, R::new(x + 24.0, -2.0, tw + 2.0, BAR_H), Font::ValueSmall, col, Align::Left);
        if let Some(l) = level { meter(c, R::new(x + 24.0, BAR_H / 2.0 + 9.0, tw, 2.0), l, alert); }
        if ch { c.icon(Icon::Bolt, x + 24.0 + tw + 6.0, BAR_H / 2.0 - 2.0, 12.0, MINT); }
        hits.push(Hit { id, r: R::new(x - 6.0, 0.0, cell_w + 12.0, BAR_H), tip, focusable: false });
        x += cell_w + 12.0;
    }
}

// ---------------------------------------------------------------- toast

pub const TOAST_W: f32 = 330.0;
pub const TOAST_H: f32 = 68.0;

#[derive(Clone, Debug)]
pub enum ToastKind { LowBattery { device_icon: Icon }, Info, Warning, /** A mouse switched profile. */ Profile }

#[derive(Clone, Debug)]
pub struct Toast { pub kind: ToastKind, pub title: String, pub line: String }

pub fn draw_toast(c: &mut Canvas, t: &Toast, hits: &mut Vec<Hit>, hover: Id) {
    hits.clear();
    hits.push(Hit { id: Id::Body, r: R::new(0.0, 0.0, TOAST_W, TOAST_H), tip: String::new(), focusable: false });
    let cy = TOAST_H / 2.0;
    match &t.kind {
        ToastKind::LowBattery { .. } => {
            c.stroke(R::new(18.0, cy - 9.0, 30.0, 18.0), 3.0, ORANGE, 2.0);
            c.fill(R::new(48.0, cy - 4.0, 3.0, 8.0), 1.0, ORANGE);
            c.fill(R::new(22.0, cy - 5.0, 6.0, 10.0), 1.5, ORANGE);
        }
        ToastKind::Info => c.icon(Icon::Check, 34.0, cy, 26.0, MINT),
        ToastKind::Warning => c.icon(Icon::Close, 34.0, cy, 22.0, ORANGE),
        ToastKind::Profile => c.icon(Icon::Mouse, 34.0, cy, 26.0, MINT),
    }
    c.line(66.0, 14.0, 66.0, TOAST_H - 14.0, LINE, 1.0);
    c.text(&t.title, R::new(80.0, 10.0, TOAST_W - 130.0, 24.0), Font::Title, TEXT, Align::Left);
    let mut lx = 80.0;
    if let ToastKind::LowBattery { device_icon } = &t.kind {
        c.icon(*device_icon, lx + 9.0, 46.0, 18.0, TEXT);
        lx += 25.0;
    }
    c.text(&t.line, R::new(lx, 34.0, TOAST_W - lx - 16.0, 24.0), Font::Label, TEXT, Align::Left);
    let r = R::new(TOAST_W - 40.0, 8.0, 30.0, 30.0);
    if hover == Id::Close { c.fill(r, 8.0, CARD_HOVER); }
    c.icon(Icon::Close, r.cx(), r.cy(), 16.0, MUTED);
    hits.push(Hit { id: Id::Close, r, tip: "Dismiss".into(), focusable: false });
}

// ---------------------------------------------------------------- tooltip

pub fn tip_size(text: &str) -> (f32, f32) {
    let lines: Vec<&str> = text.lines().collect();
    let w = lines.iter().enumerate().map(|(i, l)| measure(l, if i == 0 { Font::Label } else { Font::Small })).fold(0.0, f32::max);
    ((w + 22.0).min(360.0), 10.0 + lines.len() as f32 * 18.0 + 2.0)
}

pub fn draw_tip(c: &mut Canvas, text: &str) {
    let (w, _) = tip_size(text);
    for (i, l) in text.lines().enumerate() {
        c.text(l, R::new(11.0, 6.0 + i as f32 * 18.0, w - 20.0, 18.0), if i == 0 { Font::Label } else { Font::Small }, if i == 0 { TEXT } else { MUTED }, Align::Left);
    }
}

#[cfg(test)]
mod battery_tests {
    use super::battery_alert;
    #[test]
    fn amber_below_threshold_red_below_5() {
        assert_eq!(battery_alert(Some(20), None, 20, false), 0);
        assert_eq!(battery_alert(Some(19), None, 20, false), 1);
        assert_eq!(battery_alert(Some(5), None, 20, false), 1);
        assert_eq!(battery_alert(Some(4), None, 20, false), 2);
        assert_eq!(battery_alert(Some(4), None, 0, false), 2, "red even with alerts off");
        assert_eq!(battery_alert(Some(3), None, 20, true), 0, "charging");
        assert_eq!(battery_alert(None, Some("Critical"), 20, false), 2);
    }
}
