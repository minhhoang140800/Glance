//! `glance.exe --preview <folder>`: draws the panel and the compact bar with sample data into PNG files
//! (2x scale), so the look can be checked without running a second Glance.
use crate::gfx::*;
use crate::state::{DeviceView, Snapshot};
use crate::views::{self, ActionItem, View};
use glance_sensors::{Memory, TempSource};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::IPropertyBag2;

fn device(name: &str, kind: &str, pct: u8) -> DeviceView {
    DeviceView {
        key: name.into(), name: name.into(), kind: kind.into(), via: String::new(), detail: String::new(), percent: Some(pct),
        level_text: None, charging: false, full: false, asleep: false, connected: true, stale: false, read_at: 0,
    }
}

fn sample(cpu: f32, used_gb: f64, cpu_t: f32, gpu_t: Option<f32>) -> View {
    let gib = 1024.0 * 1024.0 * 1024.0;
    let s = Snapshot {
        cpu: Some(cpu),
        ram: Some(Memory { used_bytes: (used_gb * gib) as u64, total_bytes: (15.8 * gib) as u64, installed_bytes: (16.0 * gib) as u64 }),
        cpu_temp: Some(cpu_t), cpu_temp_src: Some(TempSource::Ok),
        gpu_temp: gpu_t, gpu_temp_src: Some(if gpu_t.is_some() { TempSource::Ok } else { TempSource::Unsupported }),
        ..Default::default()
    };
    let mut v = View::default();
    for k in [crate::config::MetricKind::Cpu, crate::config::MetricKind::Ram, crate::config::MetricKind::CpuTemp, crate::config::MetricKind::GpuTemp] {
        let m = views::metric_item(k, &s);
        v.bar_metrics.push(m.clone());
        v.metrics.push(m);
    }
    for (d, th) in [(device("Logitech G304 Lightspeed", "mouse", 90), 20), (device("Headset", "headset", 18), 20), (device("Controller", "gamepad", 4), 20)] {
        let it = views::device_item(&d, th);
        v.devices.push(it.clone());
        if d.kind == "mouse" { v.bar_devices.push(it); }
    }
    for icon in [Icon::Folder, Icon::Capture, Icon::Qr, Icon::PlayPause, Icon::Mute] {
        v.actions.push(ActionItem { icon, hicon: None, tip: String::new(), active: false, flash: false, image: None });
    }
    v
}

fn save_png(bmp: &IWICBitmap, path: &std::path::Path) -> Result<(), String> {
    let f = factories();
    unsafe {
        let stream = f.wic.CreateStream().map_err(|e| e.to_string())?;
        let w: Vec<u16> = path.to_string_lossy().encode_utf16().chain(Some(0)).collect();
        stream.InitializeFromFilename(PCWSTR(w.as_ptr()), GENERIC_WRITE.0).map_err(|e| e.to_string())?;
        let enc = f.wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()).map_err(|e| e.to_string())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache).map_err(|e| e.to_string())?;
        let mut frame = None;
        let mut bag: Option<IPropertyBag2> = None;
        enc.CreateNewFrame(&mut frame, &mut bag).map_err(|e| e.to_string())?;
        let frame = frame.ok_or("no frame")?;
        frame.Initialize(bag.as_ref()).map_err(|e| e.to_string())?;
        frame.WriteSource(&bmp.cast::<IWICBitmapSource>().map_err(|e| e.to_string())?, std::ptr::null()).map_err(|e| e.to_string())?;
        frame.Commit().map_err(|e| e.to_string())?;
        enc.Commit().map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn render(path: &std::path::Path, w: f32, h: f32, draw: impl FnOnce(&mut Canvas)) -> Result<(), String> {
    const K: f32 = 2.0;
    let (mut c, bmp) = Canvas::offscreen_wh((w * K) as u32, (h * K) as u32).ok_or("canvas")?;
    unsafe { c.rt.SetDpi(96.0 * K, 96.0 * K); }
    c.dpi = 96.0 * K;
    c.begin(BG);
    draw(&mut c);
    if !c.end() { return Err(format!("drawing {} failed", path.display())); }
    save_png(&bmp, path)
}

pub fn run(dir: &str) -> Result<(), String> {
    let dir = std::path::Path::new(dir);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let cases = [("normal", sample(34.0, 13.9, 61.0, Some(44.0))), ("alerts", sample(100.0, 14.6, 85.0, None))];
    for (name, v) in cases {
        let (w, h) = views::panel_size(&v);
        let mut hits = Vec::new();
        render(&dir.join(format!("panel-{name}.png")), w, h, |c| views::draw_panel(c, &v, &mut hits, crate::ui::Id::None, crate::ui::Id::None))?;
        let bw = views::bar_width(&v);
        render(&dir.join(format!("bar-{name}.png")), bw, views::BAR_H, |c| views::draw_bar(c, &v, &mut hits, crate::ui::Id::None))?;
    }
    mouse_pages(dir)?;
    Ok(())
}

fn mouse_pages(dir: &std::path::Path) -> Result<(), String> {
    use crate::config::{ButtonBind, MouseCfg, MouseProfile};
    let mice = glance_mouse::demo_mice();
    let mut cfg = crate::config::Config::default();
    for m in &mice {
        let mut p = MouseProfile { dpi: vec![800, 1200, 1600, 3200, 6400, 12000], stage: 1, rate: 1000, ..Default::default() };
        if m.caps.stage_colors { p.colors = vec![0xE5484D, 0x46A758, 0x3E8EED, 0xF7D154]; p.options.insert("lod".into(), 1); p.options.insert("debounce".into(), 4); p.options.insert("motion_sync".into(), 1); p.options.insert("sleep".into(), 60); p.options.insert("sensor_mode".into(), 1); }
        p.back = ButtonBind { keys: "Ctrl+C".into(), ..Default::default() };
        p.forward = ButtonBind { keys: "Enter, P".into(), repeat: true, interval_ms: 40 };
        let mut g = p.clone();
        g.apps = vec!["valorant.exe".into(), "cs2.exe".into()];
        g.dpi = vec![400, 800];
        cfg.mice.push(MouseCfg { key: m.key.clone(), name: m.name.clone(), imported: true, dpi_imported: true, profiles: vec![p, g.clone(), g.clone(), g] });
    }
    cfg.devices.push(crate::config::DeviceCfg { key: "g304".into(), name: "Logitech G304 Lightspeed Wireless Gaming Mouse".into(), kind: "mouse".into(), tray: true, ..Default::default() });
    let st = crate::mouse::State {
        mice: mice.into_iter().map(|m| crate::mouse::Live { mouse: m, active: 0, status: glance_mouse::Status { battery: Some(90), charging: Some(false), profile: Some(0) }, error: None }).collect(),
        scanned: true,
        imports: Vec::new(),
        keyboards: Vec::new(),
        pads: Vec::new(),
    };
    render(&dir.join("toast-profile.png"), crate::views::TOAST_W, crate::views::TOAST_H, |c| {
        let t = crate::views::Toast { kind: crate::views::ToastKind::Profile, title: "Profile 2".into(), line: "VXE R1 · valorant-win64-shipping".into() };
        crate::views::draw_toast(c, &t, &mut Vec::new(), crate::ui::Id::None);
    })?;
    for (name, view) in [("keyboard-colours", 0u8), ("keyboard-keys", 1), ("keyboard-leobog", 2)] {
        render(&dir.join(format!("{name}.png")), 584.0, 820.0, |c| { crate::settings::preview_keyboard(c, view); })?;
    }
    render(&dir.join("controller.png"), 584.0, 1500.0, |c| { crate::settings::preview_pad(c); })?;
    for (name, sel, tab) in [("mouse-g304", 0, 0), ("mouse-vxe", 1, 1)] {
        render(&dir.join(format!("{name}.png")), 584.0, 1260.0, |c| { crate::settings::preview_mouse(c, &cfg, &st, sel, tab); })?;
    }
    Ok(())
}
