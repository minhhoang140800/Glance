//! Battery strip on the taskbar, just left of the notification area: device glyph and percentage side
//! by side for every device marked "Tray". A per-pixel-alpha layered window, so only the glyphs and
//! digits show over the taskbar.
use crate::gfx::{self, Icon, R};
use crate::win;
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, PartialEq, Debug)]
pub struct StripItem { pub icon: Icon, pub text: String, pub color: u32 }

pub struct Strip {
    pub hwnd: HWND,
    items: Vec<StripItem>,
    /// What is on screen now (items, rect, light taskbar): skip redraws when nothing changed.
    shown: Option<(Vec<StripItem>, RECT, bool)>,
    hidden_fullscreen: bool,
}

/// Sizes in px at 96 DPI.
const GLYPH: f32 = 18.0;
const GAP: f32 = 5.0;
const FONT: f32 = 14.0;
const ITEM_GAP: f32 = 14.0;
const EDGE: f32 = 6.0;

impl Strip {
    pub fn new() -> Strip {
        let hwnd = win::popup("Glance taskbar", WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED, None);
        Strip { hwnd, items: Vec::new(), shown: None, hidden_fullscreen: false }
    }

    pub fn set(&mut self, items: Vec<StripItem>) {
        if items != self.items { self.items = items; self.update(); }
    }

    pub fn set_fullscreen(&mut self, on: bool) {
        if on != self.hidden_fullscreen { self.hidden_fullscreen = on; self.shown = None; self.update(); }
    }

    /// Re-places and redraws when the taskbar, its tray or the items changed; keeps it above the taskbar.
    pub fn update(&mut self) {
        let Some((tb, right, dpi)) = (if self.items.is_empty() || self.hidden_fullscreen { None } else { anchor() }) else {
            if win::is_visible(self.hwnd) { win::hide(self.hwnd); }
            self.shown = None;
            return;
        };
        let s = dpi / 96.0;
        let light = win::light_taskbar();
        let widths: Vec<f32> = self.items.iter().map(|i| (GLYPH + GAP) * s + gfx::measure_taskbar(&i.text, FONT * s)).collect();
        let w = (widths.iter().sum::<f32>() + ITEM_GAP * s * (widths.len() as f32 - 1.0) + 2.0 * EDGE * s).ceil() as i32;
        let h = tb.bottom - tb.top;
        let rect = RECT { left: right - w, top: tb.top, right, bottom: tb.bottom };
        let key = (self.items.clone(), rect, light);
        if self.shown.as_ref() == Some(&key) {
            unsafe { let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); }
            return;
        }
        let Some(px) = render(&self.items, &widths, w, h, s, light) else { return };
        if push(self.hwnd, &px, rect) {
            unsafe { let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW); }
            self.shown = Some(key);
        }
    }
}

/// Primary taskbar rect, the x where the strip ends (left edge of the notification area) and the
/// taskbar DPI. None when the taskbar is vertical or auto-hidden.
fn anchor() -> Option<(RECT, i32, f32)> {
    unsafe {
        let tb = FindWindowW(windows::core::w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
        if !IsWindowVisible(tb).as_bool() { return None; }
        let mut r = RECT::default();
        GetWindowRect(tb, &mut r).ok()?;
        let mon = win::monitor_at((r.left + r.right) / 2, (r.top + r.bottom) / 2).rect;
        // Horizontal and fully on screen (an auto-hidden taskbar sits mostly off screen).
        if r.right - r.left < r.bottom - r.top || r.top < mon.top || r.bottom > mon.bottom || r.bottom - r.top < 16 { return None; }
        let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(tb).max(96) as f32;
        let notify = FindWindowExW(Some(tb), None, windows::core::w!("TrayNotifyWnd"), PCWSTR::null()).unwrap_or_default();
        let mut nr = RECT::default();
        let mut right = if !notify.is_invalid() && GetWindowRect(notify, &mut nr).is_ok() && nr.left > r.left { nr.left } else { r.right - (240.0 * dpi / 96.0) as i32 };
        // The weather / Widgets button sits right next to the tray when taskbar icons are left-aligned:
        // end the strip before it instead of covering it.
        if let Some(w) = widgets_button(tb, right) {
            if w.right <= right + 4 && w.right >= right - (300.0 * dpi / 96.0) as i32 && w.left > (r.left + r.right) / 2 { right = right.min(w.left); }
        }
        Some((r, right - (4.0 * dpi / 96.0) as i32, dpi))
    }
}

/// Screen rect of the taskbar's Widgets (weather) button, looked up through UI Automation. Cached for
/// 5 s (the strip is re-placed every second) and refreshed at once when the tray edge moves.
fn widgets_button(tb: HWND, tray_left: i32) -> Option<RECT> {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Accessibility::*;
    thread_local! {
        static UIA: RefCell<Option<IUIAutomation>> = const { RefCell::new(None) };
        static CACHE: RefCell<Option<(Instant, i32, Option<RECT>)>> = const { RefCell::new(None) };
    }
    if let Some((at, left, rect)) = CACHE.with(|c| *c.borrow()) {
        if left == tray_left && at.elapsed() < Duration::from_secs(5) { return rect; }
    }
    let found = UIA.with(|u| unsafe {
        let mut u = u.borrow_mut();
        if u.is_none() {
            // Short timeouts: this runs on the UI thread and Explorer may be slow to answer.
            let a: Option<IUIAutomation2> = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok();
            if let Some(a) = &a { let _ = a.SetConnectionTimeout(300); let _ = a.SetTransactionTimeout(300); }
            *u = match a { Some(a) => windows::core::Interface::cast(&a).ok(), None => CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok() };
        }
        let uia = u.as_ref()?;
        let root = uia.ElementFromHandle(tb).ok()?;
        use windows::Win32::System::Variant::*;
        let mut v = VARIANT::default();
        (*v.Anonymous.Anonymous).vt = VT_BSTR;
        (*v.Anonymous.Anonymous).Anonymous.bstrVal = std::mem::ManuallyDrop::new(windows::core::BSTR::from("WidgetsButton"));
        let cond = uia.CreatePropertyCondition(UIA_AutomationIdPropertyId, &v);
        let _ = VariantClear(&mut v);
        let cond = cond.ok()?;
        let e = root.FindFirst(TreeScope_Descendants, &cond).ok()?;
        let r = e.CurrentBoundingRectangle().ok()?;
        (r.right > r.left).then_some(r)
    });
    CACHE.with(|c| *c.borrow_mut() = Some((Instant::now(), tray_left, found)));
    found
}

/// Premultiplied BGRA pixels of the strip.
fn render(items: &[StripItem], widths: &[f32], w: i32, h: i32, s: f32, light: bool) -> Option<Vec<u8>> {
    let fg = if light { 0x14171C } else { 0xFFFFFF };
    let (c, bmp) = gfx::Canvas::offscreen_wh(w as u32, h as u32)?;
    c.begin_transparent();
    // Nearly invisible fill so the whole strip takes clicks (fully transparent pixels pass them through).
    c.fill_a(R::new(0.0, 0.0, w as f32, h as f32), 0.0, 0x000000, 1.0 / 255.0);
    let mut x = EDGE * s;
    let cy = h as f32 / 2.0;
    for (it, iw) in items.iter().zip(widths) {
        c.icon(it.icon, x + GLYPH * s / 2.0, cy, GLYPH * s, fg);
        let tx = x + (GLYPH + GAP) * s;
        let col = if it.color == 0 { fg } else { it.color };
        c.text_left(&it.text, R::new(tx, 0.0, iw - (GLYPH + GAP) * s + 4.0, h as f32), FONT * s, col);
        x += iw + ITEM_GAP * s;
    }
    if !c.end() { return None; }
    drop(c);
    let mut px = vec![0u8; (w * h * 4) as usize];
    unsafe {
        use windows::Win32::Graphics::Imaging::*;
        bmp.CopyPixels(std::ptr::null::<WICRect>(), (w * 4) as u32, &mut px).ok()?;
    }
    Some(px)
}

/// Shows premultiplied BGRA `px` at `rect` with per-pixel alpha.
fn push(hwnd: HWND, px: &[u8], rect: RECT) -> bool {
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: 40, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let ok = match CreateDIBSection(Some(mem), &bi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(dib) if !bits.is_null() => {
                std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len());
                let old = SelectObject(mem, dib.into());
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
                let pos = POINT { x: rect.left, y: rect.top };
                let size = SIZE { cx: w, cy: h };
                let src = POINT::default();
                let r = UpdateLayeredWindow(hwnd, Some(screen), Some(&pos), Some(&size), Some(mem), Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA).is_ok();
                SelectObject(mem, old);
                let _ = DeleteObject(dib.into());
                r
            }
            _ => false,
        };
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Renders a sample strip, checks glyphs and digits sit side by side, writes
    /// %TEMP%\glance-strip.bgra (w,h in the name) for a visual check.
    #[test]
    fn strip_has_glyph_beside_digits() {
        unsafe { let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED); }
        for s in [1.0f32, 1.5] {
            let items = vec![
                StripItem { icon: Icon::Headset, text: "30%".into(), color: 0 },
                StripItem { icon: Icon::Gamepad, text: "95%".into(), color: 0 },
            ];
            let widths: Vec<f32> = items.iter().map(|i| (GLYPH + GAP) * s + gfx::measure_taskbar(&i.text, FONT * s)).collect();
            let w = (widths.iter().sum::<f32>() + ITEM_GAP * s + 2.0 * EDGE * s).ceil() as i32;
            let h = (48.0 * s) as i32;
            let px = render(&items, &widths, w, h, s, false).expect("render");
            let opaque_cols = |x0: f32, x1: f32| (x0 as i32..x1 as i32).filter(|&x| (0..h).any(|y| px[((y * w + x) * 4 + 3) as usize] > 128)).count();
            let g0 = EDGE * s;
            assert!(opaque_cols(g0, g0 + GLYPH * s) > 4, "glyph missing");
            assert!(opaque_cols(g0 + (GLYPH + GAP) * s, g0 + widths[0]) > 6, "digits missing");
            let _ = std::fs::write(std::env::temp_dir().join(format!("glance-strip-{w}x{h}.bgra")), &px);
        }
    }
}

#[cfg(test)]
mod probe {
    /// Lists UI Automation elements of the taskbar (manual: cargo test probe_taskbar -- --nocapture).
    #[test]
    #[ignore]
    fn probe_taskbar() {
        use windows::Win32::System::Com::*;
        use windows::Win32::UI::Accessibility::*;
        use windows::Win32::UI::WindowsAndMessaging::*;
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).unwrap();
            let tb = FindWindowW(windows::core::w!("Shell_TrayWnd"), windows::core::PCWSTR::null()).unwrap();
            let root = uia.ElementFromHandle(tb).unwrap();
            let all = root.FindAll(TreeScope_Descendants, &uia.CreateTrueCondition().unwrap()).unwrap();
            for i in 0..all.Length().unwrap() {
                let e = all.GetElement(i).unwrap();
                let r = e.CurrentBoundingRectangle().unwrap();
                println!("{:?} | {:?} | {:?} | {},{},{},{}", e.CurrentAutomationId().unwrap_or_default(), e.CurrentClassName().unwrap_or_default(), e.CurrentName().unwrap_or_default(), r.left, r.top, r.right, r.bottom);
            }
        }
    }
}
