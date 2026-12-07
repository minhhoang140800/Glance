use windows::{
    core::{w, Result},
    Win32::{
        Foundation::HWND,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::*,
        },
    },
};

use crate::geometry::{handles, Layout, Point, Rect, COLORS};

const PANEL: u32 = 0x14171C;
const BORDER: u32 = 0x2A2F37;
const INK: u32 = 0xF1F3F6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Pen,
    Line,
    Arrow,
    Rectangle,
    Text,
    Redact,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Tool(Tool),
    Color,
    Undo,
    Text,
    Qr,
    Copy,
    Save,
    Close,
}

pub const TOOLS: [Button; 8] = [
    Button::Tool(Tool::Pen),
    Button::Tool(Tool::Line),
    Button::Tool(Tool::Arrow),
    Button::Tool(Tool::Rectangle),
    Button::Tool(Tool::Text),
    Button::Tool(Tool::Redact),
    Button::Color,
    Button::Undo,
];

/// Action bar buttons (Copy text between Save and Close); the QR button sits left of Copy while the region holds a readable QR code.
pub fn actions(qr: bool) -> &'static [Button] {
    const PLAIN: [Button; 4] = [Button::Copy, Button::Save, Button::Text, Button::Close];
    const WITH_QR: [Button; 5] = [Button::Qr, Button::Copy, Button::Save, Button::Text, Button::Close];
    if qr { &WITH_QR } else { &PLAIN }
}

impl Button {
    fn tooltip(self) -> &'static str {
        match self {
            Self::Tool(Tool::Pen) => "Pen (P)",
            Self::Tool(Tool::Line) => "Line (L)",
            Self::Tool(Tool::Arrow) => "Arrow (A)",
            Self::Tool(Tool::Rectangle) => "Rectangle (R)",
            Self::Tool(Tool::Text) => "Text (T)",
            Self::Tool(Tool::Redact) => "Redact (X)",
            Self::Color => "Color",
            Self::Undo => "Undo (Ctrl+Z)",
            Self::Qr => "Copy QR content (Q)",
            Self::Text => "Copy text (O)",
            Self::Copy => "Copy (Ctrl+C)",
            Self::Save => "Save (Ctrl+S)",
            Self::Close => "Close (Esc)",
        }
    }
}

pub enum Shape {
    Pen(Vec<Point>),
    Line(Point, Point),
    Arrow(Point, Point),
    Rectangle(Rect),
    Text(Point, Vec<u16>),
    Redact(Rect),
}

pub struct Mark {
    pub color: u32,
    pub shape: Shape,
}

pub struct Graphics {
    pub d2d: ID2D1Factory,
    write: IDWriteFactory,
}

impl Graphics {
    pub fn new() -> Result<Self> {
        unsafe {
            Ok(Self {
                d2d: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                write: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
            })
        }
    }

    pub fn fonts(&self, scale: f32) -> Result<Fonts> {
        unsafe {
            let text = self.format(16.0 * scale, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            text.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let label = self.format(13.0 * scale, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            label.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            label.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            label.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            Ok(Fonts { text, label })
        }
    }

    unsafe fn format(&self, size: f32, weight: DWRITE_FONT_WEIGHT) -> Result<IDWriteTextFormat> {
        self.write.CreateTextFormat(
            w!("Segoe UI"),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("en-US"),
        )
    }

    pub fn text_bounds(&self, fonts: &Fonts, origin: Point, units: &[u16]) -> Rect {
        let mut preview = units.to_vec();
        preview.push(0x258F);
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            if let Ok(layout) = self
                .write
                .CreateTextLayout(&preview, &fonts.text, 32768.0, 32768.0)
            {
                let _ = layout.GetMetrics(&mut metrics);
            }
        }
        Rect::at(
            origin.x,
            origin.y,
            metrics.widthIncludingTrailingWhitespace.ceil() as i32,
            metrics.height.ceil() as i32,
        )
    }
}

pub struct Fonts {
    text: IDWriteTextFormat,
    label: IDWriteTextFormat,
}

pub fn target_properties(alpha: D2D1_ALPHA_MODE) -> D2D1_RENDER_TARGET_PROPERTIES {
    D2D1_RENDER_TARGET_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: alpha,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    }
}

pub fn bitmap(target: &ID2D1RenderTarget, area: Rect, pixels: &[u8]) -> Result<ID2D1Bitmap> {
    unsafe {
        target.CreateBitmap(
            pixel_size(area),
            Some(pixels.as_ptr().cast()),
            area.width() as u32 * 4,
            &D2D1_BITMAP_PROPERTIES {
                pixelFormat: target_properties(D2D1_ALPHA_MODE_IGNORE).pixelFormat,
                dpiX: 96.0,
                dpiY: 96.0,
            },
        )
    }
}

fn pixel_size(area: Rect) -> D2D_SIZE_U {
    D2D_SIZE_U {
        width: area.width() as u32,
        height: area.height() as u32,
    }
}

pub struct Surface {
    pub target: ID2D1HwndRenderTarget,
    background: ID2D1Bitmap,
}

impl Surface {
    pub fn new(graphics: &Graphics, window: HWND, area: Rect, pixels: &[u8]) -> Result<Self> {
        unsafe {
            let target = graphics.d2d.CreateHwndRenderTarget(
                &target_properties(D2D1_ALPHA_MODE_IGNORE),
                &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd: window,
                    pixelSize: pixel_size(area),
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                },
            )?;
            let background = bitmap(&target, area, pixels)?;
            Ok(Self { target, background })
        }
    }

    pub fn paint(
        &self,
        screen: Rect,
        fonts: &Fonts,
        scale: f32,
        view: Option<View<'_>>,
    ) -> Result<()> {
        let canvas = Canvas::new(&self.target, fonts, scale)?;
        unsafe {
            self.target.BeginDraw();
            canvas.image(&self.background, screen);
            match view {
                Some(view) if !view.region.empty() => canvas.selection(screen, view),
                _ => canvas.fill(screen, 0, 0.45),
            }
            self.target.EndDraw(None, None)
        }
    }
}

pub struct View<'a> {
    pub region: Rect,
    pub marks: &'a [Mark],
    pub pending: Option<&'a Mark>,
    pub typing: bool,
    pub layout: Option<&'a Layout>,
    pub accent: u32,
    pub color: u32,
    pub tool: Option<Tool>,
    pub palette: bool,
    pub hot: Option<(Button, Rect)>,
    pub tooltip: bool,
    /// The region holds a readable QR code (shows the QR action).
    pub qr: bool,
    /// Replaces the size label (QR scan status).
    pub label: Option<&'a str>,
}

pub struct Canvas<'a> {
    target: &'a ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
    fonts: &'a Fonts,
    scale: f32,
}

impl<'a> Canvas<'a> {
    pub fn new(target: &'a ID2D1RenderTarget, fonts: &'a Fonts, scale: f32) -> Result<Self> {
        let brush = unsafe { target.CreateSolidColorBrush(&rgb(0, 1.0), None)? };
        unsafe { target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE) };
        Ok(Self {
            target,
            brush,
            fonts,
            scale,
        })
    }

    pub fn image(&self, bitmap: &ID2D1Bitmap, area: Rect) {
        unsafe {
            self.target.DrawBitmap(
                bitmap,
                Some(&rect(area)),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                None,
            );
        }
    }

    pub fn marks(&self, marks: &[Mark], pending: Option<&Mark>, offset: Point, typing: bool) {
        for mark in marks {
            self.mark(mark, offset, false);
        }
        if let Some(mark) = pending {
            self.mark(mark, offset, typing);
        }
    }

    fn mark(&self, mark: &Mark, offset: Point, caret: bool) {
        let at = |p: Point| p.offset(offset.x, offset.y);
        let stroke = 3.0 * self.scale;
        self.color(mark.color, 1.0);
        let line = |a, b| self.line(a, b, stroke);
        match &mark.shape {
            Shape::Pen(points) => {
                for &point in points {
                    self.circle(at(point), stroke * 0.5);
                }
                for pair in points.windows(2) {
                    line(at(pair[0]), at(pair[1]));
                }
            }
            Shape::Line(a, b) => line(at(*a), at(*b)),
            Shape::Arrow(a, b) => {
                let (a, b) = (at(*a), at(*b));
                line(a, b);
                let dx = (b.x - a.x) as f32;
                let dy = (b.y - a.y) as f32;
                let length = dx.hypot(dy);
                if length > 0.0 {
                    let head = (13.0 * self.scale).min(length * 0.55);
                    for sign in [-1.0, 1.0] {
                        let x = b.x as f32 - head * (dx + sign * dy * 0.55) / length;
                        let y = b.y as f32 - head * (dy - sign * dx * 0.55) / length;
                        self.segment((b.x as f32, b.y as f32), (x, y), stroke);
                    }
                }
            }
            Shape::Rectangle(r) => {
                let r = r.offset(offset.x, offset.y);
                if !r.empty() {
                    unsafe {
                        self.target
                            .DrawRectangle(&rect(r), &self.brush, stroke, None)
                    };
                }
            }
            Shape::Text(origin, units) => {
                let origin = at(*origin);
                let box_rect = Rect::at(origin.x, origin.y, 32768, 32768);
                if caret {
                    let mut preview = units.clone();
                    preview.push(0x258F);
                    self.text(&preview, &self.fonts.text, box_rect);
                } else if !units.is_empty() {
                    self.text(units, &self.fonts.text, box_rect);
                }
            }
            Shape::Redact(_) => {}
        }
    }

    fn selection(&self, screen: Rect, view: View<'_>) {
        let r = view.region;
        for shade in [
            Rect::new(screen.left, screen.top, screen.right, r.top),
            Rect::new(screen.left, r.bottom, screen.right, screen.bottom),
            Rect::new(screen.left, r.top, r.left, r.bottom),
            Rect::new(r.right, r.top, screen.right, r.bottom),
        ] {
            self.fill(shade, 0, 0.45);
        }
        unsafe {
            self.target
                .PushAxisAlignedClip(&rect(r), D2D1_ANTIALIAS_MODE_ALIASED)
        };
        self.marks(view.marks, view.pending, Point::default(), view.typing);
        for mark in view.marks.iter().chain(view.pending) {
            if let Shape::Redact(mask) = mark.shape {
                // Solid block in the colour chosen in the palette (opaque, so it still hides content).
                self.fill(mask, mark.color, 1.0);
            }
        }
        unsafe { self.target.PopAxisAlignedClip() };
        self.color(view.accent, 1.0);
        unsafe {
            self.target
                .DrawRectangle(&rect(r), &self.brush, 2.0 * self.scale, None)
        };

        let layout = Layout::new(r, screen, self.scale, 3);
        self.panel(layout.label, BORDER);
        match view.label {
            Some(text) => self.label(text, layout.label),
            None => self.label(&format!("{} × {} px", r.width(), r.height()), layout.label),
        }
        if let Some(layout) = view.layout {
            for (_, handle) in handles(r, (10.0 * self.scale).round() as i32, screen) {
                self.fill(handle, 0xFFFFFF, 1.0);
                self.color(view.accent, 1.0);
                unsafe {
                    self.target
                        .DrawRectangle(&rect(handle), &self.brush, self.scale, None)
                };
            }
            self.panel(layout.tools, BORDER);
            self.panel(layout.actions, BORDER);
            for (i, button) in TOOLS.into_iter().enumerate() {
                self.button(layout.tool(i as i32), button, &view);
            }
            for (i, button) in actions(view.qr).iter().enumerate() {
                self.button(layout.action(i as i32), *button, &view);
            }
            if view.palette {
                self.panel(layout.palette, BORDER);
                for (i, color) in COLORS.into_iter().enumerate() {
                    let swatch = layout.swatch(i as i32);
                    let radius = swatch.width().min(swatch.height()) as f32 * 0.24;
                    if color == view.color {
                        self.color(view.accent, 1.0);
                        self.circle(center(swatch), radius + 2.0 * self.scale);
                    }
                    self.color(color, 1.0);
                    self.circle(center(swatch), radius);
                }
            } else if view.tooltip {
                if let Some((button, anchor)) = view.hot {
                    self.tooltip(screen, button, anchor, view.accent);
                }
            }
        }
    }

    fn button(&self, r: Rect, button: Button, view: &View<'_>) {
        let active = matches!(button, Button::Tool(tool) if Some(tool) == view.tool)
            || (button == Button::Color && view.palette);
        let hovered = view.hot.is_some_and(|(hot, _)| hot == button);
        if active || hovered {
            self.panel(r, if active { view.accent } else { BORDER });
        }
        self.color(if active { view.accent } else { INK }, 1.0);
        let p = center(r);
        let q = r.width().min(r.height()) as f32 / 32.0;
        let at = |x: f32, y: f32| (p.x as f32 + q * x, p.y as f32 + q * y);
        let stroke = (1.6 * q).max(1.25);
        let line = |x, y, xx, yy| self.segment(at(x, y), at(xx, yy), stroke);
        let outline = |left, top, right, bottom| {
            let (left, top) = at(left, top);
            let (right, bottom) = at(right, bottom);
            let rect = D2D_RECT_F {
                left,
                top,
                right,
                bottom,
            };
            unsafe { self.target.DrawRectangle(&rect, &self.brush, stroke, None) };
        };
        match button {
            Button::Tool(Tool::Pen) => {
                line(-8., 8., -6., 2.);
                line(-6., 2., 5., -9.);
                line(5., -9., 9., -5.);
                line(9., -5., -2., 6.);
                line(-2., 6., -8., 8.);
                line(2., -6., 6., -2.);
            }
            Button::Tool(Tool::Line) => line(-8., 8., 8., -8.),
            Button::Tool(Tool::Arrow) => {
                line(-8., 8., 8., -8.);
                line(8., -8., 0., -8.);
                line(8., -8., 8., 0.);
            }
            Button::Tool(Tool::Rectangle) => outline(-8., -6., 8., 6.),
            Button::Tool(Tool::Text) => {
                line(-7., -7., 7., -7.);
                line(-7., -7., -7., -4.);
                line(7., -7., 7., -4.);
                line(0., -7., 0., 7.);
                line(-3., 7., 3., 7.);
            }
            Button::Tool(Tool::Redact) => {
                let (left, top) = at(-8., -5.);
                let (right, bottom) = at(8., 5.);
                unsafe {
                    self.target.FillRectangle(
                        &D2D_RECT_F {
                            left,
                            top,
                            right,
                            bottom,
                        },
                        &self.brush,
                    )
                };
            }
            Button::Color => {
                self.circle(p, 8.0 * q);
                self.color(view.color, 1.0);
                self.circle(p, 7.0 * q);
            }
            Button::Undo => {
                line(-8., -3., -3., -8.);
                line(-8., -3., -3., 2.);
                line(-8., -3., 3., -3.);
                line(3., -3., 7., -1.);
                line(7., -1., 8., 3.);
                line(8., 3., 6., 7.);
                line(6., 7., 0., 8.);
            }
            Button::Text => {
                // Scan corners around two lines of text.
                line(-9., -5., -9., -9.);
                line(-9., -9., -5., -9.);
                line(5., -9., 9., -9.);
                line(9., -9., 9., -5.);
                line(9., 5., 9., 9.);
                line(9., 9., 5., 9.);
                line(-5., 9., -9., 9.);
                line(-9., 9., -9., 5.);
                line(-4., -2., 4., -2.);
                line(-4., 2.5, 2., 2.5);
            }
            Button::Qr => {
                // Three finder squares and a few modules.
                outline(-8., -8., -2., -2.);
                outline(2., -8., 8., -2.);
                outline(-8., 2., -2., 8.);
                let block = |x: f32, y: f32| {
                    let (left, top) = at(x, y);
                    let (right, bottom) = at(x + 2.5, y + 2.5);
                    unsafe { self.target.FillRectangle(&D2D_RECT_F { left, top, right, bottom }, &self.brush) };
                };
                block(2., 2.);
                block(5.5, 5.5);
                block(2., 5.5);
                block(5.5, 2.);
                block(-6., -6.);
                block(4., -6.);
                block(-6., 4.);
            }
            Button::Copy => {
                outline(-4., -4., 8., 8.);
                line(-4., 4., -8., 4.);
                line(-8., 4., -8., -8.);
                line(-8., -8., 4., -8.);
                line(4., -8., 4., -4.);
            }
            Button::Save => {
                line(0., -9., 0., 3.);
                line(0., 3., -4., -1.);
                line(0., 3., 4., -1.);
                line(-9., 2., -9., 8.);
                line(-9., 8., 9., 8.);
                line(9., 8., 9., 2.);
            }
            Button::Close => {
                line(-7., -7., 7., 7.);
                line(-7., 7., 7., -7.);
            }
        }
    }

    fn tooltip(&self, screen: Rect, button: Button, anchor: Rect, accent: u32) {
        let text = button.tooltip();
        let width = ((text.len() as f32 * 7.5 + 16.0) * self.scale).round() as i32;
        let height = (26.0 * self.scale).round() as i32;
        let gap = (6.0 * self.scale).round() as i32;
        let x = if anchor.left >= width + gap {
            anchor.left - width - gap
        } else {
            anchor.right + gap
        };
        let r = Rect::at(
            x,
            anchor.top + (anchor.height() - height) / 2,
            width,
            height,
        )
        .fit(screen);
        self.panel(r, accent);
        self.label(text, r);
    }

    fn panel(&self, r: Rect, border: u32) {
        let radius = (10.0 * self.scale).min(r.width().min(r.height()) as f32 / 2.0);
        let mut inset = rect(r);
        inset.left += 0.5;
        inset.top += 0.5;
        inset.right -= 0.5;
        inset.bottom -= 0.5;
        let rounded = D2D1_ROUNDED_RECT {
            rect: inset,
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.color(PANEL, 1.0);
            self.target.FillRoundedRectangle(&rounded, &self.brush);
            self.color(border, 1.0);
            self.target
                .DrawRoundedRectangle(&rounded, &self.brush, self.scale, None);
        }
    }

    fn text(&self, text: &[u16], font: &IDWriteTextFormat, r: Rect) {
        unsafe {
            self.target.DrawText(
                text,
                font,
                &rect(r),
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    fn label(&self, text: &str, r: Rect) {
        self.color(INK, 1.0);
        self.text(
            &text.encode_utf16().collect::<Vec<_>>(),
            &self.fonts.label,
            r,
        );
    }

    fn fill(&self, r: Rect, color: u32, opacity: f32) {
        if !r.empty() {
            self.color(color, opacity);
            unsafe { self.target.FillRectangle(&rect(r), &self.brush) };
        }
    }

    fn color(&self, value: u32, alpha: f32) {
        unsafe { self.brush.SetColor(&rgb(value, alpha)) };
    }

    fn circle(&self, p: Point, radius: f32) {
        let mut ellipse = D2D1_ELLIPSE {
            radiusX: radius,
            radiusY: radius,
            ..Default::default()
        };
        ellipse.point.x = p.x as f32;
        ellipse.point.y = p.y as f32;
        unsafe { self.target.FillEllipse(&ellipse, &self.brush) };
    }

    fn line(&self, a: Point, b: Point, width: f32) {
        self.segment((a.x as f32, a.y as f32), (b.x as f32, b.y as f32), width);
    }

    fn segment(&self, a: (f32, f32), b: (f32, f32), width: f32) {
        let mut from = D2D1_ELLIPSE::default().point;
        let mut to = from;
        (from.x, from.y) = a;
        (to.x, to.y) = b;
        unsafe { self.target.DrawLine(from, to, &self.brush, width, None) };
    }
}

fn center(r: Rect) -> Point {
    Point::new(r.left + r.width() / 2, r.top + r.height() / 2)
}

fn rect(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.left as f32,
        top: r.top as f32,
        right: r.right as f32,
        bottom: r.bottom as f32,
    }
}

fn rgb(color: u32, a: f32) -> D2D1_COLOR_F {
    let channel = |shift| ((color >> shift) & 255_u32) as f32 / 255.0;
    D2D1_COLOR_F {
        r: channel(16),
        g: channel(8),
        b: channel(0),
        a,
    }
}
