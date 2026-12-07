use std::{
    cell::RefCell,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{D2DERR_RECREATE_TARGET, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::*,
        System::{LibraryLoader::GetModuleHandleW, Threading::{AttachThreadInput, GetCurrentThreadId}},
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::{Error, PCWSTR, Result as WinResult, w},
};

use crate::{
    CaptureOptions, CaptureOutcome,
    desktop::{self, Desktop},
    export::{self, ComApartment, Exporter},
    geometry::{COLORS, Handle, Layout, Point, Rect, handles},
    qr,
    render::{actions, Button, Fonts, Graphics, Mark, Shape, Surface, TOOLS, Tool, View},
};

const CLASS: PCWSTR = w!("GlanceCaptureOverlay");
const TOOLTIP_TIMER: usize = 1;
const TOOLTIP_DELAY_MS: u32 = 550;
/// Watches Esc while Windows keeps the keyboard on another app (foreground lock).
const ESC_TIMER: usize = 2;
const WAKE: u32 = WM_APP;
const QR_DONE: u32 = WM_APP + 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
static ACTIVE: Mutex<()> = Mutex::new(());

thread_local! {
    // Window callbacks only enqueue events. Win32 calls may reenter the callback
    // while the message loop is mutating the session.
    static EVENTS: RefCell<Vec<(HWND, Event)>> = const { RefCell::new(Vec::new()) };
}

pub fn run(opts: &CaptureOptions) -> Result<CaptureOutcome, String> {
    run_overlay(opts, Session::show)
}

fn run_overlay<'a>(
    opts: &'a CaptureOptions,
    present: impl FnOnce(&mut Session<'a>) -> Result<(), String>,
) -> Result<CaptureOutcome, String> {
    let _active = ACTIVE
        .try_lock()
        .map_err(|_| "A capture is already active".to_string())?;
    let _events = EventQueue;
    let _dpi = DpiContext::enter().map_err(|e| format!("Set capture DPI context: {e}"))?;
    let _com = ComApartment::enter().map_err(|e| format!("Initialize COM: {e}"))?;
    let desktops = desktop::freeze()?;
    let class = Class::register().map_err(|e| format!("Register capture window: {e}"))?;
    let graphics = Graphics::new().map_err(|e| format!("Initialize drawing: {e}"))?;
    let exporter = Exporter::new().map_err(|e| format!("Initialize WIC: {e}"))?;
    let screens = desktops
        .into_iter()
        .map(|desktop| Screen::new(&class, &graphics, desktop))
        .collect::<WinResult<Vec<_>>>()
        .map_err(|e| format!("Create capture overlay: {e}"))?;
    let mut session = Session {
        screens,
        graphics,
        exporter,
        opts,
        selection: None,
        drag: None,
        marks: Vec::new(),
        redo: Vec::new(),
        text: None,
        tool: None,
        color: opts.default_color,
        palette: false,
        hot: None,
        hover_since: None,
        armed: None,
        tooltip: false,
        qr_key: None,
        qr_text: None,
        qr_pending: false,
        esc_down: false,
        qr_slot: Arc::new(Mutex::new(Vec::new())),
    };
    present(&mut session)?;
    session.message_loop()
}

struct EventQueue;
impl Drop for EventQueue {
    fn drop(&mut self) {
        EVENTS.with(|queue| queue.borrow_mut().clear());
    }
}

struct DpiContext(DPI_AWARENESS_CONTEXT);
impl DpiContext {
    fn enter() -> WinResult<Self> {
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if previous.0.is_null() {
            Err(Error::from_thread())
        } else {
            Ok(Self(previous))
        }
    }
}
impl Drop for DpiContext {
    fn drop(&mut self) {
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

struct Class(HINSTANCE);
impl Class {
    fn register() -> WinResult<Self> {
        unsafe {
            let instance = HINSTANCE(GetModuleHandleW(None)?.0);
            let wc = WNDCLASSW {
                hInstance: instance,
                lpszClassName: CLASS,
                lpfnWndProc: Some(window_proc),
                hCursor: LoadCursorW(None, IDC_CROSS)?,
                ..Default::default()
            };
            if RegisterClassW(&wc) == 0 {
                Err(Error::from_thread())
            } else {
                Ok(Self(instance))
            }
        }
    }
}
impl Drop for Class {
    fn drop(&mut self) {
        unsafe {
            let _ = UnregisterClassW(CLASS, Some(self.0));
        }
    }
}

struct Window(HWND);
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

struct Screen {
    surface: Surface,
    fonts: Fonts,
    desktop: Desktop,
    scale: f32,
    window: Window,
}

impl Screen {
    fn new(class: &Class, graphics: &Graphics, desktop: Desktop) -> WinResult<Self> {
        let r = desktop.bounds;
        let window = Window(unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                CLASS,
                w!("Glance Capture"),
                WS_POPUP,
                r.left,
                r.top,
                r.width(),
                r.height(),
                None,
                None,
                Some(class.0),
                None,
            )?
        });
        let scale = match unsafe { GetDpiForWindow(window.0) } {
            0 => 1.0,
            dpi => dpi as f32 / 96.0,
        };
        let fonts = graphics.fonts(scale)?;
        let surface = Surface::new(graphics, window.0, desktop.area(), &desktop.pixels)?;
        Ok(Self {
            surface,
            fonts,
            desktop,
            scale,
            window,
        })
    }
}

#[derive(Clone, Copy)]
enum Event {
    Paint,
    Move(Point),
    Down(Point),
    Up(Point),
    Right,
    Leave,
    CaptureLost,
    Key { key: u16, ctrl: bool },
    Char(u16),
    Tooltip,
    EscPoll,
    QrReady,
    Close,
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let point = || Point::new(l.0 as i16 as i32, (l.0 >> 16) as i16 as i32);
    let event = match message {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut paint);
            let _ = EndPaint(hwnd, &paint);
            Event::Paint
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_LBUTTONDOWN => Event::Down(point()),
        WM_LBUTTONUP => Event::Up(point()),
        WM_MOUSEMOVE => Event::Move(point()),
        WM_RBUTTONDOWN => Event::Right,
        WM_MOUSELEAVE => Event::Leave,
        WM_CAPTURECHANGED | WM_CANCELMODE => Event::CaptureLost,
        WM_KEYDOWN if w.0 as u16 == VK_ESCAPE.0 && l.0 & (1 << 30) != 0 => return LRESULT(0),
        WM_KEYDOWN => Event::Key {
            key: w.0 as u16,
            ctrl: GetKeyState(VK_CONTROL.0 as i32) < 0,
        },
        WM_CHAR => Event::Char(w.0 as u16),
        WM_TIMER if w.0 == TOOLTIP_TIMER => Event::Tooltip,
        WM_TIMER if w.0 == ESC_TIMER => Event::EscPoll,
        WM_CLOSE | WM_DISPLAYCHANGE | WM_DPICHANGED => Event::Close,
        QR_DONE => Event::QrReady,
        WAKE => return LRESULT(0),
        _ => return DefWindowProcW(hwnd, message, w, l),
    };
    let first = EVENTS.with(|queue| {
        let mut queue = queue.borrow_mut();
        let first = queue.is_empty();
        queue.push((hwnd, event));
        first
    });
    if first {
        // GetMessage dispatches sent messages while it waits for a posted message.
        let _ = PostMessageW(Some(hwnd), WAKE, WPARAM(0), LPARAM(0));
    }
    LRESULT(0)
}

#[derive(Clone, Copy)]
struct Selection {
    monitor: usize,
    rect: Rect,
}

enum DragKind {
    Select(Point),
    Move {
        origin: Point,
        old: Rect,
    },
    Resize {
        origin: Point,
        old: Rect,
        handle: Handle,
    },
    Draw {
        origin: Point,
        mark: Mark,
    },
}

struct Drag {
    monitor: usize,
    rect: Rect,
    kind: DragKind,
}

impl Drag {
    fn update(&mut self, p: Point, screen: Rect) {
        match &mut self.kind {
            DragKind::Select(start) => self.rect = Rect::from_drag(*start, screen.clamp(p)),
            DragKind::Move { origin, old } => {
                self.rect = old.offset(p.x - origin.x, p.y - origin.y).fit(screen);
            }
            DragKind::Resize {
                origin,
                old,
                handle,
            } => {
                let edge_x = if handle.x < 0 { old.left } else { old.right };
                let edge_y = if handle.y < 0 { old.top } else { old.bottom };
                let to = screen.clamp(Point::new(edge_x + p.x - origin.x, edge_y + p.y - origin.y));
                self.rect = handle.resize(*old, to);
            }
            DragKind::Draw { origin, mark } => {
                let end = self.rect.clamp(p);
                match &mut mark.shape {
                    Shape::Pen(points) => {
                        if points.last() != Some(&end) {
                            points.push(end);
                        }
                    }
                    Shape::Line(_, b) | Shape::Arrow(_, b) => *b = end,
                    Shape::Rectangle(r) | Shape::Redact(r) => *r = Rect::from_drag(*origin, end),
                    Shape::Text(..) => {}
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Hot {
    monitor: usize,
    button: Button,
    rect: Rect,
}

struct Session<'a> {
    screens: Vec<Screen>,
    graphics: Graphics,
    exporter: Exporter,
    opts: &'a CaptureOptions,
    selection: Option<Selection>,
    drag: Option<Drag>,
    marks: Vec<Mark>,
    redo: Vec<Mark>,
    text: Option<Mark>,
    tool: Option<Tool>,
    color: u32,
    palette: bool,
    hot: Option<Hot>,
    hover_since: Option<Instant>,
    /// Copy / Save / Close pressed here: runs on release over the same button, so the release does
    /// not land on the window under the overlay once it closes.
    armed: Option<(usize, Button)>,
    tooltip: bool,
    /// Selection the QR result belongs to (None = nothing scanned yet).
    qr_key: Option<(usize, Rect)>,
    /// Text of the QR code in `qr_key`, once read.
    qr_text: Option<String>,
    /// A scan of `qr_key` is still running.
    qr_pending: bool,
    /// Esc state at the last poll (edge detection).
    esc_down: bool,
    /// Filled by the scan threads: (selection scanned, result) per finished scan.
    qr_slot: Arc<Mutex<Vec<((usize, Rect), Option<String>)>>>,
}

impl Session<'_> {
    fn show(&mut self) -> Result<(), String> {
        unsafe {
            let mut pointer = POINT::default();
            let _ = GetCursorPos(&mut pointer);
            let point = Point::new(pointer.x, pointer.y);
            let active = self
                .screens
                .iter()
                .position(|s| s.desktop.bounds.contains(point))
                .unwrap_or(0);
            for screen in &self.screens {
                let _ = ShowWindow(screen.window.0, SW_SHOWNOACTIVATE);
            }
            // Windows only lets the foreground app hand over the keyboard: join its input queue for the
            // switch, so Esc works before the first click.
            let target = self.screens[active].window.0;
            // Clear the "pressed since last call" bit left from before the capture opened.
            let _ = GetAsyncKeyState(VK_ESCAPE.0 as i32);
            SetTimer(Some(target), ESC_TIMER, 50, None);
            let window = GetForegroundWindow();
            let foreground = GetWindowThreadProcessId(window, None);
            let me = GetCurrentThreadId();
            // A hung app could block the switch; then Esc relies on the timer alone.
            let attached = foreground != 0 && foreground != me && !IsHungAppWindow(window).as_bool()
                && AttachThreadInput(me, foreground, true).as_bool();
            let _ = SetForegroundWindow(target);
            let _ = BringWindowToTop(target);
            let _ = SetFocus(Some(target));
            if attached {
                let _ = AttachThreadInput(me, foreground, false);
            }
        }
        for index in 0..self.screens.len() {
            self.paint(index)?;
        }
        Ok(())
    }

    fn message_loop(&mut self) -> Result<CaptureOutcome, String> {
        loop {
            let mut message = MSG::default();
            let status = unsafe { GetMessageW(&mut message, None, 0, 0) }.0;
            match status {
                -1 => return Err(format!("Capture message loop: {}", Error::from_thread())),
                0 => {
                    unsafe { PostQuitMessage(message.wParam.0 as i32) };
                    return Ok(CaptureOutcome::Cancelled);
                }
                _ => unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                },
            }
            let events = EVENTS.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
            for (window, event) in events {
                if let Some(index) = self.screens.iter().position(|s| s.window.0 == window) {
                    if let Some(outcome) = self.process(index, event)? {
                        return Ok(outcome);
                    }
                }
            }
        }
    }

    fn process(&mut self, index: usize, event: Event) -> Result<Option<CaptureOutcome>, String> {
        let mut redraw = true;
        match event {
            Event::Paint => {
                self.paint(index)?;
                redraw = false;
            }
            Event::Close => return Ok(Some(CaptureOutcome::Cancelled)),
            Event::Right if self.selection.is_none() => return Ok(Some(CaptureOutcome::Cancelled)),
            Event::Right => redraw = false,
            Event::Leave => {
                redraw = self.hot.is_some_and(|hot| hot.monitor == index) && self.set_hot(None)
            }
            Event::CaptureLost => {
                redraw = self.drag.take_if(|drag| drag.monitor == index).is_some()
            }
            Event::Tooltip => {
                redraw = self.hot.is_some_and(|hot| hot.monitor == index)
                    && self.hover_since.is_some_and(|start| {
                        start.elapsed() >= Duration::from_millis(u64::from(TOOLTIP_DELAY_MS))
                    });
                if redraw {
                    self.tooltip = true;
                    self.hover_since = None;
                    unsafe {
                        let _ = KillTimer(Some(self.screens[index].window.0), TOOLTIP_TIMER);
                    }
                }
            }
            Event::QrReady => {
                // Finished scans queue up; only the one for the current selection counts.
                let done = self.qr_slot.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
                redraw = false;
                if let Some((_, text)) = done.into_iter().rev().find(|(key, _)| self.qr_key == Some(*key)) {
                    self.qr_text = text;
                    self.qr_pending = false;
                    if self.opts.qr_only && self.qr_text.is_some() && self.drag.is_none() {
                        return self.button(Button::Qr);
                    }
                    redraw = true;
                }
            }
            Event::EscPoll => {
                redraw = false;
                let ours = self.screens.iter().any(|s| s.window.0 == unsafe { GetForegroundWindow() });
                let state = unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } as u16;
                let down = state & 0x8000 != 0;
                // Bit 0: pressed since the last call (catches a tap shorter than one poll).
                let pressed = (down && !self.esc_down) || (!down && state & 1 != 0);
                self.esc_down = down;
                // Only needed while another window has the keyboard; otherwise WM_KEYDOWN handles Esc.
                if pressed && !ours {
                    return self.process(index, Event::Key { key: VK_ESCAPE.0, ctrl: false });
                }
            }
            Event::Move(point) => redraw = self.mouse_move(index, point),
            Event::Up(point) => {
                if let Some((monitor, button)) = self.armed.take() {
                    unsafe { let _ = ReleaseCapture(); }
                    if monitor == index && self.hit_button(index, point).is_some_and(|hot| hot.button == button) {
                        if let Some(outcome) = self.button(button)? {
                            return Ok(Some(outcome));
                        }
                    }
                    redraw = true;
                } else {
                    redraw = self.mouse_up(index, point);
                }
            }
            Event::Down(point) => {
                if let Some(button) = self.mouse_down(index, point) {
                    if matches!(button, Button::Text | Button::Qr | Button::Copy | Button::Save | Button::Close) {
                        self.armed = Some((index, button));
                        unsafe { let _ = SetCapture(self.screens[index].window.0); }
                    } else if let Some(outcome) = self.button(button)? {
                        return Ok(Some(outcome));
                    }
                }
            }
            Event::Key { key, ctrl } => {
                if key == VK_ESCAPE.0 {
                    if self.text.take().is_none() && self.drag.take().is_none() {
                        return Ok(Some(CaptureOutcome::Cancelled));
                    }
                    self.release_mouse();
                } else if ctrl {
                    match key {
                        67 | 83 if self.selection.is_some() && self.drag.is_none() && !self.opts.qr_only => {
                            return self.button(if key == 67 {
                                Button::Copy
                            } else {
                                Button::Save
                            });
                        }
                        90 if self.drag.is_none() => self.undo(),
                        89 if self.drag.is_none() && self.text.is_none() => {
                            if let Some(mark) = self.redo.pop() {
                                self.marks.push(mark);
                            }
                        }
                        _ => redraw = false,
                    }
                } else if self.text.is_none() && self.drag.is_none() && self.selection.is_some() && !self.opts.qr_only {
                    if key == 81 && self.qr_text.is_some() {
                        return self.button(Button::Qr);
                    }
                    if key == 79 {
                        return self.button(Button::Text);
                    }
                    let tool = match key {
                        80 => Some(Tool::Pen),
                        76 => Some(Tool::Line),
                        65 => Some(Tool::Arrow),
                        82 => Some(Tool::Rectangle),
                        84 => Some(Tool::Text),
                        88 => Some(Tool::Redact),
                        _ => None,
                    };
                    if let Some(tool) = tool {
                        self.palette = false;
                        self.tool = Some(tool);
                    } else {
                        redraw = false;
                    }
                } else {
                    redraw = false;
                }
            }
            Event::Char(unit) => redraw = self.type_unit(unit),
        }
        if redraw {
            for screen in &self.screens {
                unsafe {
                    let _ = InvalidateRect(Some(screen.window.0), None, false);
                }
            }
        }
        Ok(None)
    }

    fn paint(&mut self, index: usize) -> Result<(), String> {
        let paint = |session: &Self| {
            let screen = &session.screens[index];
            let area = screen.desktop.area();
            let selection = if let Some(drag) = &session.drag {
                Some(Selection {
                    monitor: drag.monitor,
                    rect: drag.rect,
                })
            } else {
                session.selection
            };
            let layout = selection
                .filter(|s| s.monitor == index && !s.rect.empty() && session.drag.is_none() && !session.opts.qr_only)
                .map(|s| Layout::new(s.rect, area, screen.scale, session.actions().len() as i32));
            let label = if session.opts.qr_only && session.drag.is_none() && session.qr_key.is_some() {
                Some(if session.qr_pending { "Reading QR…" } else { "No QR code found" })
            } else {
                None
            };
            let view = selection.filter(|s| s.monitor == index).map(|s| {
                let (marks, pending) = match session.drag.as_ref().map(|drag| &drag.kind) {
                    Some(DragKind::Select(_)) => (&[][..], None),
                    Some(DragKind::Draw { mark, .. }) => (&session.marks[..], Some(mark)),
                    _ => (&session.marks[..], session.text.as_ref()),
                };
                View {
                    region: s.rect,
                    marks,
                    pending,
                    typing: session.text.is_some(),
                    layout: layout.as_ref(),
                    accent: session.opts.accent,
                    color: session.color,
                    tool: session.tool,
                    palette: session.palette,
                    hot: session
                        .hot
                        .filter(|hot| hot.monitor == index)
                        .map(|hot| (hot.button, hot.rect)),
                    tooltip: session.tooltip,
                    qr: session.qr_text.is_some() && !session.opts.qr_only,
                    label,
                }
            });
            screen
                .surface
                .paint(area, &screen.fonts, screen.scale, view)
        };
        let mut result = paint(self);
        if result
            .as_ref()
            .is_err_and(|e| e.code() == D2DERR_RECREATE_TARGET)
        {
            let screen = &mut self.screens[index];
            screen.surface = Surface::new(
                &self.graphics,
                screen.window.0,
                screen.desktop.area(),
                &screen.desktop.pixels,
            )
            .map_err(|e| format!("Recreate capture render target: {e}"))?;
            result = paint(self);
        }
        result.map_err(|e| format!("Draw capture overlay: {e}"))
    }

    fn mouse_move(&mut self, index: usize, point: Point) -> bool {
        let screen = &self.screens[index];
        let window = screen.window.0;
        let area = screen.desktop.area();
        if let Some(drag) = &mut self.drag {
            if drag.monitor == index {
                drag.update(point, area);
                return true;
            }
            return false;
        }
        unsafe {
            let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: window,
                dwHoverTime: 0,
            });
        }
        let hot = self.hit_button(index, point);
        let mut cursor = IDC_CROSS;
        if hot.is_some() || self.hit_palette(index, point).is_some() {
            cursor = IDC_HAND;
        } else if let Some(s) = self.selection.filter(|s| s.monitor == index) {
            if let Some(handle) = self.hit_handle(s, point) {
                cursor = match (handle.x, handle.y) {
                    (0, _) => IDC_SIZENS,
                    (_, 0) => IDC_SIZEWE,
                    (x, y) if x == y => IDC_SIZENWSE,
                    _ => IDC_SIZENESW,
                };
            } else if s.rect.contains(point) {
                cursor = match self.tool {
                    None => IDC_SIZEALL,
                    Some(Tool::Text) => IDC_IBEAM,
                    _ => IDC_CROSS,
                };
            }
        }
        unsafe {
            if let Ok(cursor) = LoadCursorW(None, cursor) {
                SetCursor(Some(cursor));
            }
        }
        self.set_hot(hot)
    }

    fn set_hot(&mut self, hot: Option<Hot>) -> bool {
        if self.hot == hot {
            return false;
        }
        if let Some(previous) = self.hot {
            unsafe {
                let _ = KillTimer(Some(self.screens[previous.monitor].window.0), TOOLTIP_TIMER);
            }
        }
        self.hot = hot;
        self.hover_since = hot.map(|_| Instant::now());
        self.tooltip = false;
        if let Some(next) = hot {
            unsafe {
                SetTimer(
                    Some(self.screens[next.monitor].window.0),
                    TOOLTIP_TIMER,
                    TOOLTIP_DELAY_MS,
                    None,
                );
            }
        }
        true
    }

    fn layout(&self, index: usize) -> Option<Layout> {
        let screen = &self.screens[index];
        self.selection
            .filter(|s| s.monitor == index && !self.opts.qr_only)
            .map(|s| Layout::new(s.rect, screen.desktop.area(), screen.scale, self.actions().len() as i32))
    }

    fn actions(&self) -> &'static [Button] {
        actions(self.qr_text.is_some() && !self.opts.qr_only)
    }

    /// Reads a QR code in the current selection on a worker thread; `Event::QrReady` brings the result.
    fn scan_qr(&mut self) {
        let Some(s) = self.selection else { return };
        let key = (s.monitor, s.rect);
        if self.qr_key == Some(key) {
            return;
        }
        self.qr_key = Some(key);
        self.qr_text = None;
        self.qr_pending = true;
        let screen = &self.screens[s.monitor];
        let (w, h, grey) = qr::grey(&screen.desktop.pixels, screen.desktop.bounds.width(), s.rect);
        let slot = self.qr_slot.clone();
        let window = screen.window.0 .0 as isize;
        let spawned = std::thread::Builder::new().name("capture-qr".into()).spawn(move || {
            let text = qr::decode(w, h, &grey);
            if let Ok(mut queue) = slot.lock() {
                queue.push((key, text));
            }
            unsafe {
                let _ = PostMessageW(Some(HWND(window as _)), QR_DONE, WPARAM(0), LPARAM(0));
            }
        });
        if spawned.is_err() {
            self.qr_pending = false;
        }
    }

    fn hit_button(&self, index: usize, point: Point) -> Option<Hot> {
        let layout = self.layout(index)?;
        if self.palette && layout.palette.contains(point) {
            return None;
        }
        TOOLS
            .into_iter()
            .zip((0..).map(|i| layout.tool(i)))
            .chain(self.actions().iter().copied().zip((0..).map(|i| layout.action(i))))
            .find(|(_, rect)| rect.contains(point))
            .map(|(button, rect)| Hot {
                monitor: index,
                button,
                rect,
            })
    }

    fn hit_palette(&self, index: usize, point: Point) -> Option<Layout> {
        if !self.palette {
            return None;
        }
        self.layout(index)
            .filter(|layout| layout.palette.contains(point))
    }

    fn hit_handle(&self, s: Selection, point: Point) -> Option<Handle> {
        let screen = &self.screens[s.monitor];
        let size = (10.0 * screen.scale).round() as i32;
        handles(s.rect, size, screen.desktop.area())
            .filter(|(_, hit)| hit.contains(point))
            .min_by_key(|(_, hit)| {
                (point.x - hit.left - size / 2).pow(2) + (point.y - hit.top - size / 2).pow(2)
            })
            .map(|(handle, _)| handle)
    }

    fn mouse_down(&mut self, index: usize, point: Point) -> Option<Button> {
        if self.drag.is_some() {
            return None;
        }
        self.set_hot(None);
        if let Some(layout) = self.hit_palette(index, point) {
            if let Some((_, color)) = COLORS
                .iter()
                .enumerate()
                .find(|(i, _)| layout.swatch(*i as i32).contains(point))
            {
                self.color = *color;
                self.palette = false;
            }
            return None;
        }
        if let Some(hot) = self.hit_button(index, point) {
            return Some(hot.button);
        }
        if self.palette {
            self.palette = false;
            return None;
        }
        if self
            .layout(index)
            .is_some_and(|layout| layout.tools.contains(point) || layout.actions.contains(point))
        {
            return None;
        }
        if let Some(text) = &self.text {
            if let (Some(s), Shape::Text(origin, units)) = (self.selection, &text.shape) {
                if s.monitor == index
                    && s.rect.contains(point)
                    && self
                        .graphics
                        .text_bounds(&self.screens[index].fonts, *origin, units)
                        .contains(point)
                {
                    return None;
                }
            }
            self.finish_text();
            return None;
        }
        let area = self.screens[index].desktop.area();
        let point = area.clamp(point);
        let (rect, kind) = match self.selection.filter(|s| s.monitor == index) {
            Some(_) if self.opts.qr_only => (Rect::from_drag(point, point), DragKind::Select(point)),
            Some(s) if self.hit_handle(s, point).is_some() => (
                s.rect,
                DragKind::Resize {
                    origin: point,
                    old: s.rect,
                    handle: self.hit_handle(s, point)?,
                },
            ),
            Some(s) if s.rect.contains(point) => {
                let mark = match self.tool {
                    None => {
                        self.start_drag(
                            index,
                            s.rect,
                            DragKind::Move {
                                origin: point,
                                old: s.rect,
                            },
                        );
                        return None;
                    }
                    Some(Tool::Text) => {
                        self.text = Some(Mark {
                            color: self.color,
                            shape: Shape::Text(point, Vec::new()),
                        });
                        return None;
                    }
                    Some(Tool::Pen) => Shape::Pen(vec![point]),
                    Some(Tool::Line) => Shape::Line(point, point),
                    Some(Tool::Arrow) => Shape::Arrow(point, point),
                    Some(Tool::Rectangle) => Shape::Rectangle(Rect::from_drag(point, point)),
                    Some(Tool::Redact) => Shape::Redact(Rect::from_drag(point, point)),
                };
                (
                    s.rect,
                    DragKind::Draw {
                        origin: point,
                        mark: Mark {
                            // Redact is always solid black; the palette colour is for drawing tools.
                            color: if matches!(mark, Shape::Redact(_)) { 0x000000 } else { self.color },
                            shape: mark,
                        },
                    },
                )
            }
            _ => (Rect::from_drag(point, point), DragKind::Select(point)),
        };
        self.start_drag(index, rect, kind);
        None
    }

    fn start_drag(&mut self, monitor: usize, rect: Rect, kind: DragKind) {
        unsafe {
            SetCapture(self.screens[monitor].window.0);
        }
        self.drag = Some(Drag {
            monitor,
            rect,
            kind,
        });
    }

    fn release_mouse(&self) {
        unsafe {
            let capture = GetCapture();
            if self.screens.iter().any(|screen| screen.window.0 == capture) {
                let _ = ReleaseCapture();
            }
        }
    }

    fn mouse_up(&mut self, index: usize, point: Point) -> bool {
        let Some(mut drag) = self.drag.take_if(|drag| drag.monitor == index) else {
            return false;
        };
        self.release_mouse();
        drag.update(point, self.screens[index].desktop.area());
        match drag.kind {
            DragKind::Select(_) if !drag.rect.empty() => {
                self.selection = Some(Selection {
                    monitor: index,
                    rect: drag.rect,
                });
                self.marks.clear();
                self.redo.clear();
                self.tool = None;
                self.scan_qr();
            }
            DragKind::Move { .. } | DragKind::Resize { .. } => {
                self.selection = Some(Selection {
                    monitor: index,
                    rect: drag.rect,
                });
                self.scan_qr();
            }
            DragKind::Draw { mark, .. } => {
                let valid = match mark.shape {
                    Shape::Redact(r) | Shape::Rectangle(r) => !r.empty(),
                    Shape::Line(a, b) | Shape::Arrow(a, b) => a != b,
                    _ => true,
                };
                if valid {
                    self.push_mark(mark);
                }
            }
            _ => {}
        }
        self.mouse_move(index, point);
        true
    }

    fn button(&mut self, button: Button) -> Result<Option<CaptureOutcome>, String> {
        match button {
            Button::Close => return Ok(Some(CaptureOutcome::Cancelled)),
            Button::Qr => {
                let (Some(text), Some(s)) = (self.qr_text.clone(), self.selection) else {
                    return Ok(None);
                };
                export::copy_text(self.screens[s.monitor].window.0, &text)
                    .map_err(|e| format!("Copy QR content: {e}"))?;
                return Ok(Some(CaptureOutcome::QrCopied(text)));
            }
            Button::Text => {
                self.finish_text();
                let Some(s) = self.selection else {
                    return Ok(None);
                };
                let screen = &self.screens[s.monitor];
                let image = self
                    .exporter
                    .flatten((&self.graphics, &screen.fonts, screen.scale), &screen.desktop, s.rect, &self.marks)
                    .map_err(|e| format!("Flatten capture: {e}"))?;
                let (width, height, grey) = image.grey();
                return Ok(Some(CaptureOutcome::Text { width, height, grey }));
            }
            Button::Copy | Button::Save => {
                self.finish_text();
                let Some(s) = self.selection else {
                    return Ok(None);
                };
                let screen = &self.screens[s.monitor];
                let image = self
                    .exporter
                    .flatten(
                        (&self.graphics, &screen.fonts, screen.scale),
                        &screen.desktop,
                        s.rect,
                        &self.marks,
                    )
                    .map_err(|e| format!("Flatten capture: {e}"))?;
                let png = self
                    .exporter
                    .png(&image)
                    .map_err(|e| format!("Encode capture PNG: {e}"))?;
                let outcome = if button == Button::Copy {
                    export::copy(screen.window.0, &image, &png)
                        .map_err(|e| format!("Copy capture: {e}"))?;
                    CaptureOutcome::Copied
                } else {
                    let path = export::save(&self.opts.save_dir, &png).map_err(|e| {
                        format!("Save capture to {}: {e}", self.opts.save_dir.display())
                    })?;
                    CaptureOutcome::Saved(path)
                };
                return Ok(Some(outcome));
            }
            Button::Undo => {
                self.palette = false;
                self.undo();
            }
            Button::Color => {
                self.finish_text();
                self.palette = !self.palette;
            }
            Button::Tool(tool) => {
                self.finish_text();
                self.palette = false;
                self.tool = (self.tool != Some(tool)).then_some(tool);
            }
        }
        Ok(None)
    }

    fn push_mark(&mut self, mark: Mark) {
        self.marks.push(mark);
        self.redo.clear();
    }

    fn undo(&mut self) {
        if self.text.take().is_none() {
            if let Some(mark) = self.marks.pop() {
                self.redo.push(mark);
            }
        }
    }

    fn finish_text(&mut self) {
        let Some(mark) = self.text.take() else { return };
        if matches!(&mark.shape, Shape::Text(_, text) if text.iter().any(|c| *c > 32)) {
            self.push_mark(mark);
        }
    }

    fn type_unit(&mut self, unit: u16) -> bool {
        let Some(Mark {
            shape: Shape::Text(_, text),
            ..
        }) = &mut self.text
        else {
            return false;
        };
        match unit {
            8 => {
                if text.pop().is_some_and(|c| (0xDC00..=0xDFFF).contains(&c))
                    && text.last().is_some_and(|c| (0xD800..=0xDBFF).contains(c))
                {
                    text.pop();
                }
            }
            13 => text.push(10),
            32..=0xFFFD if unit != 127 => text.push(unit),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_closes_hidden_overlays_twice() -> Result<(), String> {
        let opts = CaptureOptions {
            default_color: 0xE5484D,
            accent: 0x72DDB5,
            save_dir: Default::default(),
            qr_only: false,
        };
        for _ in 0..2 {
            let mut windows = Vec::new();
            let outcome = run_overlay(&opts, |session| {
                for index in 0..session.screens.len() {
                    let hwnd = session.screens[index].window.0;
                    assert!(!unsafe { IsWindowVisible(hwnd) }.as_bool());
                    session.paint(index)?;
                    windows.push(hwnd);
                }
                unsafe {
                    PostMessageW(
                        Some(windows[0]),
                        WM_KEYDOWN,
                        WPARAM(VK_ESCAPE.0 as usize),
                        LPARAM(1),
                    )
                }
                .map_err(|e| format!("Post Escape: {e}"))
            })?;
            assert_eq!(outcome, CaptureOutcome::Cancelled);
            assert!(
                windows
                    .into_iter()
                    .all(|hwnd| !unsafe { IsWindow(Some(hwnd)) }.as_bool())
            );
        }
        Ok(())
    }
}
