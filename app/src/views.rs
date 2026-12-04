//! Layout and drawing of the panel, the compact bar, the toast and the tooltip.
use crate::config::{Config, MetricKind};
use crate::gfx::*;
use crate::state::{DeviceView, Snapshot};
use crate::ui::{Hit, Id};
use glance_sensors::TempSource;
use windows::Win32::UI::WindowsAndMessaging::HICON;

#[derive(Clone, Debug)]
pub struct MetricItem { pub icon: Icon, pub value: String, pub tip: String, pub muted: bool }
#[derive(Clone, Debug)]
pub struct DeviceItem { pub icon: Icon, pub value: String, pub charging: bool, pub low: bool, pub stale: bool, pub tip: String }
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
    pub update_dot: bool,
}

fn temp_value(v: Option<f32>, src: Option<TempSource>, what: &str) -> (String, String, bool) {
    match v {
        Some(t) => (format!("{:.0}°C", t), format!("{what}\n{:.0} °C", t), false),
        None => {
            let why = match src {
                Some(TempSource::NeedsDriver) => "PawnIO driver missing",
                Some(TempSource::NeedsAdmin) => "Needs administrator",
                Some(TempSource::Unsupported) => "Not available",
                _ => "Reading…",
            };
            ("—".into(), format!("{what}\n{why}"), true)
        }
    }
}

pub fn gb(bytes: u64) -> f64 { bytes as f64 / (1024.0 * 1024.0 * 1024.0) }

pub fn metric_item(kind: MetricKind, s: &Snapshot) -> MetricItem {
    match kind {
        MetricKind::Cpu => match s.cpu {
            Some(v) => MetricItem { icon: Icon::Cpu, value: format!("{:.0}%", v), tip: format!("CPU usage\n{:.0}%", v), muted: false },
            None => MetricItem { icon: Icon::Cpu, value: "—".into(), tip: "CPU usage\nReading…".into(), muted: true },
        },
        MetricKind::Ram => match s.ram {
            Some(m) => {
                let total = if m.installed_bytes > 0 { m.installed_bytes } else { m.total_bytes };
                let used = gb(m.used_bytes);
                let t = gb(total).round();
                let used_s = if t >= 10.0 { format!("{:.0}", used) } else { format!("{:.1}", used) };
                MetricItem {
                    icon: Icon::Ram,
                    value: format!("{used_s}/{t:.0} GB"),
                    tip: format!("Memory\n{:.1} / {t:.0} GB", used),
                    muted: false,
                }
            }
            None => MetricItem { icon: Icon::Ram, value: "—".into(), tip: "Memory\nReading…".into(), muted: true },
        },
        MetricKind::CpuTemp => {
            let (v, t, m) = temp_value(s.cpu_temp, s.cpu_temp_src, "CPU temperature");
            MetricItem { icon: Icon::Thermo, value: v, tip: t, muted: m }
        }
        MetricKind::GpuTemp => {
            let (v, t, m) = temp_value(s.gpu_temp, s.gpu_temp_src, "GPU temperature");
            MetricItem { icon: Icon::Gpu, value: v, tip: t, muted: m }
        }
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

pub fn device_item(d: &DeviceView, threshold: u8) -> DeviceItem {
    let value = match (d.percent, &d.level_text) {
        (Some(p), _) => format!("{p}%"),
        (None, Some(t)) => t.clone(),
        _ => "—".into(),
    };
    let low = d.percent.map(|p| threshold > 0 && p <= threshold && !d.charging).unwrap_or(false)
        || d.level_text.as_deref().map(|t| t.eq_ignore_ascii_case("low") || t.eq_ignore_ascii_case("critical")).unwrap_or(false);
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
    DeviceItem { icon: Icon::for_kind(&d.kind), value, charging: d.charging && !d.stale, low, stale: d.stale, tip }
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
const PAD: f32 = 12.0;
const HEADER_H: f32 = 44.0;
const ROW_H: f32 = 56.0;
const GAP: f32 = 10.0;
const BTN: f32 = 52.0;
const BTN_GAP: f32 = 8.0;

fn action_rows(n: usize) -> usize {
    let per = per_row();
    if n == 0 { 0 } else { n.div_ceil(per) }
}
fn per_row() -> usize { (((PANEL_W - 2.0 * PAD) + BTN_GAP) / (BTN + BTN_GAP)).floor() as usize }

pub fn panel_size(v: &View) -> (f32, f32) {
    let mut h = HEADER_H;
    if !v.metrics.is_empty() { h += ROW_H + GAP; }
    h += ROW_H + GAP; // devices row (or its empty note)
    let rows = action_rows(v.actions.len());
    if rows > 0 { h += rows as f32 * BTN + (rows as f32 - 1.0) * BTN_GAP + GAP; }
    h += PAD - GAP;
    (PANEL_W, h)
}

fn focus_ring(c: &Canvas, r: R, radius: f32) { c.stroke(r.inset(-2.0), radius + 2.0, MINT, 1.5); }

pub fn draw_panel(c: &mut Canvas, v: &View, hits: &mut Vec<Hit>, hover: Id, focus: Id) {
    let (w, _) = panel_size(v);
    hits.clear();
    let (_, total_h) = panel_size(v);
    // The whole panel background drags it; controls pushed later sit on top.
    hits.push(Hit { id: Id::Drag, r: R::new(0.0, 0.0, w, total_h), tip: String::new(), focusable: false });
    // Header
    c.logo(PAD + 12.0, HEADER_H / 2.0 + 1.0, 22.0);
    c.text("Glance", R::new(PAD + 30.0, 0.0, 120.0, HEADER_H + 2.0), Font::Title, TEXT, Align::Left);
    let btns = [
        (Id::Gear, Icon::Gear, "Settings"),
        (Id::Collapse, Icon::Collapse, "Compact bar"),
        (Id::Pin, if v.pinned { Icon::PinFilled } else { Icon::Pin }, if v.pinned { "Unpin (close when clicking away)" } else { "Pin on top" }),
    ];
    let mut x = w - PAD - 32.0;
    for (id, icon, tip) in btns {
        let r = R::new(x, (HEADER_H - 32.0) / 2.0 + 1.0, 32.0, 32.0);
        if hover == id || focus == id { c.fill(r, 8.0, CARD_HOVER); }
        let col = if id == Id::Pin && v.pinned { MINT } else { TEXT };
        c.icon(icon, r.cx(), r.cy(), 19.0, col);
        if id == Id::Gear && v.update_dot { c.circle(r.right() - 7.0, r.y + 7.0, 3.5, MINT, 0.0, true); }
        if focus == id { focus_ring(c, r, 8.0); }
        hits.push(Hit { id, r, tip: tip.into(), focusable: true });
        x -= 36.0;
    }
    let mut y = HEADER_H;
    // Metrics
    if !v.metrics.is_empty() {
        let card = R::new(PAD, y, w - 2.0 * PAD, ROW_H);
        c.fill(card, 12.0, CARD);
        let n = v.metrics.len();
        let cw = card.w / n as f32;
        for (i, m) in v.metrics.iter().enumerate() {
            let cell = R::new(card.x + cw * i as f32, card.y, cw, card.h);
            let id = Id::Metric(i as u8);
            if hover == id || focus == id { c.fill(cell.inset(4.0), 9.0, CARD_HOVER); }
            draw_value_cell(c, cell, m.icon, &m.value, if m.muted { MUTED } else { TEXT }, false, n >= 4);
            if i > 0 { c.line(cell.x, cell.y + 14.0, cell.x, cell.bottom() - 14.0, LINE, 1.0); }
            if focus == id { focus_ring(c, cell.inset(4.0), 9.0); }
            hits.push(Hit { id, r: cell, tip: m.tip.clone(), focusable: true });
        }
        y += ROW_H + GAP;
    }
    // Devices
    let card = R::new(PAD, y, w - 2.0 * PAD, ROW_H);
    c.fill(card, 12.0, CARD);
    if v.devices.is_empty() {
        let note = v.device_note.clone().unwrap_or_else(|| "No wireless devices found".into());
        c.icon(Icon::Battery, card.x + 26.0, card.cy(), 20.0, MUTED);
        c.text(&note, R::new(card.x + 46.0, card.y, card.w - 56.0, card.h), Font::Label, MUTED, Align::Left);
        hits.push(Hit { id: Id::Device(255), r: card, tip: String::new(), focusable: false });
    } else {
        let n = v.devices.len().min(5);
        let cw = card.w / n as f32;
        for (i, d) in v.devices.iter().take(n).enumerate() {
            let cell = R::new(card.x + cw * i as f32, card.y, cw, card.h);
            let id = Id::Device(i as u8);
            if hover == id || focus == id { c.fill(cell.inset(4.0), 9.0, CARD_HOVER); }
            let col = if d.low { ORANGE } else if d.stale { MUTED } else { TEXT };
            draw_value_cell(c, cell, d.icon, &d.value, col, d.charging, n >= 4);
            if i > 0 { c.line(cell.x, cell.y + 14.0, cell.x, cell.bottom() - 14.0, LINE, 1.0); }
            if focus == id { focus_ring(c, cell.inset(4.0), 9.0); }
            hits.push(Hit { id, r: cell, tip: d.tip.clone(), focusable: true });
        }
    }
    y += ROW_H + GAP;
    // Actions
    let per = per_row();
    for (i, a) in v.actions.iter().enumerate() {
        let (row, col) = (i / per, i % per);
        let r = R::new(PAD + col as f32 * (BTN + BTN_GAP), y + row as f32 * (BTN + BTN_GAP), BTN, BTN);
        let id = Id::Action(i as u8);
        let hot = hover == id || focus == id;
        c.fill(r, 12.0, if hot { CARD_HOVER } else { CARD });
        if a.flash {
            c.stroke(r, 12.0, MINT, 1.5);
            c.icon(Icon::Check, r.cx(), r.cy(), 22.0, MINT);
        } else if let Some(img) = &a.image {
            if !c.draw_image_file(img, r.inset(12.0)) { c.icon(Icon::Image, r.cx(), r.cy(), 22.0, TEXT); }
        } else if let Some(h) = a.hicon {
            c.draw_hicon(h, R::new(r.cx() - 12.0, r.cy() - 12.0, 24.0, 24.0));
        } else {
            c.icon(a.icon, r.cx(), r.cy(), 22.0, if a.active { MINT } else { TEXT });
        }
        if a.active && !a.flash { c.stroke(r, 12.0, MINT, 1.0); }
        if focus == id { focus_ring(c, r, 12.0); }
        hits.push(Hit { id, r, tip: a.tip.clone(), focusable: true });
    }
}

/// Icon + value centred in a cell; small mode for 4+ cells.
fn draw_value_cell(c: &mut Canvas, cell: R, icon: Icon, value: &str, col: u32, charging: bool, compact: bool) {
    let font = if compact { Font::ValueSmall } else { Font::Value };
    let icon_s = if compact { 20.0 } else { 23.0 };
    let tw = c.measure(value, font).min(cell.w - icon_s - 22.0);
    let bolt = if charging { 11.0 } else { 0.0 };
    let total = icon_s + 7.0 + tw + bolt;
    let x0 = cell.cx() - total / 2.0;
    c.icon(icon, x0 + icon_s / 2.0, cell.cy(), icon_s, if col == ORANGE { ORANGE } else { TEXT });
    c.text(value, R::new(x0 + icon_s + 7.0, cell.y, tw + 2.0, cell.h), font, col, Align::Left);
    if charging { c.icon(Icon::Bolt, x0 + icon_s + 7.0 + tw + 6.0, cell.cy(), 13.0, MINT); }
}

// ---------------------------------------------------------------- bar

pub const BAR_H: f32 = 36.0;

fn bar_items(v: &View) -> Vec<(Icon, String, u32, bool, String, Id)> {
    let mut items = Vec::new();
    for (i, m) in v.bar_metrics.iter().enumerate() { items.push((m.icon, m.value.clone(), if m.muted { MUTED } else { TEXT }, false, m.tip.clone(), Id::Metric(i as u8))); }
    for (i, d) in v.bar_devices.iter().enumerate() {
        let col = if d.low { ORANGE } else if d.stale { MUTED } else { TEXT };
        items.push((d.icon, d.value.clone(), col, d.charging, d.tip.clone(), Id::Device(i as u8)));
    }
    items
}

pub fn bar_width(v: &View) -> f32 {
    let mut w = 12.0 + 20.0 + 12.0;
    for (_, val, _, ch, _, _) in bar_items(v) { w += 1.0 + 12.0 + 18.0 + 6.0 + measure(&val, Font::ValueSmall) + if ch { 11.0 } else { 0.0 } + 12.0; }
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
    for (icon, val, col, ch, tip, id) in bar_items(v) {
        c.line(x, 10.0, x, BAR_H - 10.0, LINE, 1.0);
        x += 1.0 + 12.0;
        let tw = c.measure(&val, Font::ValueSmall);
        let cell_w = 18.0 + 6.0 + tw + if ch { 11.0 } else { 0.0 };
        c.icon(icon, x + 9.0, BAR_H / 2.0, 18.0, if col == ORANGE { ORANGE } else { TEXT });
        c.text(&val, R::new(x + 24.0, 0.0, tw + 2.0, BAR_H), Font::ValueSmall, col, Align::Left);
        if ch { c.icon(Icon::Bolt, x + 24.0 + tw + 6.0, BAR_H / 2.0, 12.0, MINT); }
        hits.push(Hit { id, r: R::new(x - 6.0, 0.0, cell_w + 12.0, BAR_H), tip, focusable: false });
        x += cell_w + 12.0;
    }
}

// ---------------------------------------------------------------- toast

pub const TOAST_W: f32 = 330.0;
pub const TOAST_H: f32 = 68.0;

#[derive(Clone, Debug)]
pub enum ToastKind { LowBattery { device_icon: Icon }, Info, Warning }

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
