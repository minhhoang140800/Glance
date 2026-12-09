//! Direct2D / DirectWrite drawing shared by every Glance window, plus the vector icon set.
//! Everything is drawn in DIPs; the render target DPI follows the window's monitor.
use std::cell::RefCell;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, HICON};
use windows_numerics::Vector2;

pub const BG: u32 = 0x14171C;
pub const CARD: u32 = 0x1B1F26;
pub const CARD_HOVER: u32 = 0x232833;
pub const LINE: u32 = 0x2A2F37;
pub const TEXT: u32 = 0xF1F3F6;
pub const MUTED: u32 = 0x8C95A3;
pub const MINT: u32 = 0x72DDB5;
pub const ORANGE: u32 = 0xF5A524;
pub const RED: u32 = 0xE5484D;
/// Faint vertical separator between values (white at about 7% on BG).
pub const SEP: u32 = 0x25282D;
/// Neutral fill of a level meter and its track.
pub const METER: u32 = 0x6B7482;
pub const TRACK: u32 = 0x252A32;

pub fn rgb(c: u32) -> D2D1_COLOR_F { rgba(c, 1.0) }
pub fn rgba(c: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: ((c >> 16) & 0xFF) as f32 / 255.0, g: ((c >> 8) & 0xFF) as f32 / 255.0, b: (c & 0xFF) as f32 / 255.0, a }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct R { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
impl R {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> R { R { x, y, w, h } }
    pub fn d2d(&self) -> D2D_RECT_F { D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h } }
    pub fn contains(&self, px: f32, py: f32) -> bool { px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h }
    pub fn inset(&self, d: f32) -> R { R::new(self.x + d, self.y + d, (self.w - 2.0 * d).max(0.0), (self.h - 2.0 * d).max(0.0)) }
    pub fn cx(&self) -> f32 { self.x + self.w / 2.0 }
    pub fn cy(&self) -> f32 { self.y + self.h / 2.0 }
    pub fn right(&self) -> f32 { self.x + self.w }
    pub fn bottom(&self) -> f32 { self.y + self.h }
}

pub struct Factories {
    pub d2d: ID2D1Factory,
    pub dw: IDWriteFactory,
    pub wic: IWICImagingFactory,
    round: ID2D1StrokeStyle,
    sized_formats: RefCell<Vec<((u32, bool), IDWriteTextFormat)>>,
}

thread_local! {
    static FACTORIES: RefCell<Option<std::rc::Rc<Factories>>> = const { RefCell::new(None) };
}

pub fn factories() -> std::rc::Rc<Factories> {
    FACTORIES.with(|f| {
        if let Some(x) = f.borrow().as_ref() { return x.clone(); }
        let made = unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).expect("Direct2D");
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).expect("DirectWrite");
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).expect("WIC");
            let props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND, miterLimit: 10.0, dashStyle: D2D1_DASH_STYLE_SOLID, dashOffset: 0.0,
            };
            let round = d2d.CreateStrokeStyle(&props, None).expect("stroke");
            std::rc::Rc::new(Factories { d2d, dw, wic, round, sized_formats: RefCell::new(Vec::new()) })
        };
        *f.borrow_mut() = Some(made.clone());
        made
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Font { Value, ValueSmall, Label, Small, Title, Tiny, Big }

pub struct Canvas {
    pub rt: ID2D1RenderTarget,
    hwnd_rt: Option<ID2D1HwndRenderTarget>,
    brush: ID2D1SolidColorBrush,
    formats: Vec<(Font, IDWriteTextFormat)>,
    pub dpi: f32,
    hwnd: HWND,
    f: std::rc::Rc<Factories>,
}

fn make_format(dw: &IDWriteFactory, font: Font) -> IDWriteTextFormat {
    let (size, weight) = match font {
        Font::Value => (17.0, DWRITE_FONT_WEIGHT_SEMI_BOLD),
        Font::ValueSmall => (13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD),
        Font::Label => (13.0, DWRITE_FONT_WEIGHT_NORMAL),
        Font::Small => (12.0, DWRITE_FONT_WEIGHT_NORMAL),
        Font::Title => (16.0, DWRITE_FONT_WEIGHT_SEMI_BOLD),
        Font::Tiny => (11.0, DWRITE_FONT_WEIGHT_NORMAL),
        Font::Big => (22.0, DWRITE_FONT_WEIGHT_SEMI_BOLD),
    };
    unsafe {
        let tf = dw
            .CreateTextFormat(w!("Segoe UI Variable Text"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))
            .or_else(|_| dw.CreateTextFormat(w!("Segoe UI"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us")))
            .expect("text format");
        let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
        if let Ok(sign) = dw.CreateEllipsisTrimmingSign(&tf) { let _ = tf.SetTrimming(&trim, &sign); }
        tf
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align { Left, Center, Right }

impl Canvas {
    pub fn new(hwnd: HWND) -> Option<Canvas> {
        let f = factories();
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let dpi = GetDpiForWindow(hwnd).max(96) as f32;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                // Software: small windows render fast on the CPU and the GPU driver (~35 MB) never loads.
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: dpi, dpiY: dpi, usage: D2D1_RENDER_TARGET_USAGE_NONE, minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let hprops = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U { width: (rc.right - rc.left).max(1) as u32, height: (rc.bottom - rc.top).max(1) as u32 },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let hrt = f.d2d.CreateHwndRenderTarget(&props, &hprops).ok()?;
            hrt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = hrt.CreateSolidColorBrush(&rgb(TEXT), None).ok()?;
            let rt: ID2D1RenderTarget = hrt.clone().into();
            Some(Canvas { rt, hwnd_rt: Some(hrt), brush, formats: Vec::new(), dpi, hwnd, f })
        }
    }

    /// Off-screen canvas over a WIC bitmap (1 DIP = 1 px), e.g. for tray icons.
    pub fn offscreen(size: u32) -> Option<(Canvas, IWICBitmap)> { Self::offscreen_wh(size, size) }

    /// Transparent off-screen canvas of `w` x `h` px (premultiplied BGRA).
    pub fn offscreen_wh(width: u32, height: u32) -> Option<(Canvas, IWICBitmap)> {
        let f = factories();
        unsafe {
            let bmp = f.wic.CreateBitmap(width.max(1), height.max(1), &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).ok()?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0, dpiY: 96.0, usage: D2D1_RENDER_TARGET_USAGE_NONE, minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt = f.d2d.CreateWicBitmapRenderTarget(&bmp, &props).ok()?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = rt.CreateSolidColorBrush(&rgb(TEXT), None).ok()?;
            Some((Canvas { rt, hwnd_rt: None, brush, formats: Vec::new(), dpi: 96.0, hwnd: HWND::default(), f }, bmp))
        }
    }

    /// Clears to transparent (off-screen use).
    pub fn begin_transparent(&self) {
        unsafe {
            self.rt.BeginDraw();
            self.rt.Clear(Some(&rgba(0, 0.0)));
        }
    }

    /// Bold centred text with an explicit pixel size (tray digits).
    pub fn text_sized(&self, s: &str, r: R, size: f32, c: u32) {
        unsafe {
            let Some(tf) = self.f.cached_text_format(size, true) else { return };
            let w: Vec<u16> = s.encode_utf16().collect();
            self.rt.DrawText(&w, &tf, &r.d2d(), self.b(c, 1.0), D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_GDI_NATURAL);
        }
    }

    /// Left-aligned, vertically centred text in the taskbar font (Segoe UI, `size` px).
    pub fn text_left(&self, s: &str, r: R, size: f32, c: u32) {
        unsafe {
            let Some(tf) = self.f.cached_text_format(size, false) else { return };
            let w: Vec<u16> = s.encode_utf16().collect();
            self.rt.DrawText(&w, &tf, &r.d2d(), self.b(c, 1.0), D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_GDI_NATURAL);
        }
    }

    /// Call on WM_SIZE / WM_DPICHANGED.
    pub fn resize(&mut self) {
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut rc);
            let dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
            self.dpi = dpi;
            self.rt.SetDpi(dpi, dpi);
            let Some(hrt) = &self.hwnd_rt else { return };
            let _ = hrt.Resize(&D2D_SIZE_U { width: (rc.right - rc.left).max(1) as u32, height: (rc.bottom - rc.top).max(1) as u32 });
        }
    }

    pub fn scale(&self) -> f32 { self.dpi / 96.0 }

    fn format(&mut self, font: Font) -> IDWriteTextFormat {
        if let Some((_, f)) = self.formats.iter().find(|(k, _)| *k == font) { return f.clone(); }
        let f = make_format(&self.f.dw, font);
        self.formats.push((font, f.clone()));
        f
    }

    pub fn begin(&self, bg: u32) {
        unsafe {
            self.rt.BeginDraw();
            self.rt.SetTransform(&windows_numerics::Matrix3x2::identity());
            self.rt.Clear(Some(&rgb(bg)));
        }
    }
    /// Returns false when the target was lost and must be recreated.
    pub fn end(&self) -> bool {
        unsafe { self.rt.EndDraw(None, None).is_ok() }
    }

    fn b(&self, c: u32, a: f32) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&rgba(c, a)); }
        &self.brush
    }

    pub fn fill(&self, r: R, radius: f32, c: u32) { self.fill_a(r, radius, c, 1.0) }
    pub fn fill_a(&self, r: R, radius: f32, c: u32, a: f32) {
        unsafe {
            if radius > 0.0 {
                self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, self.b(c, a));
            } else {
                self.rt.FillRectangle(&r.d2d(), self.b(c, a));
            }
        }
    }
    pub fn stroke(&self, r: R, radius: f32, c: u32, width: f32) {
        unsafe {
            let rr = D2D1_ROUNDED_RECT { rect: r.inset(width / 2.0).d2d(), radiusX: radius, radiusY: radius };
            self.rt.DrawRoundedRectangle(&rr, self.b(c, 1.0), width, &self.f.round);
        }
    }
    pub fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: u32, width: f32) {
        unsafe { self.rt.DrawLine(Vector2 { x: x0, y: y0 }, Vector2 { x: x1, y: y1 }, self.b(c, 1.0), width, &self.f.round); }
    }
    pub fn circle(&self, cx: f32, cy: f32, rad: f32, c: u32, width: f32, filled: bool) {
        unsafe {
            let e = D2D1_ELLIPSE { point: Vector2 { x: cx, y: cy }, radiusX: rad, radiusY: rad };
            if filled { self.rt.FillEllipse(&e, self.b(c, 1.0)); } else { self.rt.DrawEllipse(&e, self.b(c, 1.0), width, &self.f.round); }
        }
    }
    /// Polyline / polygon through points (in DIPs).
    pub fn path(&self, pts: &[(f32, f32)], closed: bool, filled: bool, c: u32, width: f32) {
        if pts.len() < 2 { return; }
        unsafe {
            let Ok(geo) = self.f.d2d.CreatePathGeometry() else { return };
            let Ok(sink) = geo.Open() else { return };
            sink.BeginFigure(Vector2 { x: pts[0].0, y: pts[0].1 }, if filled { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW });
            for p in &pts[1..] { sink.AddLine(Vector2 { x: p.0, y: p.1 }); }
            sink.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
            let _ = sink.Close();
            if filled { self.rt.FillGeometry(&geo, self.b(c, 1.0), None); } else { self.rt.DrawGeometry(&geo, self.b(c, 1.0), width, &self.f.round); }
        }
    }
    /// Circular arc from angle a0 to a1 (degrees, 0 = right, clockwise).
    pub fn arc(&self, cx: f32, cy: f32, rad: f32, a0: f32, a1: f32, c: u32, width: f32) {
        let p = |a: f32| { let t = a.to_radians(); Vector2 { x: cx + rad * t.cos(), y: cy + rad * t.sin() } };
        unsafe {
            let Ok(geo) = self.f.d2d.CreatePathGeometry() else { return };
            let Ok(sink) = geo.Open() else { return };
            sink.BeginFigure(p(a0), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: p(a1), size: D2D_SIZE_F { width: rad, height: rad }, rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if (a1 - a0).abs() > 180.0 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            let _ = sink.Close();
            self.rt.DrawGeometry(&geo, self.b(c, 1.0), width, &self.f.round);
        }
    }

    pub fn text(&mut self, s: &str, r: R, font: Font, c: u32, align: Align) {
        let tf = self.format(font);
        let w: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let _ = tf.SetTextAlignment(match align { Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING, Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER, Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING });
            self.rt.DrawText(&w, &tf, &r.d2d(), self.b(c, 1.0), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    pub fn measure(&mut self, s: &str, font: Font) -> f32 {
        let tf = self.format(font);
        measure_with(&self.f.dw, &tf, s)
    }

    pub fn push_clip(&self, r: R) { unsafe { self.rt.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); } }
    pub fn pop_clip(&self) { unsafe { self.rt.PopAxisAlignedClip(); } }

    /// Draws an HICON (e.g. an app's icon) scaled into `r`.
    pub fn draw_hicon(&self, icon: HICON, r: R) {
        unsafe {
            let Ok(wb) = self.f.wic.CreateBitmapFromHICON(icon) else { return };
            let Ok(conv) = self.f.wic.CreateFormatConverter() else { return };
            if conv.Initialize(&wb, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut).is_err() { return; }
            if let Ok(bmp) = self.rt.CreateBitmapFromWicBitmap(&conv, None) {
                self.rt.DrawBitmap(&bmp, Some(&r.d2d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            }
        }
    }

    /// Draws an image file (snippet preview) into `r`, keeping its aspect ratio.
    pub fn draw_image_file(&self, path: &str, r: R) -> bool {
        unsafe {
            let wpath: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
            let Ok(dec) = self.f.wic.CreateDecoderFromFilename(PCWSTR(wpath.as_ptr()), None, windows::Win32::Foundation::GENERIC_READ, WICDecodeMetadataCacheOnDemand) else { return false };
            let Ok(frame) = dec.GetFrame(0) else { return false };
            let Ok(conv) = self.f.wic.CreateFormatConverter() else { return false };
            if conv.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut).is_err() { return false; }
            let Ok(bmp) = self.rt.CreateBitmapFromWicBitmap(&conv, None) else { return false };
            let sz = bmp.GetSize();
            let k = (r.w / sz.width).min(r.h / sz.height);
            let (w, h) = (sz.width * k, sz.height * k);
            let dst = R::new(r.cx() - w / 2.0, r.cy() - h / 2.0, w, h);
            self.rt.DrawBitmap(&bmp, Some(&dst.d2d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            true
        }
    }
}

pub fn measure_with(dw: &IDWriteFactory, tf: &IDWriteTextFormat, s: &str) -> f32 {
    let w: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        let Ok(layout) = dw.CreateTextLayout(&w, tf, 4000.0, 100.0) else { return s.len() as f32 * 7.0 };
        let mut m = DWRITE_TEXT_METRICS::default();
        let _ = layout.GetMetrics(&mut m);
        m.widthIncludingTrailingWhitespace
    }
}

impl Factories {
    fn cached_text_format(&self, size: f32, bold_centered: bool) -> Option<IDWriteTextFormat> {
        let key = (size.to_bits(), bold_centered);
        if let Some((_, tf)) = self.sized_formats.borrow().iter().find(|(k, _)| *k == key) {
            return Some(tf.clone());
        }
        let tf = unsafe {
            let weight = if bold_centered { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
            let align = if bold_centered { DWRITE_TEXT_ALIGNMENT_CENTER } else { DWRITE_TEXT_ALIGNMENT_LEADING };
            let tf = self.dw.CreateTextFormat(w!("Segoe UI"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us")).ok()?;
            let _ = tf.SetTextAlignment(align);
            let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            tf
        };
        self.sized_formats.borrow_mut().push((key, tf.clone()));
        Some(tf)
    }
}

fn taskbar_format(dw: &IDWriteFactory, size: f32) -> Option<IDWriteTextFormat> {
    unsafe {
        let tf = dw.CreateTextFormat(w!("Segoe UI"), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us")).ok()?;
        let _ = tf.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        Some(tf)
    }
}

/// Width of `s` drawn with [`Canvas::text_left`] at `size` px.
pub fn measure_taskbar(s: &str, size: f32) -> f32 {
    let f = factories();
    match taskbar_format(&f.dw, size) { Some(tf) => measure_with(&f.dw, &tf, s), None => s.len() as f32 * size * 0.55 }
}

/// Measures text without a window (layout before the window exists).
pub fn measure(s: &str, font: Font) -> f32 {
    let f = factories();
    let tf = make_format(&f.dw, font);
    measure_with(&f.dw, &tf, s)
}



// ---------------------------------------------------------------- icons

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Cpu, Ram, Gpu, Thermo, Mouse, Keyboard, Headset, Gamepad, Phone, Speaker, Mic, Device,
    Folder, Apps, Mute, Volume, PlayPause, Next, Capture, Text, Image, Pin, PinFilled, Collapse, Expand,
    Gear, Close, Plus, Up, Down, Trash, Check, Bolt, Battery, Update, Logo, Qr,
}

/// Device icons the user can pick from (kind names).
pub const DEVICE_ICONS: [&str; 8] = ["mouse", "keyboard", "headset", "gamepad", "phone", "speaker", "microphone", "other"];

impl Icon {
    pub fn for_kind(kind: &str) -> Icon {
        match kind {
            "mouse" => Icon::Mouse,
            "keyboard" => Icon::Keyboard,
            "headset" => Icon::Headset,
            "gamepad" => Icon::Gamepad,
            "phone" => Icon::Phone,
            "speaker" => Icon::Speaker,
            "microphone" => Icon::Mic,
            _ => Icon::Device,
        }
    }
}

impl Canvas {
    /// Draws `icon` centred at (cx, cy) inside a box of `s` DIPs (designed on a 24 grid).
    pub fn icon(&self, icon: Icon, cx: f32, cy: f32, s: f32, c: u32) {
        let k = s / 24.0;
        let x = |v: f32| cx + (v - 12.0) * k;
        let y = |v: f32| cy + (v - 12.0) * k;
        let w = 1.6 * k.max(0.75);
        let rr = |x0: f32, y0: f32, x1: f32, y1: f32, rad: f32| R::new(x(x0), y(y0), (x1 - x0) * k, (y1 - y0) * k).inset(0.0).with_radius(rad * k);
        let st = |r: (R, f32)| self.stroke_exact(r.0, r.1, c, w);
        let ln = |x0: f32, y0: f32, x1: f32, y1: f32| self.line(x(x0), y(y0), x(x1), y(y1), c, w);
        let pl = |pts: &[(f32, f32)], closed: bool, filled: bool| {
            let v: Vec<(f32, f32)> = pts.iter().map(|p| (x(p.0), y(p.1))).collect();
            self.path(&v, closed, filled, c, w);
        };
        match icon {
            Icon::Cpu => {
                st(rr(6.0, 6.0, 18.0, 18.0, 2.0));
                st(rr(9.5, 9.5, 14.5, 14.5, 1.0));
                for i in [9.0, 12.0, 15.0] {
                    ln(i, 3.0, i, 6.0); ln(i, 18.0, i, 21.0); ln(3.0, i, 6.0, i); ln(18.0, i, 21.0, i);
                }
            }
            Icon::Ram => {
                st(rr(2.5, 7.0, 21.5, 15.5, 1.5));
                for i in [6.0, 10.0, 14.0] { st(rr(i, 9.5, i + 2.5, 12.5, 0.5)); }
                for i in [5.0, 8.0, 11.0, 14.0, 17.0, 19.5] { ln(i, 15.5, i, 18.0); }
            }
            Icon::Gpu => {
                st(rr(2.5, 6.0, 21.5, 17.5, 2.0));
                self.circle(x(14.0), y(11.75), 3.4 * k, c, w, false);
                ln(12.0, 9.8, 16.0, 13.7); ln(16.0, 9.8, 12.0, 13.7);
                ln(5.5, 9.0, 5.5, 14.5);
                ln(5.0, 17.5, 5.0, 20.0);
            }
            Icon::Thermo => {
                st(rr(10.0, 3.0, 14.0, 15.0, 2.0));
                self.circle(x(12.0), y(17.5), 3.5 * k, c, w, false);
                ln(12.0, 8.0, 12.0, 16.0);
                ln(16.0, 6.0, 18.5, 6.0); ln(16.0, 9.0, 18.5, 9.0); ln(16.0, 12.0, 18.5, 12.0);
            }
            Icon::Mouse => {
                st(rr(6.5, 3.0, 17.5, 21.0, 5.5));
                ln(12.0, 6.5, 12.0, 9.5);
            }
            Icon::Keyboard => {
                st(rr(2.5, 6.5, 21.5, 17.5, 2.0));
                for (i, cx_) in [6.0, 9.0, 12.0, 15.0, 18.0].iter().enumerate() {
                    let _ = i;
                    self.circle(x(*cx_), y(10.0), 0.55 * k + w / 2.0, c, w, true);
                }
                ln(7.5, 14.0, 16.5, 14.0);
            }
            Icon::Headset => {
                self.arc(x(12.0), y(13.0), 8.0 * k, 180.0, 360.0, c, w);
                st(rr(3.5, 13.0, 7.5, 20.0, 1.5));
                st(rr(16.5, 13.0, 20.5, 20.0, 1.5));
            }
            Icon::Gamepad => {
                pl(&[(7.0, 7.0), (17.0, 7.0), (20.0, 9.0), (21.5, 16.0), (19.5, 18.5), (17.0, 17.0), (15.0, 15.0), (9.0, 15.0), (7.0, 17.0), (4.5, 18.5), (2.5, 16.0), (4.0, 9.0)], true, false);
                ln(6.5, 11.0, 9.5, 11.0); ln(8.0, 9.5, 8.0, 12.5);
                self.circle(x(15.5), y(10.0), 0.9 * k, c, w, true);
                self.circle(x(17.5), y(12.0), 0.9 * k, c, w, true);
            }
            Icon::Phone => { st(rr(7.0, 2.5, 17.0, 21.5, 2.5)); ln(10.5, 18.5, 13.5, 18.5); }
            Icon::Speaker => { st(rr(6.0, 2.5, 18.0, 21.5, 2.5)); self.circle(x(12.0), y(14.5), 3.5 * k, c, w, false); self.circle(x(12.0), y(7.0), 1.0 * k, c, w, true); }
            Icon::Mic => { st(rr(9.0, 3.0, 15.0, 14.0, 3.0)); self.arc(x(12.0), y(11.0), 6.0 * k, 0.0, 180.0, c, w); ln(12.0, 17.0, 12.0, 21.0); }
            Icon::Device | Icon::Battery => {
                st(rr(3.0, 7.5, 19.0, 16.5, 2.0));
                st(rr(19.0, 10.0, 21.0, 14.0, 0.8));
            }
            Icon::Folder => {
                pl(&[(3.0, 6.5), (9.0, 6.5), (11.0, 8.5), (21.0, 8.5), (21.0, 18.5), (3.0, 18.5)], true, false);
                ln(3.0, 11.0, 21.0, 11.0);
            }
            Icon::Apps => {
                st(rr(4.0, 4.0, 10.5, 10.5, 1.5)); st(rr(13.5, 4.0, 20.0, 10.5, 1.5));
                st(rr(4.0, 13.5, 10.5, 20.0, 1.5)); st(rr(13.5, 13.5, 20.0, 20.0, 1.5));
            }
            Icon::Mute | Icon::Volume => {
                pl(&[(3.5, 9.5), (7.0, 9.5), (11.5, 5.5), (11.5, 18.5), (7.0, 14.5), (3.5, 14.5)], true, false);
                if icon == Icon::Mute { ln(15.0, 9.5, 20.0, 14.5); ln(20.0, 9.5, 15.0, 14.5); } else { self.arc(x(12.0), y(12.0), 5.5 * k, -45.0, 45.0, c, w); self.arc(x(12.0), y(12.0), 9.0 * k, -45.0, 45.0, c, w); }
            }
            Icon::PlayPause => {
                pl(&[(4.0, 6.0), (12.0, 12.0), (4.0, 18.0)], true, true);
                ln(15.5, 6.5, 15.5, 17.5); ln(19.5, 6.5, 19.5, 17.5);
            }
            Icon::Next => {
                pl(&[(5.0, 6.0), (14.5, 12.0), (5.0, 18.0)], true, false);
                ln(18.5, 6.0, 18.5, 18.0);
            }
            Icon::Capture => {
                ln(4.0, 9.0, 4.0, 4.0); ln(4.0, 4.0, 9.0, 4.0);
                ln(15.0, 4.0, 20.0, 4.0); ln(20.0, 4.0, 20.0, 9.0);
                ln(20.0, 15.0, 20.0, 20.0); ln(20.0, 20.0, 15.0, 20.0);
                ln(9.0, 20.0, 4.0, 20.0); ln(4.0, 20.0, 4.0, 15.0);
            }
            Icon::Text => {
                st(rr(4.0, 3.5, 20.0, 20.5, 2.5));
                ln(8.0, 8.0, 16.0, 8.0); ln(12.0, 8.0, 12.0, 16.5);
            }
            Icon::Image => {
                st(rr(3.5, 4.5, 20.5, 19.5, 2.5));
                self.circle(x(9.0), y(9.5), 1.6 * k, c, w, false);
                pl(&[(3.5, 17.0), (9.5, 12.5), (13.0, 15.5), (16.0, 13.0), (20.5, 16.5)], false, false);
            }
            Icon::Pin | Icon::PinFilled => {
                pl(&[(14.5, 3.5), (20.5, 9.5), (17.0, 11.0), (13.5, 14.5), (13.0, 18.5), (5.5, 11.0), (9.5, 10.5), (13.0, 7.0)], true, icon == Icon::PinFilled);
                if icon == Icon::PinFilled { pl(&[(14.5, 3.5), (20.5, 9.5), (17.0, 11.0), (13.5, 14.5), (13.0, 18.5), (5.5, 11.0), (9.5, 10.5), (13.0, 7.0)], true, false); }
                ln(9.0, 15.0, 4.0, 20.0);
            }
            Icon::Collapse => pl(&[(6.0, 9.5), (12.0, 15.5), (18.0, 9.5)], false, false),
            Icon::Expand => { ln(7.0, 17.0, 17.0, 7.0); pl(&[(9.5, 7.0), (17.0, 7.0), (17.0, 14.5)], false, false); }
            Icon::Gear => {
                self.circle(x(12.0), y(12.0), 3.0 * k, c, w, false);
                let mut pts = Vec::new();
                for i in 0..16 {
                    let a = (i as f32) * std::f32::consts::PI / 8.0 + std::f32::consts::PI / 16.0;
                    let rad = if (i / 1) % 2 == 0 { 8.8 } else { 6.6 };
                    let a2 = a + std::f32::consts::PI / 8.0;
                    pts.push((12.0 + rad * a.cos(), 12.0 + rad * a.sin()));
                    pts.push((12.0 + rad * a2.cos(), 12.0 + rad * a2.sin()));
                }
                pl(&pts, true, false);
            }
            Icon::Close => { ln(6.5, 6.5, 17.5, 17.5); ln(17.5, 6.5, 6.5, 17.5); }
            Icon::Plus => { ln(12.0, 5.0, 12.0, 19.0); ln(5.0, 12.0, 19.0, 12.0); }
            Icon::Up => pl(&[(6.0, 14.5), (12.0, 8.5), (18.0, 14.5)], false, false),
            Icon::Down => pl(&[(6.0, 9.5), (12.0, 15.5), (18.0, 9.5)], false, false),
            Icon::Trash => {
                ln(4.0, 6.5, 20.0, 6.5);
                pl(&[(6.0, 6.5), (7.0, 20.0), (17.0, 20.0), (18.0, 6.5)], false, false);
                pl(&[(9.0, 6.5), (9.5, 3.5), (14.5, 3.5), (15.0, 6.5)], false, false);
            }
            Icon::Check => pl(&[(5.0, 12.5), (10.0, 17.5), (19.0, 7.0)], false, false),
            Icon::Bolt => pl(&[(13.5, 2.5), (6.0, 13.5), (11.5, 13.5), (10.0, 21.5), (18.0, 10.0), (12.5, 10.0)], true, true),
            Icon::Update => {
                self.arc(x(12.0), y(12.0), 7.5 * k, 200.0, 470.0, c, w);
                pl(&[(4.5, 5.0), (4.5, 9.5), (9.0, 9.5)], false, false);
            }
            Icon::Logo => self.logo(cx, cy, s),
            Icon::Qr => {
                st(rr(4.0, 4.0, 10.5, 10.5, 1.5));
                st(rr(13.5, 4.0, 20.0, 10.5, 1.5));
                st(rr(4.0, 13.5, 10.5, 20.0, 1.5));
                for (bx, by) in [(6.25, 6.25), (15.75, 6.25), (6.25, 15.75), (13.5, 13.5), (17.5, 13.5), (13.5, 17.5), (17.5, 17.5), (15.5, 15.5)] {
                    self.fill(R::new(x(bx), y(by), 2.5 * k, 2.5 * k), 0.0, c);
                }
            }
        }
    }

    /// Rounded-rect stroke where `r.w/h` are exact (no inset).
    fn stroke_exact(&self, r: R, radius: f32, c: u32, width: f32) {
        unsafe {
            let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
            self.rt.DrawRoundedRectangle(&rr, self.b(c, 1.0), width, &self.f.round);
        }
    }

    /// Glance mark (assets/logo-mark.svg): a chamfered "G" frame with a mint readout bar.
    pub fn logo(&self, cx: f32, cy: f32, s: f32) {
        const G: [(f32, f32); 20] = [(64.0, 32.0), (192.0, 32.0), (224.0, 64.0), (224.0, 80.0), (192.0, 80.0), (176.0, 64.0), (80.0, 64.0), (64.0, 80.0), (64.0, 176.0), (80.0, 192.0),
            (176.0, 192.0), (192.0, 176.0), (192.0, 160.0), (224.0, 160.0), (224.0, 192.0), (192.0, 224.0), (64.0, 224.0), (32.0, 192.0), (32.0, 64.0), (64.0, 32.0)];
        let k = s / 256.0;
        let pts: Vec<(f32, f32)> = G.iter().map(|(x, y)| (cx + (x - 128.0) * k, cy + (y - 128.0) * k)).collect();
        self.path(&pts, true, true, TEXT, 0.0);
        self.fill(R::new(cx, cy - 16.0 * k, 96.0 * k, 32.0 * k), 0.0, MINT);
    }
}

trait WithRadius { fn with_radius(self, r: f32) -> (R, f32); }
impl WithRadius for R { fn with_radius(self, r: f32) -> (R, f32) { (self, r) } }
