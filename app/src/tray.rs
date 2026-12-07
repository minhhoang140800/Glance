//! Notification-area icons: the Glance mark, plus one icon per chosen device (glyph over percentage).
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_TRAY: u32 = WM_APP + 1;
const UID: u32 = 1;
/// Device icons use ids from here up: two per device (glyph, percentage), derived from the device key
/// so Windows keeps each icon's place and "show on taskbar" choice across restarts.
pub const DEVICE_UID: u32 = 100;

fn device_uid(key: &str) -> u32 {
    // FNV-1a: stable across runs and builds (std's hasher is not).
    let mut h: u32 = 0x811C9DC5;
    for b in key.bytes() { h = (h ^ b as u32).wrapping_mul(0x0100_0193); }
    DEVICE_UID + (h % 30_000) * 2  // stays below 65536: tray callbacks carry the id in 16 bits
}

#[derive(Clone, PartialEq, Debug)]
pub enum TrayFace { Logo, Number { value: u8, color: u32 }, Text { text: String, color: u32 } }

/// One notification-area icon.
struct Slot { uid: u32, icon: HICON, added: bool, last_key: String }

impl Slot {
    fn new(uid: u32) -> Slot { Slot { uid, icon: HICON::default(), added: false, last_key: String::new() } }

    /// Shows `make()` with `tip`; skipped when `key` did not change.
    fn set(&mut self, hwnd: HWND, key: String, tip: &str, make: impl FnOnce() -> HICON) {
        if self.added && key == self.last_key { return; }
        self.last_key = key;
        let new_icon = make();
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: self.uid,
            uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP,
            uCallbackMessage: WM_TRAY,
            hIcon: new_icon,
            ..Default::default()
        };
        let t: Vec<u16> = tip.encode_utf16().take(127).collect();
        nid.szTip[..t.len()].copy_from_slice(&t);
        unsafe {
            if !self.added || !Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool() {
                self.added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
                nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
            }
            if !self.icon.is_invalid() { let _ = DestroyIcon(self.icon); }
        }
        self.icon = new_icon;
    }

    fn remove(&mut self, hwnd: HWND) {
        let nid = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: self.uid, ..Default::default() };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            if !self.icon.is_invalid() { let _ = DestroyIcon(self.icon); }
        }
        self.icon = HICON::default();
        self.added = false;
    }
}

/// A device shown in the tray as two icons side by side: its glyph, then its percentage.
#[derive(Clone, PartialEq, Debug)]
pub struct TrayDevice { pub key: String, pub icon: crate::gfx::Icon, pub text: String, pub color: u32, pub tip: String }

pub struct Tray { hwnd: HWND, main: Slot, devices: Vec<(String, Slot, Slot)> }

impl Tray {
    pub fn new(hwnd: HWND) -> Tray { Tray { hwnd, main: Slot::new(UID), devices: Vec::new() } }

    pub fn set(&mut self, face: &TrayFace, tip: &str) {
        let key = format!("{face:?}|{tip}|{}", crate::win::light_taskbar());
        self.main.set(self.hwnd, key, tip, || render(face));
    }

    /// Shows two icons per device in `list` (glyph, then percentage) and takes away the others.
    pub fn set_devices(&mut self, list: &[TrayDevice]) {
        let hwnd = self.hwnd;
        let light = crate::win::light_taskbar();
        self.devices.retain_mut(|(k, glyph, number)| {
            let keep = list.iter().any(|d| &d.key == k);
            if !keep { glyph.remove(hwnd); number.remove(hwnd); }
            keep
        });
        for d in list {
            let pos = match self.devices.iter().position(|(k, _, _)| k == &d.key) {
                Some(p) => p,
                None => {
                    let uid = device_uid(&d.key);
                    self.devices.push((d.key.clone(), Slot::new(uid), Slot::new(uid + 1)));
                    self.devices.len() - 1
                }
            };
            let fg = if light { 0x14171C } else { 0xFFFFFF };
            let icon = d.icon;
            // Windows puts a newly added icon to the left of the previous one: add the percentage first
            // so a fresh pair reads glyph, then percentage.
            let (text, col) = (d.text.clone(), if d.color == 0 { fg } else { d.color });
            self.devices[pos].2.set(hwnd, format!("{text}|{col}|{}", d.tip), &d.tip, move || text_icon(tray_size(), &text, col));
            self.devices[pos].1.set(hwnd, format!("{icon:?}|{}|{light}", d.tip), &d.tip, move || glyph_icon(icon, fg));
        }
    }

    /// Explorer restarted (TaskbarCreated): add the icons again.
    pub fn readd(&mut self) {
        self.main.added = false;
        self.main.last_key.clear();
        for (_, g, n) in &mut self.devices { for s in [g, n] { s.added = false; s.last_key.clear(); } }
    }

    pub fn remove(&mut self) {
        let hwnd = self.hwnd;
        self.main.remove(hwnd);
        for (_, g, n) in &mut self.devices { g.remove(hwnd); n.remove(hwnd); }
    }

    /// Screen rect of the icon (to anchor the panel), if the shell reports it.
    pub fn rect(&self) -> Option<RECT> {
        let id = NOTIFYICONIDENTIFIER { cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32, hWnd: self.hwnd, uID: UID, ..Default::default() };
        unsafe { Shell_NotifyIconGetRect(&id).ok() }
    }
}

impl Drop for Tray { fn drop(&mut self) { self.remove(); } }

fn tray_size() -> i32 { unsafe { GetSystemMetricsForDpi(SM_CXSMICON, tray_dpi()) }.max(16) }

/// The device glyph filling the tray icon.
fn glyph_icon(icon: crate::gfx::Icon, fg: u32) -> HICON {
    let size = tray_size();
    match glyph_pixels(icon, fg, size) { Some(argb) => make_icon(size, &argb), None => text_icon(size, "?", fg) }
}

fn glyph_pixels(icon: crate::gfx::Icon, fg: u32, size: i32) -> Option<Vec<u32>> {
    let s = size as f32;
    // First pass at a safe scale to measure the drawn shape, then draw again so the shape itself
    // (not its 24-unit design box) fills the icon: up to the full width and ~80% of the height.
    let probe = glyph_render(icon, fg, size, s / 2.0, s / 2.0, s * 0.6)?;
    let (mut x0, mut y0, mut x1, mut y1) = (size, size, -1, -1);
    for (i, p) in probe.iter().enumerate() {
        if p >> 24 > 24 {
            let (x, y) = ((i as i32) % size, (i as i32) / size);
            x0 = x0.min(x); y0 = y0.min(y); x1 = x1.max(x); y1 = y1.max(y);
        }
    }
    if x1 < x0 { return Some(probe); }
    let (bw, bh) = ((x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
    let f = ((s - 1.0) / bw).min((s * 0.8).round() / bh);
    let (bcx, bcy) = ((x0 + x1 + 1) as f32 / 2.0, (y0 + y1 + 1) as f32 / 2.0);
    let (cx, cy) = (s / 2.0 - (bcx - s / 2.0) * f, s / 2.0 - (bcy - s / 2.0) * f);
    glyph_render(icon, fg, size, cx, cy, s * 0.6 * f)
}

fn glyph_render(icon: crate::gfx::Icon, fg: u32, size: i32, cx: f32, cy: f32, scale: f32) -> Option<Vec<u32>> {
    let (c, bmp) = crate::gfx::Canvas::offscreen(size as u32)?;
    c.begin_transparent();
    c.icon(icon, cx, cy, scale, fg);
    if !c.end() { return None; }
    drop(c);
    let mut px = vec![0u8; (size * size * 4) as usize];
    unsafe {
        use windows::Win32::Graphics::Imaging::*;
        bmp.CopyPixels(std::ptr::null::<WICRect>(), (size * 4) as u32, &mut px).ok()?;
    }
    // Premultiplied BGRA -> straight ARGB for the icon.
    Some(px.chunks_exact(4).map(|p| {
        let a = p[3] as u32;
        if a == 0 { return 0; }
        let un = |v: u8| ((v as u32 * 255 + a / 2) / a).min(255);
        (a << 24) | (un(p[2]) << 16) | (un(p[1]) << 8) | un(p[0])
    }).collect())
}

/// Straight-alpha ARGB pixels (top-down) of a device tray icon of `size` px.
fn device_pixels(d: &TrayDevice, light: bool, size: i32) -> Option<Vec<u32>> {
    let fg = if light { 0x14171C } else { 0xFFFFFF };
    let text_col = if d.color == 0 { fg } else { d.color };
    let (c, bmp) = crate::gfx::Canvas::offscreen(size as u32)?;
    let s = size as f32;
    c.begin_transparent();
    c.icon(d.icon, s / 2.0, s * 0.25, s * 0.58, fg);
    let font = if d.text.len() >= 3 { s * 0.46 } else { s * 0.58 };
    c.text_sized(&d.text, crate::gfx::R::new(-2.0, s * 0.42, s + 4.0, s * 0.62), font, text_col);
    if !c.end() { return None; }
    drop(c);
    let mut px = vec![0u8; (size * size * 4) as usize];
    unsafe {
        use windows::Win32::Graphics::Imaging::*;
        let _ = bmp.CopyPixels(std::ptr::null::<WICRect>(), (size * 4) as u32, &mut px);
    }
    // Premultiplied BGRA -> straight ARGB for the icon.
    let argb: Vec<u32> = px.chunks_exact(4).map(|p| {
        let a = p[3] as u32;
        if a == 0 { return 0; }
        let un = |v: u8| ((v as u32 * 255 + a / 2) / a).min(255);
        (a << 24) | (un(p[2]) << 16) | (un(p[1]) << 8) | un(p[0])
    }).collect();
    Some(argb)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Renders sample icons, checks glyph on top and digits below, and writes them to
    /// %TEMP%\glance-tray-<size>.argb for a visual check.
    #[test]
    fn device_icon_has_glyph_over_digits() {
        unsafe { let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED); }
        for size in [16, 20, 24, 32] {
            let d = TrayDevice { key: "k".into(), icon: crate::gfx::Icon::Gamepad, text: "95".into(), color: 0, tip: String::new() };
            let px = device_pixels(&d, false, size).expect("render");
            let s = size as usize;
            let opaque = |rows: std::ops::Range<usize>| rows.flat_map(|y| (0..s).map(move |x| (x, y))).filter(|&(x, y)| px[y * s + x] >> 24 > 128).count();
            assert!(opaque(0..s * 2 / 5) > 3, "glyph missing at {size}");
            assert!(opaque(s / 2..s) > 3, "digits missing at {size}");
            let bytes: Vec<u8> = px.iter().flat_map(|v| v.to_le_bytes()).collect();
            let _ = std::fs::write(std::env::temp_dir().join(format!("glance-tray-{size}.argb")), bytes);
        }
    }
}

fn tray_dpi() -> u32 {
    unsafe {
        let tray = FindWindowW(windows::core::w!("Shell_TrayWnd"), PCWSTR::null()).unwrap_or_default();
        if tray.is_invalid() { 96 } else { windows::Win32::UI::HiDpi::GetDpiForWindow(tray).max(96) }
    }
}

/// Renders the tray icon at the shell's small-icon size for the taskbar DPI.
pub fn render(face: &TrayFace) -> HICON {
    let dpi = tray_dpi();
    let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) }.max(16);
    let light = crate::win::light_taskbar();
    let fg = if light { 0x14171C } else { 0xFFFFFF };
    match face {
        TrayFace::Logo => logo_icon(size, light),
        TrayFace::Number { value, color } => {
            let text = value.to_string();
            let col = if *color == 0 { fg } else { *color };
            text_icon(size, &text, col)
        }
        TrayFace::Text { text, color } => text_icon(size, text, if *color == 0 { fg } else { *color }),
    }
}

/// Glance mark from the pixel-tuned assets (white for dark taskbars, charcoal for light ones).
fn logo_icon(size: i32, light: bool) -> HICON {
    // Same icon as the app (dark tile, G, mint bar): the exe's icon resource 1 at the tray size.
    let app = unsafe { LoadImageW(Some(crate::win::hinstance()), PCWSTR(1 as _), IMAGE_ICON, size, size, IMAGE_FLAGS(0)) };
    if let Ok(h) = app { if !h.is_invalid() { return HICON(h.0); } }
    const DARK_TB: [(i32, &[u8]); 4] = [(16, include_bytes!("../../assets/tray-16.png")), (20, include_bytes!("../../assets/tray-20.png")), (24, include_bytes!("../../assets/tray-24.png")), (32, include_bytes!("../../assets/tray-32.png"))];
    const LIGHT_TB: [(i32, &[u8]); 4] = [(16, include_bytes!("../../assets/tray-dark-16.png")), (20, include_bytes!("../../assets/tray-dark-20.png")), (24, include_bytes!("../../assets/tray-dark-24.png")), (32, include_bytes!("../../assets/tray-dark-32.png"))];
    let set = if light { &LIGHT_TB } else { &DARK_TB };
    // Exact size when available, otherwise the smallest larger asset scaled down.
    let src = set.iter().find(|(s, _)| *s >= size).unwrap_or(&set[3]).1;
    match crate::imageio::load_bgra_mem(src, size as u32) {
        Some(bgra) => {
            let px: Vec<u32> = bgra.chunks_exact(4).map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]])).collect();
            make_icon(size, &px)
        }
        None => text_icon(size, "G", if light { 0x14171C } else { 0xFFFFFF }),
    }
}

/// ARGB pixels (top-down) to an HICON.
fn make_icon(size: i32, px: &[u32]) -> HICON {
    unsafe {
        let bi = BITMAPV5HEADER {
            bV5Size: std::mem::size_of::<BITMAPV5HEADER>() as u32,
            bV5Width: size, bV5Height: -size, bV5Planes: 1, bV5BitCount: 32, bV5Compression: BI_BITFIELDS,
            bV5RedMask: 0x00FF0000, bV5GreenMask: 0x0000FF00, bV5BlueMask: 0x000000FF, bV5AlphaMask: 0xFF000000,
            ..Default::default()
        };
        let hdc = GetDC(None);
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(Some(hdc), &bi as *const _ as *const BITMAPINFO, DIB_RGB_COLORS, &mut bits, None, 0).unwrap_or_default();
        ReleaseDC(None, hdc);
        if !bits.is_null() { std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u32, px.len()); }
        let mask = CreateBitmap(size, size, 1, 1, None);
        let ii = ICONINFO { fIcon: TRUE, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&ii).unwrap_or_default();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

/// Draws digits as large as the icon allows (regular weight), using GDI text into a 32-bit DIB,
/// then centres the drawn ink in the icon.
fn text_icon(size: i32, text: &str, rgb: u32) -> HICON {
    match text_pixels(size, text, rgb) { Some(px) => make_icon(size, &px), None => HICON::default() }
}

fn text_pixels(size: i32, text: &str, rgb: u32) -> Option<Vec<u32>> {
    unsafe {
        // Draw on a canvas twice the icon size so nothing clips before the ink is measured.
        let big = size * 2;
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: 40, biWidth: big, biHeight: -big, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        ReleaseDC(None, screen);
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) else { let _ = DeleteDC(dc); return None };
        let old = SelectObject(dc, bmp.into());
        // Fit: the text fills the width; short text is capped by the height.
        let mut height = size + size / 8;
        // Semilight: at 16 px the regular face still reads as bold.
        let face: Vec<u16> = "Segoe UI Semilight".encode_utf16().chain(std::iter::once(0)).collect();
        let w: Vec<u16> = text.encode_utf16().collect();
        // One character uses the size of two digits, so "5" is not taller than "90".
        let fit: Vec<u16> = if w.len() < 2 { "00".encode_utf16().collect() } else { w.clone() };
        let mut font = HFONT::default();
        for _ in 0..16 {
            font = CreateFontW(-height, 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_TT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, (VARIABLE_PITCH.0 | FF_SWISS.0) as u32, PCWSTR(face.as_ptr()));
            let prev = SelectObject(dc, font.into());
            let mut sz = SIZE::default();
            let _ = GetTextExtentPoint32W(dc, &fit, &mut sz);
            SelectObject(dc, prev);
            if sz.cx <= size { break; }
            let _ = DeleteObject(font.into());
            height -= 1;
        }
        // One or two digits: one step smaller, so they sit closer to the size of "100".
        if w.len() < 3 {
            let _ = DeleteObject(font.into());
            height -= 1;
            font = CreateFontW(-height, 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_TT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, (VARIABLE_PITCH.0 | FF_SWISS.0) as u32, PCWSTR(face.as_ptr()));
        }
        let prev_font = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00FFFFFF));
        let mut rc = RECT { left: 0, top: 0, right: big, bottom: big };
        let mut wm = w.clone();
        DrawTextW(dc, &mut wm, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(dc, prev_font);
        let _ = DeleteObject(font.into());
        let src = std::slice::from_raw_parts(bits as *const u32, (big * big) as usize);
        let lum = |p: u32| ((p >> 16) & 0xFF).max((p >> 8) & 0xFF).max(p & 0xFF);
        // Ink bounds, then the offset that centres them in the icon.
        let (mut x0, mut y0, mut x1, mut y1) = (big, big, -1, -1);
        for (i, &p) in src.iter().enumerate() {
            if lum(p) > 0 {
                let (x, y) = ((i as i32) % big, (i as i32) / big);
                x0 = x0.min(x); y0 = y0.min(y); x1 = x1.max(x); y1 = y1.max(y);
            }
        }
        let (dx, dy) = if x1 < x0 { (size / 2, size / 2) } else { ((x0 + x1 + 1 - size) / 2, (y0 + y1 + 1 - size) / 2) };
        let (r, g, b) = ((rgb >> 16) & 0xFF, (rgb >> 8) & 0xFF, rgb & 0xFF);
        let mut px = vec![0u32; (size * size) as usize];
        for y in 0..size {
            for x in 0..size {
                let (sx, sy) = (x + dx, y + dy);
                if sx < 0 || sy < 0 || sx >= big || sy >= big { continue; }
                // Rendered luminance as alpha, tinted with the wanted colour (icons take straight alpha).
                let a = lum(src[(sy * big + sx) as usize]);
                if a != 0 { px[(y * size + x) as usize] = (a << 24) | (r << 16) | (g << 8) | b; }
            }
        }
        SelectObject(dc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
        Some(px)
    }
}

#[cfg(test)]
mod glyph_tests {
    /// Renders device glyph icons and writes %TEMP%\glance-glyph-<size>.argb for a visual check.
    #[test]
    fn glyph_fills_icon() {
        unsafe { let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED); }
        for size in [16, 20, 24, 32] {
            let px = super::glyph_pixels(crate::gfx::Icon::Mouse, 0xFFFFFF, size).expect("render");
            let opaque = px.iter().filter(|p| *p >> 24 > 128).count();
            assert!(opaque > (size * size / 12) as usize, "glyph too faint at {size}");
            let bytes: Vec<u8> = px.iter().flat_map(|v| v.to_le_bytes()).collect();
            let _ = std::fs::write(std::env::temp_dir().join(format!("glance-glyph-{size}.argb")), bytes);
        }
        // Sample tray row at 16 px for a visual check: glyphs and numbers.
        let mut row: Vec<Vec<u32>> = Vec::new();
        for icon in [crate::gfx::Icon::Mouse, crate::gfx::Icon::Keyboard, crate::gfx::Icon::Gamepad, crate::gfx::Icon::Headset] {
            row.push(super::glyph_pixels(icon, 0xFFFFFF, 16).expect("glyph"));
        }
        for t in ["90", "100", "5", "47"] { row.push(super::text_pixels(16, t, 0xFFFFFF).expect("text")); }
        let bytes: Vec<u8> = row.iter().flat_map(|px| px.iter().flat_map(|v| v.to_le_bytes())).collect();
        let _ = std::fs::write(std::env::temp_dir().join("glance-row-16.argb"), bytes);
    }
}
