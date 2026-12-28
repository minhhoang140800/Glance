//! Settings window: drawn with the same Direct2D style as the panel. Pages: General, Panel & bar,
//! Devices, Actions, About & updates. Text snippets are edited in two native EDIT controls.
use crate::app::{with_app, App, UpdateState};
use crate::config::{Action, Hotkey, MButton, MetricKind, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
use crate::gfx::*;
use crate::ui::{Hit, Id, Surface};
use crate::views;
use crate::win;
use std::cell::Cell;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Controls::{SetWindowTheme, EM_LIMITTEXT, EM_SCROLLCARET, EM_SETSEL, WM_MOUSELEAVE};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const PAGE_GENERAL: usize = 0;
pub const PAGE_PANEL: usize = 1;
pub const PAGE_DEVICES: usize = 2;
/// Mouse settings sit on the Devices page, below the battery list.
pub const PAGE_MOUSE: usize = PAGE_DEVICES;
pub const PAGE_ACTIONS: usize = 3;
pub const PAGE_ABOUT: usize = 4;
const PAGES: [&str; 5] = ["General", "Panel & bar", "Devices", "Actions", "About & updates"];
/// Stage LED colours offered when a mouse has them (click a stage dot to cycle).
const STAGE_COLORS: [u32; 8] = [0xE5484D, 0xF5A524, 0xF7D154, 0x46A758, 0x3E8EED, 0x8E4EC6, 0x72DDB5, 0xF1F3F6];
const PEN_COLORS: [(u32, &str); 6] = [(0xE5484D, "Red"), (0xF5A524, "Orange"), (0xF7D154, "Yellow"), (0x46A758, "Green"), (0x3E8EED, "Blue"), (0x111111, "Black")];

/// Default (and smallest) size of the window, in DIPs.
const W: f32 = 760.0;
const H: f32 = 540.0;
/// Content column is never wider than this; a wider window centres it.
const MAX_CW: f32 = 680.0;

thread_local! {
    /// Client size of the Settings window in DIPs, updated at each paint (the window can be resized).
    static VIEW: Cell<(f32, f32)> = const { Cell::new((W, H)) };
}
fn view_h() -> f32 { VIEW.with(|v| v.get().1) }
const NAV_W: f32 = 176.0;
const ROW: f32 = 48.0;

thread_local! {
    static EDIT_HWNDS: Cell<(isize, isize)> = const { Cell::new((0, 0)) };
    static RENAME_HWND: Cell<isize> = const { Cell::new(0) };
}

/// Posted to the Settings window by the device-name field: wParam 1 = keep (Enter), 0 = cancel (Esc).
const WM_RENAME_DONE: u32 = WM_APP + 40;

#[derive(Clone, Debug, PartialEq)]
enum Cmd {
    Page(usize),
    Autostart,
    ChangeHotkey(bool),
    FixPrintScreen,
    PickSaveDir,
    Pen(u32),
    FullscreenHide,
    MetricPanel(usize),
    MetricBar(usize),
    MetricMove(usize, bool),
    TogglePanel,
    ToggleBar,
    TogglePin,
    ToggleTrayCapture,
    DevPanel(usize),
    DevBar(usize),
    DevThreshold(usize, i32),
    DevTray(usize),
    TrayStyle(bool),
    DevIcon(usize),
    DevRename(usize),
    DevMove(usize, bool),
    DevForget(usize),
    NewDevices,
    Rescan,
    ActMove(usize, bool),
    ActRemove(usize),
    ActEdit(usize),
    Add(u8),
    EditorSave,
    Row(u8, usize),
    EditorCancel,
    CheckUpdates,
    InstallUpdate,
    AutoUpdate,
    OpenLogs,
    MouseTab(usize),
    MouseStage(usize),
    MouseDpiEdit(usize),
    MouseDpiAdd,
    MouseDpiRemove,
    MouseRate(u16),
    MouseOpt(String, u32),
    MouseColor(usize),
    DevTab(usize, Option<usize>),
    BtnSel(MButton),
    BindTab(u8),
    BindMenu(MButton),
    MenuGroup(usize),
    KbdLight(usize, glance_mouse::akko::Light),
    KbdView(u8),
    KbdLayer(bool),
    KbdKey(u8),
    KbdBrush(u32),
    KbdFill,
    KbdSendPicture(usize),
    KbdLoadKeys(usize),
    KbdSaveKeys(usize),
    KbdRecord,
    KbdDefault(usize),
    KbdSet(u8, glance_mouse::akko::KeyCode),
    MenuPick(MButton, String),
    BindSet(MButton, String),
    BindRecord(MButton),
    BindStepRemove(MButton, usize),
    BindDelayCycle(MButton, usize),
    MouseRepeat(MButton),
    MouseInterval(MButton, i32),
    MouseAppAdd,
    MouseAppQuick(String),
    MouseAppRemove(usize),
    /// Glance sets this mouse / keyboard (key) or leaves it to its own app.
    DevControl(String),
    MouseRescan,
    /// Controller (key): button slot -> previous / next choice.
    PadMap(String, u8, i32),
    PadTurbo(String, u8),
    PadTurboSpeed(String, u8),
    /// Macro index: back button -> previous / next, on / off, edit its steps.
    PadMacroKey(String, usize, i32),
    PadMacroOn(String, usize),
    PadMacroEdit(String, usize),
    PadSave(String),
    PadUndo(String),
    PadRead(String),
}

/// What the one-line field is editing.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Field { Device, Dpi(usize), PadMacro(usize, usize) }

struct Editor { index: Option<usize>, label: HWND, text: HWND, font: HFONT }

/// One-line field over a device name in Settings › Devices.
struct Rename { index: usize, edit: HWND, font: HFONT, placed: bool, field: Field }

pub struct Settings {
    pub surface: Surface,
    pub page: usize,
    scroll: f32,
    content_h: f32,
    cmds: Vec<Cmd>,
    capturing_key: Option<bool>,
    /// Row cards drawn last frame: (list, index, rect) for drag-to-reorder.
    rows: Vec<(u8, usize, R)>,
    row_drag: Option<RowDrag>,
    pub message: Option<(String, bool)>,
    editor: Option<Editor>,
    rename: Option<Rename>,
    autostart: Option<bool>,
    /// Settings › Mouse: index into cfg.mice and the profile tab shown.
    pub mouse_sel: usize,
    pub mouse_tab: usize,
    /// Placed and sized once; later opens keep the size and place the user gave it.
    sized: bool,
    first_show: bool,
    /// Settings › Devices: selected device tab, mouse button and its assignment tab (0 commands,
    /// 1 keys, 2 macro), and a key capture in progress (button, recording a macro).
    dev_sel: usize,
    btn_sel: MButton,
    bind_tab: u8,
    bind_capture: Option<(MButton, bool)>,
    /// When the last key was recorded (the pause before the next one becomes a step).
    last_key_at: Option<std::time::Instant>,
    /// Commands menu open for this button, and the group shown on its right.
    menu: Option<(MButton, usize)>,
    /// Keyboard tab: index into the keyboards, colours (0) or keys (1), Fn layer, chosen key, brush
    /// colour, recording a key, and the (layer, slot) pairs changed but not saved yet.
    kbd_sel: Option<usize>,
    kbd_view: u8,
    kbd_fn: bool,
    kbd_slot: Option<u8>,
    kbd_brush: u32,
    kbd_capture: bool,
}

#[derive(Clone, Copy)]
struct KbdView<'a> { view: u8, fn_layer: bool, slot: Option<u8>, brush: u32, capture: bool, pending: Option<&'a [(bool, u8)]> }

impl Settings {
    pub fn create(app: &App) -> Settings {
        let title = win::wide("Glance Settings");
        let hwnd = unsafe {
            CreateWindowExW(WS_EX_APPWINDOW, win::CLASS, PCWSTR(title.as_ptr()), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                CW_USEDEFAULT, CW_USEDEFAULT, 100, 100, None, None, Some(win::hinstance()), None).unwrap_or_default()
        };
        win::style_dark(hwnd, true);
        let _ = app;
        Settings { surface: Surface::new(hwnd), page: 0, scroll: 0.0, content_h: 0.0, cmds: Vec::new(), capturing_key: None, rows: Vec::new(), row_drag: None, message: None, editor: None, rename: None, autostart: crate::elevate::autostart_enabled(), mouse_sel: usize::MAX, mouse_tab: 0, sized: false, first_show: true, dev_sel: 0, btn_sel: MButton::Middle, bind_tab: 0, bind_capture: None, last_key_at: None, menu: None, kbd_sel: None, kbd_view: 0, kbd_fn: false, kbd_slot: None, kbd_brush: STAGE_COLORS[6], kbd_capture: false }
    }

    pub fn owns(&self, hwnd: HWND) -> bool {
        hwnd == self.surface.hwnd || self.editor.as_ref().map(|e| e.label == hwnd || e.text == hwnd).unwrap_or(false)
            || self.rename.as_ref().map(|r| r.edit == hwnd).unwrap_or(false)
    }

    pub fn show(&mut self) {
        let hwnd = self.surface.hwnd;
        if !win::is_visible(hwnd) && !self.sized {
            self.sized = true;
            let (cx, cy) = win::cursor();
            let m = win::monitor_at(cx, cy);
            let s = m.dpi / 96.0;
            let mut rc = RECT { left: 0, top: 0, right: (W * s) as i32, bottom: (H * s) as i32 };
            unsafe { let _ = windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi(&mut rc, WS_OVERLAPPEDWINDOW, false, WS_EX_APPWINDOW, m.dpi as u32); }
            // Small or high-DPI screens: never taller or wider than the work area (content scrolls).
            let (w, h) = ((rc.right - rc.left).min(m.work.right - m.work.left), (rc.bottom - rc.top).min(m.work.bottom - m.work.top));
            let x = (m.work.left + m.work.right - w) / 2;
            let y = (m.work.top + m.work.bottom - h) / 2;
            unsafe { let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER); }
            self.surface.resize_canvas();
        }
        self.autostart = crate::elevate::autostart_enabled();
        unsafe {
            // Keep the state the user gave it (maximized stays maximized); a minimized one comes back.
            let how = if IsIconic(hwnd).as_bool() { SW_RESTORE } else if win::is_visible(hwnd) { SW_SHOWNA } else if self.first_show { SW_SHOWNORMAL } else { SW_SHOW };
            self.first_show = false;
            let _ = ShowWindow(hwnd, how);
            let _ = SetForegroundWindow(hwnd);
        }
        win::invalidate(hwnd);
    }

    fn close_editor(&mut self) {
        if let Some(e) = self.editor.take() {
            unsafe {
                let _ = DestroyWindow(e.label);
                let _ = DestroyWindow(e.text);
                let _ = DeleteObject(e.font.into());
            }
            EDIT_HWNDS.with(|c| c.set((0, 0)));
        }
    }

    fn open_editor(&mut self, index: Option<usize>, label: &str, text: &str) {
        self.close_editor();
        let hwnd = self.surface.hwnd;
        let s = win::dpi_of(hwnd) / 96.0;
        let mk = |multi: bool, content: &str| unsafe {
            let mut style = WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32);
            if multi { style |= WS_VSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32); style &= !WINDOW_STYLE(ES_AUTOHSCROLL as u32); }
            let t = win::wide(&content.replace("\r\n", "\n").replace('\n', "\r\n"));
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), PCWSTR(t.as_ptr()), style, 0, 0, 10, 10, Some(hwnd), None, Some(win::hinstance()), None).unwrap_or_default()
        };
        let label_h = mk(false, label);
        let text_h = mk(true, text);
        let face = win::wide("Segoe UI");
        let font = unsafe { CreateFontW(-((14.0 * s) as i32), 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_TT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, (VARIABLE_PITCH.0 | FF_SWISS.0) as u32, PCWSTR(face.as_ptr())) };
        unsafe {
            for h in [label_h, text_h] {
                SendMessageW(h, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
                let _ = SetWindowTheme(h, w!("DarkMode_CFD"), PCWSTR::null());
            }
            let _ = SetFocus(Some(text_h));
        }
        EDIT_HWNDS.with(|c| c.set((label_h.0 as isize, text_h.0 as isize)));
        self.editor = Some(Editor { index, label: label_h, text: text_h, font });
        self.page = PAGE_ACTIONS;
        win::invalidate(hwnd);
    }

    fn close_rename(&mut self) {
        if let Some(r) = self.rename.take() {
            RENAME_HWND.with(|c| c.set(0));
            unsafe {
                let _ = SetFocus(Some(self.surface.hwnd));
                let _ = DestroyWindow(r.edit);
                let _ = DeleteObject(r.font.into());
            }
        }
    }

    fn open_rename(&mut self, index: usize, name: &str) { self.open_field(Field::Device, index, name); }

    fn open_field(&mut self, field: Field, index: usize, name: &str) {
        self.close_rename();
        let hwnd = self.surface.hwnd;
        let s = win::dpi_of(hwnd) / 96.0;
        let t = win::wide(name);
        let style = WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32);
        let edit = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), PCWSTR(t.as_ptr()), style, 0, 0, 10, 10, Some(hwnd), None, Some(win::hinstance()), None).unwrap_or_default() };
        let face = win::wide("Segoe UI");
        let font = unsafe { CreateFontW(-((13.0 * s) as i32), 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_TT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, (VARIABLE_PITCH.0 | FF_SWISS.0) as u32, PCWSTR(face.as_ptr())) };
        unsafe {
            SendMessageW(edit, EM_LIMITTEXT, Some(WPARAM(if matches!(field, Field::PadMacro(..)) { 1500 } else { 60 })), None);
            SendMessageW(edit, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            let _ = SetWindowTheme(edit, w!("DarkMode_CFD"), PCWSTR::null());
            let _ = SetFocus(Some(edit));
        }
        RENAME_HWND.with(|c| c.set(edit.0 as isize));
        self.rename = Some(Rename { index, edit, font, placed: false, field });
        win::invalidate(hwnd);
    }

    fn place_rename(&mut self, r: R) {
        let s = win::dpi_of(self.surface.hwnd) / 96.0;
        let Some(e) = self.rename.as_mut() else { return };
        // Centre the text line in the box: an EDIT draws its line at the top.
        let line = unsafe {
            let dc = GetDC(Some(e.edit));
            let old = SelectObject(dc, e.font.into());
            let mut tm = TEXTMETRICW::default();
            let _ = GetTextMetricsW(dc, &mut tm);
            SelectObject(dc, old);
            ReleaseDC(Some(e.edit), dc);
            tm.tmHeight
        };
        let (x, w) = ((r.x * s) as i32, (r.w * s) as i32);
        let (top, bottom) = ((r.y * s) as i32, ((r.y + r.h) * s) as i32);
        let h = line.min(bottom - top).max(1);
        let y = top + (bottom - top - h) / 2;
        if !e.placed {
            // Created 10 px wide, the field had scrolled to the end of the name. Select the whole name while
            // the field is wide enough to show all of it, then give it its size: it keeps showing the start.
            e.placed = true;
            unsafe {
                let _ = SetWindowPos(e.edit, None, x, y, 4000, h, SWP_NOZORDER | SWP_NOACTIVATE);
                SendMessageW(e.edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(0)));
                SendMessageW(e.edit, EM_SCROLLCARET, None, None);
                SendMessageW(e.edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            }
        }
        unsafe { let _ = SetWindowPos(e.edit, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE); }
    }

    fn place_editor(&self, label_r: R, text_r: R) {
        let Some(e) = &self.editor else { return };
        let s = win::dpi_of(self.surface.hwnd) / 96.0;
        let px = |r: R| ((r.x * s) as i32, (r.y * s) as i32, (r.w * s) as i32, (r.h * s) as i32);
        unsafe {
            let (x, y, w, h) = px(label_r);
            let _ = SetWindowPos(e.label, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            let (x, y, w, h) = px(text_r);
            let _ = SetWindowPos(e.text, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

fn edit_text(h: HWND) -> String {
    unsafe {
        let n = GetWindowTextLengthW(h);
        let mut buf = vec![0u16; n as usize + 1];
        let got = GetWindowTextW(h, &mut buf);
        String::from_utf16_lossy(&buf[..got as usize]).replace("\r\n", "\n")
    }
}

/// Ctrl+A in the snippet editor; Tab moves between its two fields.
pub fn pre_translate(msg: &MSG) -> bool {
    let r = RENAME_HWND.with(|c| c.get());
    if r != 0 && msg.hwnd.0 as isize == r && msg.message == WM_KEYDOWN {
        let vk = msg.wParam.0;
        if vk == VK_RETURN.0 as usize || vk == VK_ESCAPE.0 as usize {
            let keep = vk == VK_RETURN.0 as usize;
            unsafe { let _ = PostMessageW(GetParent(msg.hwnd).ok(), WM_RENAME_DONE, WPARAM(keep as usize), LPARAM(0)); }
            return true;
        }
        if vk == 'A' as usize && unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 {
            unsafe { SendMessageW(msg.hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1))); }
            return true;
        }
    }
    let (l, t) = EDIT_HWNDS.with(|c| c.get());
    if l == 0 { return false; }
    let h = msg.hwnd.0 as isize;
    if (h == l || h == t) && msg.message == WM_KEYDOWN {
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        if ctrl && msg.wParam.0 == 'A' as usize {
            unsafe { SendMessageW(msg.hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1))); }
            return true;
        }
        if msg.wParam.0 == VK_TAB.0 as usize {
            let next = if h == l { t } else { l };
            unsafe { let _ = SetFocus(Some(HWND(next as _))); }
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------- drawing

struct Ctx<'a> { c: &'a mut Canvas, hits: &'a mut Vec<Hit>, cmds: &'a mut Vec<Cmd>, hover: Id }

impl Ctx<'_> {
    fn id(&mut self, cmd: Cmd) -> Id { self.cmds.push(cmd); Id::S(self.cmds.len() as u32 - 1) }
    fn hot(&self, id: Id) -> bool { self.hover == id }

    fn button(&mut self, r: R, text: &str, cmd: Cmd, primary: bool, tip: &str) {
        let id = self.id(cmd);
        let hot = self.hot(id);
        if primary { self.c.fill(r, 8.0, if hot { 0x86E6C3 } else { MINT }); } else { self.c.fill(r, 8.0, if hot { 0x2C323D } else { CARD_HOVER }); self.c.stroke(r, 8.0, LINE, 1.0); }
        self.c.text(text, r, Font::Label, if primary { BG } else { TEXT }, Align::Center);
        self.hits.push(Hit { id, r, tip: tip.into(), focusable: true });
    }

    fn icon_button(&mut self, r: R, icon: Icon, cmd: Cmd, tip: &str, enabled: bool) {
        let id = self.id(cmd);
        if enabled && self.hot(id) { self.c.fill(r, 7.0, CARD_HOVER); }
        self.c.icon(icon, r.cx(), r.cy(), 17.0, if enabled { TEXT } else { 0x3A404A });
        if enabled { self.hits.push(Hit { id, r, tip: tip.into(), focusable: true }); }
    }

    fn toggle(&mut self, x: f32, cy: f32, on: bool, cmd: Cmd, tip: &str) {
        let id = self.id(cmd);
        let r = R::new(x, cy - 11.0, 40.0, 22.0);
        self.c.fill(r, 11.0, if on { MINT } else { if self.hot(id) { 0x3A404A } else { 0x2E343E } });
        let kx = if on { r.right() - 11.0 } else { r.x + 11.0 };
        self.c.circle(kx, cy, 7.5, if on { BG } else { TEXT }, 0.0, true);
        self.hits.push(Hit { id, r: R::new(x - 4.0, cy - 16.0, 48.0, 32.0), tip: tip.into(), focusable: true });
    }

    fn check(&mut self, x: f32, cy: f32, on: bool, cmd: Cmd, tip: &str) {
        let id = self.id(cmd);
        let r = R::new(x, cy - 9.0, 18.0, 18.0);
        if on { self.c.fill(r, 5.0, MINT); self.c.icon(Icon::Check, r.cx(), r.cy(), 14.0, BG); } else { self.c.stroke(r, 5.0, if self.hot(id) { MUTED } else { 0x4A515C }, 1.5); }
        self.hits.push(Hit { id, r: r.inset(-6.0), tip: tip.into(), focusable: true });
    }

    fn label(&mut self, x: f32, y: f32, w: f32, title: &str, sub: &str) {
        if sub.is_empty() {
            self.c.text(title, R::new(x, y, w, ROW), Font::Label, TEXT, Align::Left);
        } else {
            self.c.text(title, R::new(x, y + 5.0, w, 22.0), Font::Label, TEXT, Align::Left);
            self.c.text(sub, R::new(x, y + 24.0, w, 18.0), Font::Small, MUTED, Align::Left);
        }
    }

    fn heading(&mut self, x: f32, y: f32, text: &str) { self.c.text(text, R::new(x, y, 400.0, 30.0), Font::Title, TEXT, Align::Left); }
    fn divider(&mut self, x: f32, y: f32, w: f32) { self.c.line(x, y, x + w, y, LINE, 1.0); }
}

fn paint(app: &mut App) {
    let Some(st) = app.settings.as_mut() else { return };
    let hwnd = st.surface.hwnd;
    let mut ps = PAINTSTRUCT::default();
    unsafe { BeginPaint(hwnd, &mut ps); }
    if !st.surface.ensure_canvas() { unsafe { let _ = EndPaint(hwnd, &ps); } return; }
    let mut hits = Vec::new();
    let mut cmds = Vec::new();
    let hover = st.surface.hover;
    let focus = st.surface.focused();
    let snap = app.shared.snapshot();
    let update = app.update.lock().unwrap().clone();
    let cfg = app.cfg.clone();
    let hotkey_errors = app.hotkey_errors.clone();
    let page = st.page;
    let scroll = st.scroll;
    let capturing = st.capturing_key;
    let message = st.message.clone();
    let autostart = st.autostart;
    let editor_open = st.editor.is_some();
    let renaming = st.rename.as_ref().filter(|r| r.field == Field::Device).map(|r| r.index);
    let field_open = st.rename.as_ref().map(|r| r.field);
    let (mouse_tab, dev_sel, btn_sel, bind_tab, bind_capture, menu) = (st.mouse_tab, st.dev_sel, st.btn_sel, st.bind_tab, st.bind_capture, st.menu);
    let mut menu_hot: Option<usize> = None;
    let mut tab_kbd: Option<usize> = None;
    let kv = KbdView { view: st.kbd_view, fn_layer: st.kbd_fn, slot: st.kbd_slot, brush: st.kbd_brush, capture: st.kbd_capture, pending: None };
    let mut tab_mouse: Option<usize> = None;
    let mice = app.mice.snapshot();
    let recent = app.mice.recent.clone();
    let mut rename_rect = None;
    let drag = st.row_drag.filter(|d| d.active);
    let mut rows: Vec<(u8, usize, R)> = Vec::new();
    let mut editor_rects = None;
    let content_h;
    {
        let c = st.surface.canvas.as_mut().unwrap();
        c.begin(BG);
        let (ww, hh) = {
            let mut rc = RECT::default();
            unsafe { let _ = GetClientRect(hwnd, &mut rc); }
            let k = win::dpi_of(hwnd) / 96.0;
            ((rc.right as f32 / k).max(W * 0.5), (rc.bottom as f32 / k).max(H * 0.5))
        };
        VIEW.with(|v| v.set((ww, hh)));
        let mut x = Ctx { c, hits: &mut hits, cmds: &mut cmds, hover };
        // Navigation
        x.c.fill(R::new(0.0, 0.0, NAV_W, hh), 0.0, 0x111419);
        x.c.logo(28.0, 32.0, 22.0);
        x.c.text("Glance", R::new(46.0, 16.0, 120.0, 32.0), Font::Title, TEXT, Align::Left);
        for (i, name) in PAGES.iter().enumerate() {
            let r = R::new(10.0, 68.0 + i as f32 * 40.0, NAV_W - 20.0, 34.0);
            let id = x.id(Cmd::Page(i));
            if i == page { x.c.fill(r, 8.0, CARD_HOVER); x.c.fill(R::new(r.x, r.y + 9.0, 3.0, 16.0), 1.5, MINT); } else if x.hot(id) { x.c.fill(r, 8.0, CARD); }
            x.c.text(name, R::new(r.x + 14.0, r.y, r.w - 20.0, r.h), Font::Label, if i == page { TEXT } else { MUTED }, Align::Left);
            if i == PAGE_ABOUT && matches!(update, UpdateState::Available(_)) { x.c.circle(r.right() - 14.0, r.cy(), 3.5, MINT, 0.0, true); }
            x.hits.push(Hit { id, r, tip: String::new(), focusable: true });
        }

        // Content
        let avail = ww - NAV_W - 56.0;
        let cw = avail.min(MAX_CW);
        let cx = NAV_W + 28.0 + ((avail - cw) / 2.0).max(0.0);
        let clip = R::new(NAV_W, 0.0, ww - NAV_W, hh);
        x.c.push_clip(clip);
        let mut y = 22.0 - scroll;
        let start = y;
        match page {
            PAGE_GENERAL => {
                x.heading(cx, y, "General"); y += 44.0;
                x.label(cx, y, cw - 60.0, "Start Glance when I sign in", "");
                match autostart {
                    Some(on) => x.toggle(cx + cw - 40.0, y + ROW / 2.0, on, Cmd::Autostart, ""),
                    None => { x.c.text("Not installed", R::new(cx + cw - 120.0, y, 120.0, ROW), Font::Small, MUTED, Align::Right); }
                }
                y += ROW + 8.0; x.divider(cx, y, cw); y += 8.0;
                for (capture, title, hk) in [(false, "Open panel", cfg.panel_hotkey), (true, "Capture region", cfg.capture_hotkey)] {
                    let failed = hotkey_errors.iter().any(|e| e.starts_with(&hk.text()));
                    let sub = if capturing == Some(capture) { "Press the new shortcut, Esc to cancel" } else if failed { "Unavailable: used by Windows or another app" } else { "" };
                    x.label(cx, y, cw - 260.0, title, sub);
                    let key_r = R::new(cx + cw - 250.0, y + 9.0, 150.0, 30.0);
                    x.c.fill(key_r, 7.0, CARD);
                    let ktxt = if capturing == Some(capture) { "…".to_string() } else { hk.text() };
                    x.c.text(&ktxt, key_r, Font::Label, if failed { ORANGE } else { TEXT }, Align::Center);
                    x.button(R::new(cx + cw - 90.0, y + 9.0, 90.0, 30.0), "Change", Cmd::ChangeHotkey(capture), false, "");
                    y += ROW;
                }
                if hotkey_errors.iter().any(|e| e.starts_with("Print Screen")) {
                    x.label(cx, y, cw - 140.0, "Print Screen opens Snipping Tool", "");
                    x.button(R::new(cx + cw - 120.0, y + 9.0, 120.0, 30.0), "Use for Glance", Cmd::FixPrintScreen, true, "");
                    y += ROW;
                }
                y += 8.0; x.divider(cx, y, cw); y += 8.0;
                let dir = cfg.save_dir().to_string_lossy().into_owned();
                x.label(cx, y, cw - 110.0, "Save captures to", &crate::config::short(&dir, 60));
                x.button(R::new(cx + cw - 90.0, y + 9.0, 90.0, 30.0), "Change", Cmd::PickSaveDir, false, "");
                y += ROW;
                x.label(cx, y, 200.0, "Default pen color", "");
                for (i, (col, name)) in PEN_COLORS.iter().enumerate() {
                    let r = R::new(cx + cw - (PEN_COLORS.len() - i) as f32 * 34.0 + 6.0, y + 12.0, 24.0, 24.0);
                    let id = x.id(Cmd::Pen(*col));
                    x.c.circle(r.cx(), r.cy(), 10.0, *col, 0.0, true);
                    if *col == 0x111111 { x.c.circle(r.cx(), r.cy(), 10.0, 0x4A515C, 1.0, false); }
                    if cfg.pen_color == *col { x.c.circle(r.cx(), r.cy(), 13.5, TEXT, 1.5, false); } else if x.hot(id) { x.c.circle(r.cx(), r.cy(), 13.5, MUTED, 1.0, false); }
                    x.hits.push(Hit { id, r, tip: (*name).into(), focusable: true });
                }
                y += ROW;
                x.label(cx, y, cw - 60.0, "Hide the bar when an app is full screen", "");
                x.toggle(cx + cw - 40.0, y + ROW / 2.0, cfg.hide_on_fullscreen, Cmd::FullscreenHide, "");
                y += ROW;
                x.label(cx, y, cw - 60.0, "Screenshot icon on taskbar", "");
                x.toggle(cx + cw - 40.0, y + ROW / 2.0, cfg.tray_capture, Cmd::ToggleTrayCapture, "");
                y += ROW;
            }
            PAGE_PANEL => {
                x.heading(cx, y, "Panel & bar"); y += 44.0;
                x.label(cx, y, cw - 60.0, "Show panel", "");
                x.toggle(cx + cw - 40.0, y + ROW / 2.0, cfg.panel_visible, Cmd::TogglePanel, "");
                y += ROW;
                x.label(cx, y, cw - 60.0, "Show compact bar", "");
                x.toggle(cx + cw - 40.0, y + ROW / 2.0, cfg.bar_visible, Cmd::ToggleBar, "");
                y += ROW;
                x.label(cx, y, cw - 60.0, "Pin panel on top", "");
                x.toggle(cx + cw - 40.0, y + ROW / 2.0, cfg.pinned, Cmd::TogglePin, "");
                y += ROW + 12.0;
                x.c.text("Metrics", R::new(cx, y, 200.0, 24.0), Font::Small, MUTED, Align::Left);
                x.c.text("Panel", R::new(cx + cw - 196.0, y, 50.0, 24.0), Font::Small, MUTED, Align::Center);
                x.c.text("Bar", R::new(cx + cw - 140.0, y, 50.0, 24.0), Font::Small, MUTED, Align::Center);
                y += 26.0;
                for (i, m) in cfg.metrics.iter().enumerate() {
                    let card = R::new(cx, y, cw, 44.0);
                    row_card(&mut x, &mut rows, drag, 0, i, card);
                    let item = views::metric_item(m.kind, &snap);
                    x.c.icon(item.icon, cx + 24.0, card.cy(), 20.0, TEXT);
                    x.c.text(m.kind.label(), R::new(cx + 46.0, y, 200.0, 44.0), Font::Label, TEXT, Align::Left);
                    x.c.text(&item.value, R::new(cx + cw - 300.0, y, 100.0, 44.0), Font::Label, MUTED, Align::Right);
                    x.check(cx + cw - 180.0, card.cy(), m.panel, Cmd::MetricPanel(i), "Show in panel");
                    x.check(cx + cw - 124.0, card.cy(), m.bar, Cmd::MetricBar(i), "Show in bar");
                    y += 50.0;
                }
            }
            PAGE_DEVICES => {
                x.heading(cx, y, "Devices"); y += 44.0;
                let tabs = device_tabs(&cfg, &snap, &mice);
                if tabs.is_empty() {
                    let t = if snap.battery_ready || mice.scanned { "No devices found" } else { "Scanning…" };
                    x.c.text(t, R::new(cx, y, cw, 30.0), Font::Label, MUTED, Align::Left);
                    y += 40.0;
                } else {
                    let sel = dev_sel.min(tabs.len() - 1);
                    // One tab per device; battery devices drag sideways to reorder.
                    let mut px = cx;
                    for (ti, t) in tabs.iter().enumerate() {
                        let name = crate::config::short(&t.name, 18);
                        let w = (52.0 + name.chars().count() as f32 * 6.6).max(96.0);
                        if px + w > cx + cw && px > cx { px = cx; y += 52.0; }
                        let r = R::new(px, y, w, 44.0);
                        let id = x.id(Cmd::DevTab(ti, t.dev));
                        let on = ti == sel;
                        let dragged = drag.map(|d| d.list == 1 && Some(d.from) == t.dev).unwrap_or(false);
                        x.c.fill(r, 9.0, if on || dragged { CARD_HOVER } else if x.hot(id) { CARD } else { 0x171A20 });
                        if on || dragged { x.c.stroke(r, 9.0, MINT, 1.0); }
                        x.c.icon(t.icon, r.x + 20.0, r.cy(), 17.0, if on { TEXT } else { MUTED });
                        x.c.text(&name, R::new(r.x + 36.0, r.y + 4.0, r.w - 40.0, 20.0), Font::Small, if on { TEXT } else { MUTED }, Align::Left);
                        x.c.text(&t.sub, R::new(r.x + 36.0, r.y + 22.0, r.w - 40.0, 18.0), Font::Tiny, MUTED, Align::Left);
                        x.hits.push(Hit { id, r, tip: t.name.clone(), focusable: true });
                        if let Some(i) = t.dev { rows.push((1, i, r)); }
                        px += w + 8.0;
                    }
                    y += 58.0;
                    let t = &tabs[sel];
                    tab_mouse = t.mouse;
                    if let Some(i) = t.dev { y = device_card(&mut x, &cfg, &snap, i, renaming, &mut rename_rect, cx, cw, y); }
                    tab_kbd = t.kbd;
                    if let Some(ki) = t.kbd { if let Some(k) = mice.keyboards.get(ki) { let kc = cfg.keyboards.iter().find(|c| c.key == k.kb.key); y = paint_keyboard(&mut x, ki, k, kc, KbdView { pending: Some(&k.pending), ..kv }, cx, cw, y, cfg.controls(&k.kb.key)); } }
                    if let Some(pi) = t.pad { if let Some(p) = mice.pads.get(pi) { y = paint_pad(&mut x, pi, p, cfg.controls(&p.pad.key), field_open, cx, cw, y, &mut rename_rect, crate::mouse::pad_app_running()); } }
                    if let Some(m) = t.mouse {
                        y += 8.0;
                        let v = MouseView { sel: m, tab: mouse_tab, field: field_open, btn: btn_sel, bind_tab, capture: bind_capture, menu };
                        y = paint_mouse(&mut x, &cfg, &mice, &recent, v, cx, cw, y, &mut rename_rect);
                    }
                }
                // Options for every device, at the bottom.
                y += 12.0; x.divider(cx, y, cw); y += 8.0;
                x.label(cx, y, cw - 160.0, "Wireless device batteries", "");
                x.button(R::new(cx + cw - 100.0, y + 9.0, 100.0, 30.0), "Scan now", Cmd::Rescan, false, "");
                y += ROW;
                x.label(cx, y, cw - 60.0, "Show new devices automatically", "");
                x.toggle(cx + cw - 40.0, y + ROW / 2.0, cfg.show_new_devices, Cmd::NewDevices, "");
                y += ROW;
                x.label(cx, y, cw - 250.0, "Tray style", "");
                x.button(R::new(cx + cw - 236.0, y + 9.0, 96.0, 30.0), "Icons", Cmd::TrayStyle(false), !cfg.tray_strip, "Device icon and number as tray icons");
                x.button(R::new(cx + cw - 132.0, y + 9.0, 132.0, 30.0), "Taskbar strip", Cmd::TrayStyle(true), cfg.tray_strip, "Icon and percentage side by side on the taskbar");
                y += ROW;
            }
            PAGE_ACTIONS => {
                x.heading(cx, y, "Actions"); y += 44.0;
                let adds: [(u8, Icon, &str); 9] = [(0, Icon::Apps, "App"), (1, Icon::Folder, "Folder"), (2, Icon::Text, "Text"), (3, Icon::Image, "Image"), (4, Icon::Mute, "Mute"), (5, Icon::PlayPause, "Play"), (6, Icon::Next, "Next"), (7, Icon::Capture, "Capture"), (8, Icon::Qr, "QR")];
                let bw = (cw - (adds.len() - 1) as f32 * 8.0) / adds.len() as f32;
                for (i, (k, icon, name)) in adds.iter().enumerate() {
                    let r = R::new(cx + i as f32 * (bw + 8.0), y, bw, 52.0);
                    let id = x.id(Cmd::Add(*k));
                    x.c.fill(r, 9.0, if x.hot(id) { CARD_HOVER } else { CARD });
                    x.c.icon(*icon, r.cx(), r.y + 19.0, 18.0, TEXT);
                    x.c.icon(Icon::Plus, r.right() - 10.0, r.y + 10.0, 10.0, MINT);
                    x.c.text(name, R::new(r.x + 2.0, r.y + 32.0, r.w - 4.0, 16.0), Font::Tiny, MUTED, Align::Center);
                    x.hits.push(Hit { id, r, tip: format!("Add {name}"), focusable: true });
                }
                y += 64.0;
                if editor_open {
                    let card = R::new(cx, y, cw, 200.0);
                    x.c.fill(card, 10.0, CARD);
                    x.c.stroke(card, 10.0, MINT, 1.0);
                    x.c.text("Label", R::new(cx + 14.0, y + 8.0, 200.0, 20.0), Font::Small, MUTED, Align::Left);
                    let lr = R::new(cx + 14.0, y + 30.0, cw - 28.0, 26.0);
                    x.c.text("Text to copy", R::new(cx + 14.0, y + 62.0, 200.0, 20.0), Font::Small, MUTED, Align::Left);
                    let tr = R::new(cx + 14.0, y + 84.0, cw - 28.0, 70.0);
                    x.c.fill(lr.inset(-1.0), 4.0, 0x0E1014);
                    x.c.fill(tr.inset(-1.0), 4.0, 0x0E1014);
                    editor_rects = Some((lr.inset(3.0), tr.inset(3.0)));
                    x.button(R::new(cx + cw - 196.0, y + 162.0, 86.0, 30.0), "Cancel", Cmd::EditorCancel, false, "");
                    x.button(R::new(cx + cw - 100.0, y + 162.0, 86.0, 30.0), "Save", Cmd::EditorSave, true, "");
                    y += 212.0;
                }
                for (i, a) in cfg.actions.iter().enumerate() {
                    let card = R::new(cx, y, cw, 50.0);
                    row_card(&mut x, &mut rows, drag, 2, i, card);
                    let (icon, sub) = match a {
                        Action::App { path, .. } => (Icon::Apps, path.clone()),
                        Action::Folder { path, .. } => (Icon::Folder, if path.is_empty() { "No folder chosen".into() } else { path.clone() }),
                        Action::Mute => (Icon::Mute, "Toggle sound on the default output".into()),
                        Action::PlayPause => (Icon::PlayPause, "Media key".into()),
                        Action::NextTrack => (Icon::Next, "Media key".into()),
                        Action::Capture => (Icon::Capture, format!("Same as {}", cfg.capture_hotkey.text())),
                        Action::QrScan => (Icon::Qr, "Copies the content of a QR code".into()),
                        Action::Text { text, .. } => (Icon::Text, crate::config::short(text, 70)),
                        Action::Image { path, .. } => (Icon::Image, path.clone()),
                    };
                    x.c.icon(icon, cx + 24.0, card.cy(), 19.0, TEXT);
                    x.c.text(&a.title(), R::new(cx + 46.0, y + 5.0, cw - 200.0, 22.0), Font::Label, TEXT, Align::Left);
                    x.c.text(&crate::config::short(&sub, 64), R::new(cx + 46.0, y + 25.0, cw - 200.0, 18.0), Font::Small, MUTED, Align::Left);
                    let editable = matches!(a, Action::App { .. } | Action::Folder { .. } | Action::Text { .. } | Action::Image { .. });
                    if editable { x.button(R::new(cx + cw - 160.0, y + 10.0, 60.0, 30.0), "Edit", Cmd::ActEdit(i), false, ""); }
                    x.icon_button(R::new(cx + cw - 32.0, y + 10.0, 28.0, 30.0), Icon::Trash, Cmd::ActRemove(i), "Remove", true);
                    y += 56.0;
                }
            }
            _ => {
                x.heading(cx, y, "About & updates"); y += 44.0;
                x.c.logo(cx + 22.0, y + 26.0, 40.0);
                x.c.text("Glance", R::new(cx + 56.0, y + 2.0, 300.0, 28.0), Font::Title, TEXT, Align::Left);
                x.c.text(&format!("Version {}", env!("CARGO_PKG_VERSION")), R::new(cx + 56.0, y + 28.0, 300.0, 20.0), Font::Small, MUTED, Align::Left);
                y += 70.0;
                let (title, sub): (String, String) = match &update {
                    UpdateState::Idle => ("Updates".into(), String::new()),
                    UpdateState::Checking => ("Checking for updates…".into(), String::new()),
                    UpdateState::UpToDate => ("Glance is up to date".into(), String::new()),
                    UpdateState::Available(r) => (format!("Glance {} is available", r.version), String::new()),
                    UpdateState::Downloading(d, t) => ("Downloading update…".into(), match t { Some(t) if *t > 0 => format!("{}% of {:.1} MB", d * 100 / t, *t as f64 / 1e6), _ => format!("{:.1} MB", *d as f64 / 1e6) }),
                    UpdateState::Installing => ("Installing…".into(), String::new()),
                    UpdateState::Error(e) => ("Update check failed".into(), crate::config::short(e, 70)),
                };
                x.label(cx, y, cw - 170.0, &title, &sub);
                match &update {
                    UpdateState::Available(_) => x.button(R::new(cx + cw - 150.0, y + 9.0, 150.0, 30.0), "Update now", Cmd::InstallUpdate, true, ""),
                    UpdateState::Checking | UpdateState::Downloading(..) | UpdateState::Installing => {}
                    _ => x.button(R::new(cx + cw - 150.0, y + 9.0, 150.0, 30.0), "Check for updates", Cmd::CheckUpdates, false, ""),
                }
                if let UpdateState::Downloading(d, Some(t)) = &update {
                    let r = R::new(cx, y + ROW + 2.0, cw, 4.0);
                    x.c.fill(r, 2.0, CARD_HOVER);
                    x.c.fill(R::new(r.x, r.y, r.w * (*d as f32 / (*t).max(1) as f32).min(1.0), 4.0), 2.0, MINT);
                }
                y += ROW + 12.0;
                x.label(cx, y, cw - 60.0, "Check for updates automatically", "");
                x.toggle(cx + cw - 40.0, y + ROW / 2.0, cfg.auto_update_check, Cmd::AutoUpdate, "");
                y += ROW + 8.0; x.divider(cx, y, cw); y += 14.0;
                x.button(R::new(cx, y, 150.0, 30.0), "Open log folder", Cmd::OpenLogs, false, "");
                y += 48.0;
            }
        }
        content_h = y - start + 30.0;
        if let Some(d) = drag {
            let same: Vec<R> = rows.iter().filter(|(l, i, _)| *l == d.list && *i != d.from).map(|(_, _, r)| *r).collect();
            let at = drop_index(&rows, &d);
            if d.list == 1 {
                // Device tabs sit in a row: a vertical bar where the tab will land.
                let mark = if same.is_empty() { None } else if at < same.len() { Some((same[at].x - 4.0, same[at].y)) } else { let r = same[same.len() - 1]; Some((r.right() + 4.0, r.y)) };
                if let Some((mx, my)) = mark { x.c.fill(R::new(mx - 1.0, my, 2.0, 44.0), 1.0, MINT); }
            } else {
                let line_y = if same.is_empty() { None } else if at == 0 { Some(same[0].y - 3.0) } else { Some(same[at - 1].bottom() + 3.0) };
                if let Some(ly) = line_y { x.c.fill(R::new(cx, ly - 1.0, cw, 2.0), 1.0, MINT); }
            }
        }
        if let Some(ov) = MENU.with(|m| m.borrow_mut().take()) { menu_hot = draw_menu(&mut x, ov); }
        x.c.pop_clip();
        if let Some((m, warn)) = &message {
            let r = R::new(NAV_W + 20.0, hh - 50.0, ww - NAV_W - 40.0, 36.0);
            x.c.fill(r, 8.0, 0x23282F);
            x.c.stroke(r, 8.0, if *warn { ORANGE } else { MINT }, 1.0);
            x.c.text(m, r.inset(10.0), Font::Small, TEXT, Align::Left);
        }
        if let Some(i) = focus_index(x.hits, focus) { let r = x.hits[i].r; x.c.stroke(r.inset(-2.0), 9.0, MINT, 1.5); }
        let ok = x.c.end();
        if !ok { st.surface.canvas = None; }
    }
    st.surface.hits = hits;
    st.surface.keep_focus(focus);
    st.cmds = cmds;
    st.content_h = content_h;
    st.rows = rows;
    if page == PAGE_DEVICES { st.mouse_sel = tab_mouse.unwrap_or(usize::MAX); st.kbd_sel = tab_kbd; }
    // Hovering a group shows its commands, and they stay while the pointer moves over to them.
    if let (Some(g), Some(m)) = (menu_hot, st.menu.as_mut()) { if m.1 != g { m.1 = g; win::invalidate(hwnd); } }
    if let Some((l, t)) = editor_rects { st.place_editor(l, t); }
    match rename_rect { Some(r) => st.place_rename(r), None => st.close_rename() }
    unsafe { let _ = EndPaint(hwnd, &ps); }
}

/// Card background of a reorderable row; the whole card is a drag handle (controls on it win).
fn row_card(x: &mut Ctx, rows: &mut Vec<(u8, usize, R)>, drag: Option<RowDrag>, list: u8, i: usize, card: R) {
    let dragged = drag.map(|d| d.list == list && d.from == i).unwrap_or(false);
    x.c.fill(card, 9.0, if dragged { CARD_HOVER } else { CARD });
    if dragged { x.c.stroke(card, 9.0, MINT, 1.5); }
    let id = x.id(Cmd::Row(list, i));
    x.hits.push(Hit { id, r: card, tip: String::new(), focusable: false });
    rows.push((list, i, card));
}

fn focus_index(hits: &[Hit], focus: Id) -> Option<usize> { if focus == Id::None { None } else { hits.iter().position(|h| h.id == focus) } }

// ---------------------------------------------------------------- input

pub fn handle(app: &mut App, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let st = app.settings.as_mut()?;
    if hwnd != st.surface.hwnd { return None; } // EDIT children: default handling
    match msg {
        WM_PAINT => { paint(app); Some(LRESULT(0)) }
        WM_RENAME_DONE => { finish_rename(app, wp.0 == 1); Some(LRESULT(0)) }
        WM_ERASEBKGND => Some(LRESULT(1)),
        WM_SIZE => {
            st.surface.resize_canvas();
            // A taller window may not need the old scroll offset any more.
            let mut rc = RECT::default();
            unsafe { let _ = GetClientRect(hwnd, &mut rc); }
            let client_h = rc.bottom as f32 / (win::dpi_of(hwnd) / 96.0);
            st.scroll = st.scroll.clamp(0.0, (st.content_h - client_h + 10.0).max(0.0));
            win::invalidate(hwnd);
            None
        }
        WM_GETMINMAXINFO => {
            let k = win::dpi_of(hwnd) / 96.0;
            let mut rc = RECT { left: 0, top: 0, right: (W * k) as i32, bottom: (H * 0.8 * k) as i32 };
            unsafe { let _ = windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi(&mut rc, WS_OVERLAPPEDWINDOW, false, WS_EX_APPWINDOW, win::dpi_of(hwnd) as u32); }
            let mm = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
            mm.ptMinTrackSize = POINT { x: rc.right - rc.left, y: rc.bottom - rc.top };
            Some(LRESULT(0))
        }
        WM_DPICHANGED => {
            st.surface.canvas = None;
            let r = unsafe { &*(lp.0 as *const RECT) };
            unsafe { let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE); }
            st.close_editor();
            win::invalidate(hwnd);
            Some(LRESULT(0))
        }
        WM_CTLCOLOREDIT => unsafe {
            let dc = HDC(wp.0 as _);
            SetTextColor(dc, COLORREF(0x00F6F3F1));
            SetBkColor(dc, COLORREF(0x00140F0E));
            static mut BRUSH: HBRUSH = HBRUSH(std::ptr::null_mut());
            #[allow(static_mut_refs)]
            { if BRUSH.is_invalid() { BRUSH = CreateSolidBrush(COLORREF(0x00140F0E)); } Some(LRESULT(BRUSH.0 as isize)) }
        },
        WM_MOUSEMOVE => {
            if !st.surface.tracking { win::track_leave(hwnd); st.surface.tracking = true; }
            let (x, y) = win::lparam_xy(lp);
            if let Some(d) = st.row_drag.as_mut() {
                let k = win::dpi_of(hwnd) / 96.0;
                d.y = y as f32 / k;
                d.x = x as f32 / k;
                if (d.y - d.start_y).abs() > 4.0 || (d.list == 1 && (d.x - d.start_x).abs() > 6.0) { d.active = true; }
                if d.active { win::invalidate(hwnd); return Some(LRESULT(0)); }
            }
            let id = st.surface.id_at(x, y);
            if id != st.surface.hover { st.surface.hover = id; win::invalidate(hwnd); }
            Some(LRESULT(0))
        }
        WM_MOUSELEAVE => { st.surface.tracking = false; st.surface.hover = Id::None; win::invalidate(hwnd); Some(LRESULT(0)) }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as f32;
            let mut rc = RECT::default();
            unsafe { let _ = GetClientRect(hwnd, &mut rc); }
            let client_h = rc.bottom as f32 / (win::dpi_of(hwnd) / 96.0);
            let max = (st.content_h - client_h + 10.0).max(0.0);
            st.scroll = (st.scroll - delta / 120.0 * 48.0).clamp(0.0, max);
            win::invalidate(hwnd);
            Some(LRESULT(0))
        }
        WM_LBUTTONDOWN => {
            // A click anywhere else keeps the name being typed.
            if st.rename.is_some() { finish_rename(app, true); }
            let st = app.settings.as_mut()?;
            let (x, y) = win::lparam_xy(lp);
            st.surface.pressed = st.surface.id_at(x, y);
            if let Id::S(n) = st.surface.pressed {
                let start = match st.cmds.get(n as usize).cloned() { Some(Cmd::Row(list, from)) => Some((list, from)), Some(Cmd::DevTab(_, Some(i))) => Some((1, i)), _ => None };
                if let Some((list, from)) = start {
                    let k = win::dpi_of(hwnd) / 96.0;
                    let (xd, yd) = (x as f32 / k, y as f32 / k);
                    st.row_drag = Some(RowDrag { list, from, start_x: xd, x: xd, start_y: yd, y: yd, active: false });
                    unsafe { SetCapture(hwnd); }
                }
            }
            unsafe { let _ = SetFocus(Some(hwnd)); }
            Some(LRESULT(0))
        }
        WM_LBUTTONUP => {
            if let Some(d) = st.row_drag.take() {
                unsafe { let _ = ReleaseCapture(); }
                if d.active {
                    st.surface.pressed = Id::None;
                    let to = drop_index(&st.rows, &d);
                    reorder(app, d, to);
                    win::invalidate(hwnd);
                    return Some(LRESULT(0));
                }
                // Not dragged: an ordinary click (device tabs).
            }
            let st = app.settings.as_mut()?;
            let (x, y) = win::lparam_xy(lp);
            let id = st.surface.id_at(x, y);
            // A click on nothing closes the Commands menu.
            if id == Id::None && st.menu.take().is_some() { win::invalidate(hwnd); }
            if id == st.surface.pressed {
                if let Id::S(n) = id { if let Some(cmd) = st.cmds.get(n as usize).cloned() { run(app, cmd); } }
            }
            if let Some(st) = app.settings.as_mut() { st.surface.pressed = Id::None; }
            Some(LRESULT(0))
        }
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
            let vk = wp.0 as u32;
            if st.kbd_capture {
                let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                if !(down || vk == VK_SNAPSHOT.0 as u32) || (down && (lp.0 >> 30) & 1 == 1) { return Some(LRESULT(0)); }
                if [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN, VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL, VK_LMENU, VK_RMENU].iter().any(|k| k.0 as u32 == vk) { return Some(LRESULT(0)); }
                stop_kbd_capture(app);
                if vk == VK_ESCAPE.0 as u32 { win::invalidate(hwnd); return Some(LRESULT(0)); }
                let key = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
                let mut mods = Vec::new();
                if key(VK_LCONTROL) { mods.push(0xE0); } else if key(VK_RCONTROL) { mods.push(0xE4); }
                if key(VK_LSHIFT) { mods.push(0xE1); } else if key(VK_RSHIFT) { mods.push(0xE5); }
                if key(VK_LMENU) { mods.push(0xE2); } else if key(VK_RMENU) { mods.push(0xE6); }
                if key(VK_LWIN) { mods.push(0xE3); } else if key(VK_RWIN) { mods.push(0xE7); }
                if mods.len() > 1 { set_message(app, "The keyboard stores one modifier per key".into(), true); return Some(LRESULT(0)); }
                let extended = (lp.0 >> 24) & 1 == 1;
                match keycode_from_vk(vk as u16, extended, &mods) { Some(c) => kbd_assign(app, c), None => set_message(app, "That key cannot be stored in the keyboard".into(), true) }
                return Some(LRESULT(0));
            }
            if let Some((b, rec)) = st.bind_capture {
                let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                if !(down || vk == VK_SNAPSHOT.0 as u32) || (down && (lp.0 >> 30) & 1 == 1) { return Some(LRESULT(0)); }
                if [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN, VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL, VK_LMENU, VK_RMENU].iter().any(|k| k.0 as u32 == vk) { return Some(LRESULT(0)); }
                if vk == VK_ESCAPE.0 as u32 { st.bind_capture = None; app.register_hotkeys(); win::invalidate(hwnd); return Some(LRESULT(0)); }
                let key = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
                let mut combo = String::new();
                if key(VK_CONTROL) { combo += "Ctrl+"; }
                if key(VK_SHIFT) { combo += "Shift+"; }
                if key(VK_MENU) { combo += "Alt+"; }
                if key(VK_LWIN) || key(VK_RWIN) { combo += "Win+"; }
                if let Some(k) = crate::macros::vk_text(vk as u16) { bind_key(app, b, combo + &k, rec); }
                return Some(LRESULT(0));
            }
            if let Some(capture) = st.capturing_key {
                let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                // Print Screen only produces key-up messages.
                if !(down || vk == VK_SNAPSHOT.0 as u32) { return Some(LRESULT(0)); }
                if [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN, VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL, VK_LMENU, VK_RMENU].iter().any(|k| k.0 as u32 == vk) { return Some(LRESULT(0)); }
                st.capturing_key = None;
                if vk == VK_ESCAPE.0 as u32 { app.register_hotkeys(); win::invalidate(hwnd); return Some(LRESULT(0)); }
                let key = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
                let mut mods = 0;
                if key(VK_CONTROL) { mods |= MOD_CONTROL; }
                if key(VK_SHIFT) { mods |= MOD_SHIFT; }
                if key(VK_MENU) { mods |= MOD_ALT; }
                if key(VK_LWIN) || key(VK_RWIN) { mods |= MOD_WIN; }
                let hk = Hotkey { mods, vk };
                let plain_ok = vk == VK_SNAPSHOT.0 as u32 || (0x70..=0x87).contains(&vk);
                let msg = if mods == 0 && !plain_ok {
                    app.register_hotkeys();
                    Some(("Use Ctrl, Shift, Alt or Win with that key".to_string(), true))
                } else {
                    match app.try_hotkey(capture, hk) { Ok(()) => Some((format!("Shortcut set to {}", hk.text()), false)), Err(e) => Some((e, true)) }
                };
                if let Some(st) = app.settings.as_mut() { st.message = msg; }
                app.refresh(false);
                win::invalidate(hwnd);
                return Some(LRESULT(0));
            }
            if msg == WM_KEYDOWN {
                if vk == VK_ESCAPE.0 as u32 { unsafe { let _ = ShowWindow(hwnd, SW_HIDE); } app.apply_mouse(None); return Some(LRESULT(0)); }
                if vk == VK_TAB.0 as u32 { let back = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0; st.surface.move_focus(back); win::invalidate(hwnd); }
                if vk == VK_RETURN.0 as u32 || vk == VK_SPACE.0 as u32 {
                    if let Id::S(n) = st.surface.focused() { if let Some(cmd) = st.cmds.get(n as usize).cloned() { run(app, cmd); } }
                }
            }
            Some(LRESULT(0))
        }
        WM_CLOSE => {
            st.bind_capture = None;
            st.kbd_capture = false;
            st.close_editor();
            st.close_rename();
            st.message = None;
            st.capturing_key = None;
            unsafe { let _ = ShowWindow(hwnd, SW_HIDE); }
            app.register_hotkeys();
            app.apply_mouse(None);
            Some(LRESULT(0))
        }
        _ => None,
    }
}

fn swap<T>(v: &mut [T], i: usize, up: bool) {
    if up && i > 0 { v.swap(i, i - 1); } else if !up && i + 1 < v.len() { v.swap(i, i + 1); }
}

fn pick(folder: bool, filter: &[(&str, &str)], title: &str) -> Option<String> { pick_ex(folder, filter, title, false) }

/// `keep_links`: a picked shortcut is returned as the .lnk itself (its arguments matter), not its target.
fn pick_ex(folder: bool, filter: &[(&str, &str)], title: &str, keep_links: bool) -> Option<String> {
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let mut opts = dlg.GetOptions().ok()?;
        opts |= FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
        if folder { opts |= FOS_PICKFOLDERS; }
        if keep_links { opts |= FOS_NODEREFERENCELINKS; }
        let _ = dlg.SetOptions(opts);
        let t = win::wide(title);
        let _ = dlg.SetTitle(PCWSTR(t.as_ptr()));
        let specs_w: Vec<(Vec<u16>, Vec<u16>)> = filter.iter().map(|(n, p)| (win::wide(n), win::wide(p))).collect();
        let specs: Vec<COMDLG_FILTERSPEC> = specs_w.iter().map(|(n, p)| COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(p.as_ptr()) }).collect();
        if !specs.is_empty() { let _ = dlg.SetFileTypes(&specs); }
        let owner = with_app(|a| a.settings.as_ref().map(|s| s.surface.hwnd)).flatten();
        dlg.Show(owner).ok()?;
        let item = dlg.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

/// Name shown for an image snippet: the picked file's name (the stored copy is renamed).
fn image_name(src: &str) -> String {
    std::path::Path::new(src).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Copies an image into %APPDATA%\Glance\snippets so the snippet survives the original moving.
fn store_image(src: &str) -> Result<String, String> {
    crate::imageio::load_bgra(src)?;
    let dir = crate::config::Config::dir().join("snippets");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let ext = std::path::Path::new(src).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_else(|| "png".into());
    let dst = dir.join(format!("snippet-{}.{ext}", crate::state::now_unix()));
    std::fs::copy(src, &dst).map_err(|e| e.to_string())?;
    Ok(dst.to_string_lossy().into_owned())
}

const APP_FILTER: [(&str, &str); 2] = [("Apps and shortcuts", "*.exe;*.lnk;*.bat;*.cmd;*.url"), ("All files", "*.*")];
const IMG_FILTER: [(&str, &str); 1] = [("Images", "*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp")];

fn run(app: &mut App, cmd: Cmd) {
    let hwnd = match app.settings.as_ref() { Some(s) => s.surface.hwnd, None => return };
    let mut changed = true;
    let mut message: Option<(String, bool)> = None;
    if !matches!(cmd, Cmd::BindMenu(_) | Cmd::MenuGroup(_) | Cmd::MenuPick(..)) { if let Some(s) = app.settings.as_mut() { s.menu = None; } }
    let cmd_kind = if matches!(cmd, Cmd::ActMove(..) | Cmd::ActRemove(_) | Cmd::DevMove(..) | Cmd::DevForget(_) | Cmd::MetricMove(..)) { ListEdit::Yes } else { ListEdit::No };
    match cmd {
        Cmd::Page(p) => { stop_kbd_capture(app); if app.settings.as_mut().and_then(|s| s.bind_capture.take()).is_some() { app.register_hotkeys(); } if let Some(s) = app.settings.as_mut() { if s.page != p { s.close_editor(); s.close_rename(); } s.page = p; s.scroll = 0.0; s.message = None; } app.apply_mouse(None); if p == PAGE_MOUSE { app.mice.rescan(); } changed = false; }
        Cmd::Autostart => {
            let cur = app.settings.as_ref().and_then(|s| s.autostart).unwrap_or(false);
            if crate::elevate::set_autostart(!cur) {
                if let Some(s) = app.settings.as_mut() { s.autostart = Some(!cur); }
            } else {
                message = Some(("Could not change the sign-in task".into(), true));
            }
            changed = false;
        }
        Cmd::ChangeHotkey(capture) => {
            unsafe { let _ = UnregisterHotKey(Some(app.main), 1); let _ = UnregisterHotKey(Some(app.main), 2); }
            crate::keyhook::uninstall();
            if let Some(s) = app.settings.as_mut() { s.capturing_key = Some(capture); s.message = None; }
            unsafe { let _ = SetFocus(Some(hwnd)); }
            changed = false;
        }
        Cmd::FixPrintScreen => {
            let ok = set_print_screen_for_glance();
            app.register_hotkeys();
            message = Some(if ok && !app.hotkey_errors.iter().any(|e| e.starts_with("Print Screen")) {
                ("Print Screen now opens Glance capture".into(), false)
            } else if ok {
                ("Sign out and back in to apply".into(), true)
            } else {
                ("Could not change the Windows option".into(), true)
            });
        }
        Cmd::PickSaveDir => {
            app.defer(|| {
                if let Some(p) = pick(true, &[], "Save captures to") {
                    with_app(|a| { a.cfg.save_dir = Some(p.into()); a.cfg.save(); if let Some(s) = a.settings.as_ref() { win::invalidate(s.surface.hwnd); } });
                }
            });
            changed = false;
        }
        Cmd::Pen(c) => app.cfg.pen_color = c,
        Cmd::FullscreenHide => app.cfg.hide_on_fullscreen = !app.cfg.hide_on_fullscreen, // applied by the 1 s check
        Cmd::MetricPanel(i) => { if let Some(m) = app.cfg.metrics.get_mut(i) { m.panel = !m.panel; } }
        Cmd::MetricBar(i) => { if let Some(m) = app.cfg.metrics.get_mut(i) { m.bar = !m.bar; } }
        Cmd::MetricMove(i, up) => swap(&mut app.cfg.metrics, i, up),
        Cmd::TogglePanel => { app.cfg.panel_visible = !app.cfg.panel_visible; if app.cfg.panel_visible { app.show_panel(); } else { app.hide_panel(); } }
        Cmd::ToggleBar => { let on = !app.cfg.bar_visible; app.show_bar(on); }
        Cmd::ToggleTrayCapture => { app.cfg.tray_capture = !app.cfg.tray_capture; app.tray.set_capture(app.cfg.tray_capture); }
        Cmd::TogglePin => app.cfg.pinned = !app.cfg.pinned,
        Cmd::DevPanel(i) => { if let Some(d) = app.cfg.devices.get_mut(i) { d.panel = !d.panel; } }
        Cmd::DevBar(i) => { if let Some(d) = app.cfg.devices.get_mut(i) { d.bar = !d.bar; } }
        Cmd::DevThreshold(i, delta) => {
            if let Some(d) = app.cfg.devices.get_mut(i) {
                d.threshold = (d.threshold as i32 + delta).clamp(0, 90) as u8;
                let key = d.key.clone();
                app.cfg.alerts_fired.retain(|k| k != &key);
            }
        }
        Cmd::DevTray(i) => { if let Some(d) = app.cfg.devices.get_mut(i) { d.tray = !d.tray; } }
        Cmd::TrayStyle(on) => app.cfg.tray_strip = on,
        Cmd::DevIcon(i) => {
            if let Some(d) = app.cfg.devices.get_mut(i) {
                let cur = d.icon.clone().unwrap_or_else(|| d.kind.clone());
                let pos = DEVICE_ICONS.iter().position(|k| *k == cur).map(|p| p + 1).unwrap_or(0);
                d.icon = Some(DEVICE_ICONS[pos % DEVICE_ICONS.len()].to_string());
            }
        }
        Cmd::DevRename(i) => {
            let name = app.cfg.devices.get(i).map(|d| d.label.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| if d.name.is_empty() { d.key.clone() } else { d.name.clone() }));
            if let (Some(name), Some(s)) = (name, app.settings.as_mut()) { s.open_rename(i, &name); }
            changed = false;
        }
        Cmd::DevMove(i, up) => swap(&mut app.cfg.devices, i, up),
        Cmd::DevForget(i) => {
            if i < app.cfg.devices.len() {
                let d = app.cfg.devices.remove(i);
                app.shared.snap.lock().unwrap().devices.retain(|v| v.key != d.key || !v.stale);
            }
        }
        Cmd::NewDevices => app.cfg.show_new_devices = !app.cfg.show_new_devices,
        Cmd::Rescan => { app.shared.refresh_battery(); app.mice.rescan(); message = Some(("Scanning…".into(), false)); changed = false; }
        Cmd::ActMove(i, up) => swap(&mut app.cfg.actions, i, up),
        Cmd::ActRemove(i) => { if i < app.cfg.actions.len() { app.cfg.actions.remove(i); } }
        Cmd::ActEdit(i) => {
            match app.cfg.actions.get(i).cloned() {
                Some(Action::Text { text, label }) => { if let Some(s) = app.settings.as_mut() { s.open_editor(Some(i), &label, &text); } }
                Some(Action::App { .. }) => app.defer(move || { if let Some(p) = pick(false, &APP_FILTER, "Choose an app") { with_app(|a| { if let Some(Action::App { path, .. }) = a.cfg.actions.get_mut(i) { *path = p; } after_change(a); }); } }),
                Some(Action::Folder { .. }) => app.defer(move || { if let Some(p) = pick(true, &[], "Choose a folder") { with_app(|a| { if let Some(Action::Folder { path, .. }) = a.cfg.actions.get_mut(i) { *path = p; } after_change(a); }); } }),
                Some(Action::Image { .. }) => app.defer(move || {
                    if let Some(p) = pick(false, &IMG_FILTER, "Choose an image") {
                        let r = store_image(&p);
                        with_app(|a| { match r { Ok(stored) => if let Some(Action::Image { path, label }) = a.cfg.actions.get_mut(i) { *path = stored; *label = image_name(&p); }, Err(e) => set_message(a, e, true) } after_change(a); });
                    }
                }),
                _ => {}
            }
            changed = false;
        }
        Cmd::Add(k) => {
            changed = false;
            match k {
                0 => app.defer(|| { if let Some(p) = pick(false, &APP_FILTER, "Choose an app") { with_app(|a| { a.cfg.actions.push(Action::App { path: p, label: String::new() }); after_change(a); }); } }),
                1 => app.defer(|| { if let Some(p) = pick(true, &[], "Choose a folder") { with_app(|a| { a.cfg.actions.push(Action::Folder { path: p, label: String::new() }); after_change(a); }); } }),
                2 => { if let Some(s) = app.settings.as_mut() { s.open_editor(None, "", ""); } }
                3 => app.defer(|| {
                    if let Some(p) = pick(false, &IMG_FILTER, "Choose an image") {
                        let r = store_image(&p);
                        with_app(|a| { match r { Ok(stored) => a.cfg.actions.push(Action::Image { path: stored, label: image_name(&p) }), Err(e) => set_message(a, e, true) } after_change(a); });
                    }
                }),
                4 => { app.cfg.actions.push(Action::Mute); changed = true; }
                5 => { app.cfg.actions.push(Action::PlayPause); changed = true; }
                6 => { app.cfg.actions.push(Action::NextTrack); changed = true; }
                8 => { app.cfg.actions.push(Action::QrScan); changed = true; }
                _ => { app.cfg.actions.push(Action::Capture); changed = true; }
            }
        }
        Cmd::EditorSave => {
            if let Some(s) = app.settings.as_mut() {
                if let Some(e) = &s.editor {
                    let label = edit_text(e.label).trim().to_string();
                    let text = edit_text(e.text);
                    let index = e.index;
                    if text.trim().is_empty() {
                        s.message = Some(("Type the text to copy first".into(), true));
                        win::invalidate(hwnd);
                        return;
                    }
                    s.close_editor();
                    let a = Action::Text { text, label };
                    match index { Some(i) if i < app.cfg.actions.len() => app.cfg.actions[i] = a, _ => app.cfg.actions.push(a) }
                }
            }
        }
        Cmd::Row(..) => { changed = false; }
        Cmd::EditorCancel => { if let Some(s) = app.settings.as_mut() { s.close_editor(); } changed = false; }
        Cmd::CheckUpdates => { app.check_updates(true); changed = false; }
        Cmd::InstallUpdate => { app.install_update(); changed = false; }
        Cmd::AutoUpdate => app.cfg.auto_update_check = !app.cfg.auto_update_check,
        Cmd::OpenLogs => { let _ = crate::actions::open(&crate::config::Config::dir().to_string_lossy()); changed = false; }
        c @ (Cmd::KbdView(_) | Cmd::KbdLayer(_) | Cmd::KbdKey(_) | Cmd::KbdBrush(_) | Cmd::KbdFill | Cmd::KbdSendPicture(_) | Cmd::KbdLoadKeys(_) | Cmd::KbdSaveKeys(_) | Cmd::KbdRecord | Cmd::KbdDefault(_) | Cmd::KbdSet(..)) => {
            run_kbd(app, c);
            changed = false;
        }
        Cmd::KbdLight(i, l) => {
            // The worker writes it, reads it back and the page shows what the keyboard confirmed.
            if let Some(k) = app.mice.snapshot().keyboards.get(i) { app.mice.set_light(&k.kb, l); }
            changed = false;
        }
        Cmd::DevTab(ti, _) => {
            stop_kbd_capture(app);
            let tabs = device_tabs(&app.cfg, &app.shared.snapshot(), &app.mice.snapshot());
            let mut stop = false;
            if let Some(s) = app.settings.as_mut() {
                s.dev_sel = ti;
                s.mouse_sel = tabs.get(ti).and_then(|t| t.mouse).unwrap_or(usize::MAX);
                s.close_rename();
                stop = s.bind_capture.take().is_some();
            }
            if stop { app.register_hotkeys(); }
            app.apply_mouse(None);
            changed = false;
        }
        Cmd::DevControl(key) => {
            let off = app.cfg.controls(&key);
            if off { app.cfg.glance_off.push(key.clone()); } else { app.cfg.glance_off.retain(|k| *k != key); }
            app.cfg.save();
            crate::log(&format!("{key}: Glance {} it", if off { "no longer sets" } else { "sets" }));
            if off { app.mice.release(&key); app.apply_mouse(None); } else { app.apply_mouse(Some(&key)); }
            changed = false;
        }
        c @ (Cmd::BtnSel(_) | Cmd::BindTab(_) | Cmd::BindMenu(_) | Cmd::MenuGroup(_) | Cmd::MenuPick(..) | Cmd::BindSet(..) | Cmd::BindRecord(_) | Cmd::BindStepRemove(..) | Cmd::BindDelayCycle(..) | Cmd::MouseTab(_) | Cmd::MouseStage(_) | Cmd::MouseDpiEdit(_) | Cmd::MouseDpiAdd | Cmd::MouseDpiRemove | Cmd::MouseRate(_) | Cmd::MouseOpt(..) | Cmd::MouseColor(_)
            | Cmd::MouseRepeat(_) | Cmd::MouseInterval(..) | Cmd::MouseAppAdd | Cmd::MouseAppQuick(_) | Cmd::MouseAppRemove(_) | Cmd::MouseRescan) => {
            run_mouse(app, c);
            changed = false;
        }
        c @ (Cmd::PadMap(..) | Cmd::PadTurbo(..) | Cmd::PadTurboSpeed(..) | Cmd::PadMacroKey(..) | Cmd::PadMacroOn(..) | Cmd::PadMacroEdit(..) | Cmd::PadSave(_) | Cmd::PadUndo(_) | Cmd::PadRead(_)) => {
            run_pad(app, c);
            changed = false;
        }
    }
    if matches!(cmd_kind, ListEdit::Yes) {
        if let Some(s) = app.settings.as_mut() { s.close_editor(); s.close_rename(); s.surface.focus = None; }
    }
    if let Some(m) = message { set_message(app, m.0, m.1); }
    if changed { after_change(app); }
    win::invalidate(hwnd);
}

enum ListEdit { Yes, No }

/// Reordering by dragging a row: list 0 metrics, 1 devices, 2 actions.
#[derive(Clone, Copy, Debug)]
struct RowDrag { list: u8, from: usize, start_x: f32, x: f32, start_y: f32, y: f32, active: bool }

/// Index the dragged row lands on: rows (other than `from`) whose centre is above the cursor.
fn drop_index(rows: &[(u8, usize, R)], d: &RowDrag) -> usize {
    if d.list == 1 {
        // Tabs: rows above the cursor, and tabs left of it on the cursor's row.
        return rows.iter().filter(|(l, i, r)| *l == 1 && *i != d.from && (r.bottom() < d.y || (r.y <= d.y && r.cx() < d.x))).count();
    }
    rows.iter().filter(|(l, i, r)| *l == d.list && *i != d.from && r.cy() < d.y).count()
}

fn shift<T>(v: &mut Vec<T>, from: usize, to: usize) {
    if from < v.len() { let x = v.remove(from); let to = to.min(v.len()); v.insert(to, x); }
}

fn reorder(app: &mut App, d: RowDrag, to: usize) {
    match d.list {
        0 => shift(&mut app.cfg.metrics, d.from, to),
        1 => shift(&mut app.cfg.devices, d.from, to),
        _ => shift(&mut app.cfg.actions, d.from, to),
    }
    if let Some(s) = app.settings.as_mut() { s.close_editor(); s.close_rename(); s.surface.focus = None; }
    after_change(app);
}

/// Ends renaming a device: keeps the typed name (empty or the reported name = no custom name) or drops it.
fn finish_rename(app: &mut App, keep: bool) {
    let Some(s) = app.settings.as_mut() else { return };
    let Some(r) = s.rename.as_ref() else { return };
    let (index, text, field) = (r.index, edit_text(r.edit).trim().to_string(), r.field);
    s.close_rename();
    if let Field::PadMacro(pi, mi) = field {
        if keep { finish_pad_macro(app, pi, mi, &text); }
        if let Some(s) = app.settings.as_ref() { win::invalidate(s.surface.hwnd); }
        return;
    }
    if field != Field::Device {
        if keep { finish_mouse_field(app, field, &text); }
        if let Some(s) = app.settings.as_ref() { win::invalidate(s.surface.hwnd); }
        return;
    }
    if keep {
        if let Some(d) = app.cfg.devices.get_mut(index) {
            d.label = if text.is_empty() || text == d.name { None } else { Some(text) };
        }
        after_change(app);
    }
    if let Some(s) = app.settings.as_ref() { win::invalidate(s.surface.hwnd); }
}

fn set_message(app: &mut App, m: String, warn: bool) {
    if let Some(s) = app.settings.as_mut() { s.message = Some((m, warn)); win::invalidate(s.surface.hwnd); }
}

fn after_change(app: &mut App) {
    app.cfg.normalize();
    app.cfg.save();
    app.update_demand();
    app.refresh(true);
    if let Some(s) = app.settings.as_ref() { win::invalidate(s.surface.hwnd); }
}

/// HKCU\Control Panel\Keyboard\PrintScreenKeyForSnippingEnabled = 0 for the signed-in user.
fn set_print_screen_for_glance() -> bool {
    use windows::Win32::System::Registry::*;
    let v: u32 = 0;
    unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, w!(r"Control Panel\Keyboard"), w!("PrintScreenKeyForSnippingEnabled"), REG_DWORD.0, Some(&v as *const _ as _), 4).is_ok()
    }
}

pub fn _unused(_: MetricKind) {}

// ---------------------------------------------------------------- Settings › Mouse

#[derive(Clone, Copy)]
struct MouseView { sel: usize, tab: usize, field: Option<Field>, btn: MButton, bind_tab: u8, capture: Option<(MButton, bool)>, menu: Option<(MButton, usize)> }

fn rate_label(hz: u16) -> String { if hz >= 1000 { format!("{}K", hz / 1000) } else { hz.to_string() } }

/// Segmented row of choices; returns the x after the last one.
fn segments(x: &mut Ctx, right: f32, y: f32, items: &[(String, Cmd, bool)]) {
    let w = items.iter().map(|(t, _, _)| 18.0 + t.chars().count() as f32 * 7.5).map(|w| w.max(46.0)).collect::<Vec<_>>();
    let total: f32 = w.iter().sum::<f32>() + (items.len().saturating_sub(1)) as f32 * 6.0;
    let mut px = right - total;
    for ((t, cmd, on), w) in items.iter().zip(w) {
        x.button(R::new(px, y + 9.0, w, 30.0), t, cmd.clone(), *on, "");
        px += w + 6.0;
    }
}

fn stepper(x: &mut Ctx, right: f32, y: f32, text: &str, minus: Cmd, plus: Cmd, can_minus: bool, can_plus: bool) {
    let sx = right - 122.0;
    x.icon_button(R::new(sx, y + 10.0, 28.0, 28.0), Icon::Down, minus, "", can_minus);
    x.c.text(text, R::new(sx + 28.0, y, 66.0, ROW), Font::Label, TEXT, Align::Center);
    x.icon_button(R::new(sx + 94.0, y + 10.0, 28.0, 28.0), Icon::Up, plus, "", can_plus);
}

#[allow(clippy::too_many_arguments)]
fn paint_mouse(x: &mut Ctx, cfg: &crate::config::Config, st: &crate::mouse::State, recent: &[String], v: MouseView, cx: f32, cw: f32, mut y: f32, field_rect: &mut Option<R>) -> f32 {
    let Some(mc) = cfg.mice.get(v.sel) else { return y };
    let live = st.mice.iter().find(|l| l.mouse.key == mc.key);
    // Link and the last error (battery and name are in the card above).
    let (line, warn) = match live {
        None => ("Settings: not connected".to_string(), false),
        Some(l) => {
            let link = match l.mouse.link { glance_mouse::Link::Receiver => "receiver", glance_mouse::Link::Cable => "cable" };
            match &l.error { Some(e) => (format!("Settings · {link} · {}", crate::config::short(e, 60)), true), None => (format!("Settings · {link}"), false) }
        }
    };
    x.c.text(&line, R::new(cx, y, cw, 22.0), Font::Small, if warn && cfg.controls(&mc.key) { ORANGE } else { MUTED }, Align::Left);
    y += 28.0;
    // Glance can leave the mouse to its own app (ATK HUB, G HUB...).
    let on = cfg.controls(&mc.key);
    x.label(cx, y, cw - 60.0, "Glance sets this mouse", if on { "Profiles, settings and button bindings" } else { "Off: its own app sets it; Glance only shows the battery" });
    x.toggle(cx + cw - 40.0, y + ROW / 2.0, on, Cmd::DevControl(mc.key.clone()), "");
    y += ROW + 4.0;
    if !on { return y; }
    // Profile tabs
    let tab = v.tab.min(mc.profiles.len().saturating_sub(1));
    let tw = (cw - 3.0 * 8.0) / 4.0;
    for i in 0..mc.profiles.len() {
        let r = R::new(cx + i as f32 * (tw + 8.0), y, tw, 32.0);
        x.button(r, &format!("Profile {}", i + 1), Cmd::MouseTab(i), i == tab, "");
    }
    y += 44.0;
    let p = &mc.profiles[tab];
    let caps = live.map(|l| l.mouse.caps.clone());
    // Apps that switch to this profile.
    if tab == 0 {
        x.label(cx, y, cw - 60.0, "Apps", "Every app not listed in another profile");
        y += ROW;
    } else {
        x.label(cx, y, 120.0, "Apps", "");
        let mut px = cx + 80.0;
        let mut row_y = y + 9.0;
        for (i, a) in p.apps.iter().enumerate() {
            let w = 34.0 + a.chars().count() as f32 * 7.0;
            if px + w > cx + cw { px = cx + 80.0; row_y += 38.0; }
            let r = R::new(px, row_y, w, 30.0);
            // The whole chip removes the app (the cross alone was a small target).
            let id = x.id(Cmd::MouseAppRemove(i));
            let hot = x.hot(id);
            x.c.fill(r, 8.0, if hot { CARD_HOVER } else { CARD });
            x.c.text(a, R::new(r.x + 10.0, r.y, r.w - 30.0, r.h), Font::Small, TEXT, Align::Left);
            x.c.icon(Icon::Close, r.right() - 13.0, r.cy(), 15.0, if hot { ORANGE } else { MUTED });
            x.hits.push(Hit { id, r, tip: format!("Remove {a}"), focusable: true });
            px += w + 6.0;
        }
        // Apps that were in front lately (open the game, come back, click it).
        let mut items: Vec<(String, Cmd)> = Vec::new();
        for a in recent.iter().filter(|a| !p.apps.contains(a)).take(3) { items.push((format!("+ {}", crate::config::short(a, 20)), Cmd::MouseAppQuick(a.clone()))); }
        items.push(("Add app…".into(), Cmd::MouseAppAdd));
        for (t, c) in items {
            let w = 26.0 + t.chars().count() as f32 * 7.2;
            if px + w > cx + cw { px = cx + 80.0; row_y += 38.0; }
            x.button(R::new(px, row_y, w, 30.0), &t, c, false, "");
            px += w + 6.0;
        }
        y = row_y - 9.0 + ROW;
    }
    y += 4.0; x.divider(cx, y, cw); y += 8.0;
    // Button bindings first, then the sensor settings.
    y = buttons_section(x, p, &mc.key, v, cx, cw, y, field_rect);
    y += 4.0; x.divider(cx, y, cw); y += 8.0;
    let Some(caps) = caps else {
        x.c.text("Connect the mouse to change its settings", R::new(cx, y, cw, ROW), Font::Label, MUTED, Align::Left);
        return y + ROW;
    };
    // DPI stages: dot = default stage (and its LED colour), box = value (click to type).
    x.label(cx, y, 80.0, "DPI", "");
    let mut px = cx + 80.0;
    for (i, d) in p.dpi.iter().enumerate() {
        if px + 88.0 > cx + cw { px = cx + 80.0; y += 40.0; }
        let r = R::new(px, y + 9.0, 88.0, 30.0);
        let dot_id = x.id(Cmd::MouseStage(i));
        let dot = R::new(r.x, r.y, 24.0, 30.0);
        let col = if caps.stage_colors { p.colors.get(i).copied().unwrap_or(STAGE_COLORS[i % STAGE_COLORS.len()]) } else { MINT };
        if i == p.stage as usize { x.c.circle(dot.cx(), dot.cy(), 6.0, col, 0.0, true); } else { x.c.circle(dot.cx(), dot.cy(), 5.5, if x.hot(dot_id) { TEXT } else { 0x4A515C }, 1.5, false); }
        x.hits.push(Hit { id: dot_id, r: dot, tip: "Default stage".into(), focusable: true });
        let vr = R::new(r.x + 24.0, r.y, 62.0, 30.0);
        if v.field == Some(Field::Dpi(i)) {
            x.c.fill(vr, 6.0, 0x0E0F14);
            x.c.stroke(vr, 6.0, MINT, 1.0);
            *field_rect = Some(R::new(vr.x + 6.0, vr.y + 3.0, vr.w - 12.0, vr.h - 6.0));
        } else {
            let id = x.id(Cmd::MouseDpiEdit(i));
            x.c.fill(vr, 6.0, if x.hot(id) { CARD_HOVER } else { CARD });
            x.c.text(&d.to_string(), vr, Font::Label, TEXT, Align::Center);
            x.hits.push(Hit { id, r: vr, tip: format!("{}-{}", caps.dpi_min, caps.dpi_max), focusable: true });
        }
        px += 92.0;
    }
    if px + 64.0 > cx + cw { px = cx + 80.0; y += 40.0; }
    if p.dpi.len() < caps.max_stages.max(1) as usize { x.icon_button(R::new(px, y + 10.0, 28.0, 28.0), Icon::Plus, Cmd::MouseDpiAdd, "Add stage", true); px += 32.0; }
    if p.dpi.len() > 1 { x.icon_button(R::new(px, y + 10.0, 28.0, 28.0), Icon::Trash, Cmd::MouseDpiRemove, "Remove last stage", true); }
    y += ROW;
    if caps.stage_colors {
        x.label(cx, y, 120.0, "Stage colours", "");
        let mut px = cx + cw - p.dpi.len() as f32 * 34.0;
        for i in 0..p.dpi.len() {
            let col = p.colors.get(i).copied().unwrap_or(STAGE_COLORS[i % STAGE_COLORS.len()]);
            let r = R::new(px + 6.0, y + 12.0, 24.0, 24.0);
            let id = x.id(Cmd::MouseColor(i));
            x.c.circle(r.cx(), r.cy(), 10.0, col, 0.0, true);
            if x.hot(id) { x.c.circle(r.cx(), r.cy(), 13.5, MUTED, 1.0, false); }
            x.hits.push(Hit { id, r, tip: format!("Stage {}", i + 1), focusable: true });
            px += 34.0;
        }
        y += ROW;
    }
    if !caps.rates.is_empty() {
        x.label(cx, y, 140.0, "Polling rate", "");
        let items: Vec<(String, Cmd, bool)> = caps.rates.iter().map(|r| (rate_label(*r), Cmd::MouseRate(*r), *r == p.rate)).collect();
        segments(x, cx + cw, y, &items);
        y += ROW;
    }
    for o in &caps.options {
        let cur = p.options.get(&o.id).copied();
        match &o.kind {
            glance_mouse::OptKind::Toggle => {
                x.label(cx, y, cw - 60.0, &o.label, "");
                let on = cur.unwrap_or(0) != 0;
                x.toggle(cx + cw - 40.0, y + ROW / 2.0, on, Cmd::MouseOpt(o.id.clone(), (!on) as u32), "");
            }
            glance_mouse::OptKind::Choice(list) => {
                x.label(cx, y, 180.0, &o.label, "");
                let width: usize = list.iter().map(|(_, l)| l.chars().count() + 3).sum();
                if list.len() <= 6 && width < 44 {
                    let items: Vec<(String, Cmd, bool)> = list.iter().map(|(val, l)| (l.clone(), Cmd::MouseOpt(o.id.clone(), *val), cur == Some(*val))).collect();
                    segments(x, cx + cw, y, &items);
                } else {
                    let i = list.iter().position(|(val, _)| Some(*val) == cur).unwrap_or(0);
                    let text = list.get(i).map(|(_, l)| l.clone()).unwrap_or_default();
                    let prev = list.get(i.saturating_sub(1)).map(|(v, _)| *v).unwrap_or(0);
                    let next = list.get((i + 1).min(list.len().saturating_sub(1))).map(|(v, _)| *v).unwrap_or(0);
                    stepper(x, cx + cw, y, &text, Cmd::MouseOpt(o.id.clone(), prev), Cmd::MouseOpt(o.id.clone(), next), i > 0, i + 1 < list.len());
                }
            }
            glance_mouse::OptKind::Range { min, max, step, unit } => {
                x.label(cx, y, 180.0, &o.label, "");
                let val = cur.unwrap_or(*min).clamp(*min, *max);
                let step = (*step).max(1);
                stepper(x, cx + cw, y, &format!("{val}{}{unit}", if unit.is_empty() || unit == "%" { "" } else { " " }),
                    Cmd::MouseOpt(o.id.clone(), val.saturating_sub(step).max(*min)), Cmd::MouseOpt(o.id.clone(), (val + step).min(*max)), val > *min, val < *max);
            }
        }
        y += ROW;
    }
    y
}

/// Ready-made assignments by group: (group, [(label, binding)]).
const GROUPS: [(&str, &[(&str, &str)]); 6] = [
    ("Edit", &[("Copy", "Ctrl+C"), ("Paste", "Ctrl+V"), ("Cut", "Ctrl+X"), ("Undo", "Ctrl+Z"), ("Redo", "Ctrl+Y"), ("Select all", "Ctrl+A")]),
    ("Screenshot", &[("Print Screen", "PrintScreen"), ("Capture region", "Capture")]),
    ("Windows", &[("Switch app", "Alt+Tab"), ("Task view", "Win+Tab"), ("Show desktop", "Win+D")]),
    ("Media", &[("Volume up", "VolumeUp"), ("Volume down", "VolumeDown"), ("Mute", "Mute"), ("Play / pause", "PlayPause"), ("Next track", "Next"), ("Previous track", "Prev")]),
    ("Mouse", &[("Left click", "Click"), ("Right click", "RightClick"), ("Double click", "Click, Click")]),
    ("Keys", &[("Enter", "Enter"), ("Escape", "Esc")]),
];

/// Every ready-made assignment, flat.
static COMMANDS: std::sync::LazyLock<Vec<(&'static str, &'static str)>> = std::sync::LazyLock::new(|| GROUPS.iter().flat_map(|(_, l)| l.iter().copied()).collect());

/// Commands menu of a button, drawn over the page after everything else.
struct MenuOverlay { button: MButton, anchor: R, group: usize, current: String }

thread_local! {
    static MENU: std::cell::RefCell<Option<MenuOverlay>> = const { std::cell::RefCell::new(None) };
}

/// Draws the open Commands menu (groups on the left, the group's commands on the right) in the
/// panel style; returns the group under the pointer.
fn draw_menu(x: &mut Ctx, ov: MenuOverlay) -> Option<usize> {
    const ROW_H: f32 = 30.0;
    const PAD: f32 = 6.0;
    let gw = 170.0;
    let iw = 180.0;
    let rows = GROUPS.len() + 1;
    let h = PAD * 2.0 + ROW_H * rows as f32 + 9.0;
    // Under the button, or above it when the window ends first; right-aligned to the button.
    let gx = (ov.anchor.right() - gw - iw - 4.0).max(NAV_W + 8.0);
    let gy = if ov.anchor.bottom() + 4.0 + h > view_h() - 8.0 { ov.anchor.y - 4.0 - h } else { ov.anchor.bottom() + 4.0 };
    // Never past the top or bottom of the window (the smallest window still fits the whole menu).
    let gy = gy.min(view_h() - 8.0 - h).max(8.0);
    let left = R::new(gx, gy, gw, h);
    // A catch-all hit so clicks in the gaps do not reach what lies below.
    let catch = x.id(Cmd::MenuGroup(ov.group));
    x.c.fill(left.inset(-1.0), 10.0, 0x0B0D10);
    x.c.fill(left, 10.0, 0x1D2129);
    x.c.stroke(left, 10.0, LINE, 1.0);
    x.hits.push(Hit { id: catch, r: left, tip: String::new(), focusable: false });
    let mut ry = gy + PAD;
    let row = |x: &mut Ctx, r: R, text: &str, on: bool, hot: bool, arrow: bool| {
        if hot { x.c.fill(r, 6.0, CARD_HOVER); }
        x.c.text(text, R::new(r.x + 12.0, r.y, r.w - 34.0, r.h), Font::Small, if on { MINT } else { TEXT }, Align::Left);
        if arrow { x.c.text("›", R::new(r.right() - 24.0, r.y, 16.0, r.h), Font::Label, MUTED, Align::Center); }
    };
    let dr = R::new(gx + PAD, ry, gw - 2.0 * PAD, ROW_H);
    let did = x.id(Cmd::MenuPick(ov.button, String::new()));
    let hot = x.hot(did);
    row(x, dr, default_label(ov.button), ov.current.is_empty(), hot, false);
    x.hits.push(Hit { id: did, r: dr, tip: String::new(), focusable: true });
    ry += ROW_H + 4.0;
    x.c.line(gx + 10.0, ry, gx + gw - 10.0, ry, LINE, 1.0);
    ry += 5.0;
    let mut hot_group = None;
    let mut rects = Vec::new();
    for (gi, (name, items)) in GROUPS.iter().enumerate() {
        let r = R::new(gx + PAD, ry, gw - 2.0 * PAD, ROW_H);
        let id = x.id(Cmd::MenuGroup(gi));
        let hot = x.hot(id);
        if hot { hot_group = Some(gi); }
        let has_current = items.iter().any(|(_, k)| k.eq_ignore_ascii_case(&ov.current));
        row(x, r, name, has_current, hot || gi == ov.group, true);
        x.hits.push(Hit { id, r, tip: String::new(), focusable: true });
        rects.push(r);
        ry += ROW_H;
    }
    // Commands of the shown group, level with it.
    let g = hot_group.unwrap_or(ov.group).min(GROUPS.len() - 1);
    let items = GROUPS[g].1;
    let ih = PAD * 2.0 + ROW_H * items.len() as f32;
    let iy = (rects[g].y - PAD).min(view_h() - 8.0 - ih).max(gy);
    let right = R::new(gx + gw + 4.0, iy, iw, ih);
    x.c.fill(right.inset(-1.0), 10.0, 0x0B0D10);
    x.c.fill(right, 10.0, 0x1D2129);
    x.c.stroke(right, 10.0, LINE, 1.0);
    let catch2 = x.id(Cmd::MenuGroup(g));
    x.hits.push(Hit { id: catch2, r: right, tip: String::new(), focusable: false });
    for (i, (label, keys)) in items.iter().enumerate() {
        let r = R::new(right.x + PAD, iy + PAD + i as f32 * ROW_H, iw - 2.0 * PAD, ROW_H);
        let id = x.id(Cmd::MenuPick(ov.button, keys.to_string()));
        let hot = x.hot(id);
        row(x, r, label, keys.eq_ignore_ascii_case(&ov.current), hot, false);
        x.hits.push(Hit { id, r, tip: String::new(), focusable: true });
    }
    hot_group
}

fn default_label(b: MButton) -> &'static str {
    match b { MButton::Dpi => "Cycle DPI", MButton::Middle => "Middle click", MButton::Back => "Back", MButton::Forward => "Forward" }
}

/// What a button does, in words.
fn bind_label(b: MButton, bind: &crate::config::ButtonBind) -> String {
    let k = bind.keys.trim();
    let base = if k.is_empty() { default_label(b).to_string() } else {
        COMMANDS.iter().find(|(_, c)| c.eq_ignore_ascii_case(k)).map(|(l, _)| l.to_string()).unwrap_or_else(|| crate::config::short(k, 22))
    };
    if bind.repeat && !k.is_empty() { format!("{base} · repeat") } else { base }
}

/// Mouse seen from above with call-outs to its buttons; the selected button's assignment below.
/// Returns the y below.
#[allow(clippy::too_many_arguments)]
fn buttons_section(x: &mut Ctx, p: &crate::config::MouseProfile, key: &str, v: MouseView, cx: f32, cw: f32, mut y: f32, _field_rect: &mut Option<R>) -> f32 {
    let logi = key.starts_with("logi:");
    let (a, b) = (54.0f32, 104.0f32);
    let mx = cx + cw / 2.0;
    let top = y + 16.0;
    // Body: a superellipse, a little narrower at the front.
    let mut pts = Vec::new();
    for k in 0..96 {
        let t = k as f32 / 96.0 * std::f32::consts::TAU;
        let (sn, cs) = t.sin_cos();
        let px = cs.signum() * cs.abs().powf(2.0 / 2.6) * a;
        let py = sn.signum() * sn.abs().powf(2.0 / 2.6) * b;
        let widen = 0.86 + 0.14 * (py / b + 1.0) / 2.0;
        pts.push((mx + px * widen, top + b + py));
    }
    x.c.path(&pts, true, true, 0x1E222A, 0.0);
    x.c.path(&pts, true, false, 0x3A404A, 1.5);
    // Split between the two main buttons, and where they end.
    x.c.line(mx, top + 2.0, mx, top + 0.74 * b, 0x3A404A, 1.2);
    x.c.path(&[(mx - a * 0.84, top + 0.70 * b), (mx - a * 0.3, top + 0.76 * b), (mx + a * 0.3, top + 0.76 * b), (mx + a * 0.84, top + 0.70 * b)], false, false, 0x3A404A, 1.2);
    let wheel = R::new(mx - 7.0, top + 0.20 * b, 14.0, 34.0);
    x.c.fill(wheel, 6.0, 0x2A2F38);
    x.c.stroke(wheel, 6.0, 0x4A515C, 1.0);
    let dpi_r = R::new(mx - 6.0, wheel.bottom() + 8.0, 12.0, 14.0);
    if logi { x.c.fill(dpi_r, 4.0, 0x2A2F38); x.c.stroke(dpi_r, 4.0, 0x4A515C, 1.0); x.c.circle(mx, top + 1.55 * b, 10.0, 0x3A404A, 1.5, false); }
    let side_x = mx - a * 0.95;
    let fwd = R::new(side_x - 5.0, top + 0.78 * b, 7.0, 26.0);
    let back = R::new(side_x - 5.0, fwd.bottom() + 4.0, 7.0, 26.0);
    for r in [fwd, back] { x.c.fill(r, 3.0, 0x2A2F38); x.c.stroke(r, 3.0, 0x4A515C, 1.0); }

    // Call-outs: (button or None for the fixed ones, caption, anchor, left side?, row).
    let mut outs: Vec<(Option<MButton>, &str, (f32, f32), bool, f32)> = vec![
        (None, "Primary click", (mx - a * 0.45, top + 0.36 * b), true, 0.0),
        (Some(MButton::Forward), "Forward button", (fwd.x, fwd.cy()), true, 1.0),
        (Some(MButton::Back), "Back button", (back.x, back.cy()), true, 2.0),
        (None, "Secondary click", (mx + a * 0.45, top + 0.36 * b), false, 0.0),
        (Some(MButton::Middle), "Middle button", (mx + 7.0, wheel.cy()), false, 1.0),
    ];
    if logi { outs.push((Some(MButton::Dpi), "DPI button", (mx + 6.0, dpi_r.cy()), false, 2.0)); }
    // Each label sits level with its button when there is room, below the previous one otherwise.
    let mut next_y = [top, top];
    for (btn, caption, (ax, ay), left, _row) in outs {
        let bw = 150.0;
        let side = if left { 0 } else { 1 };
        let ly = (ay - 21.0).max(next_y[side]);
        next_y[side] = ly + 48.0;
        let r = R::new(if left { cx } else { cx + cw - bw }, ly, bw, 42.0);
        let selected = btn == Some(v.btn);
        let value = match btn { Some(bb) => bind_label(bb, p.bind(bb)), None => if left { "Left click".into() } else { "Right click".into() } };
        let col = if selected { MINT } else if btn.is_some() { 0x8C95A3 } else { 0x4A515C };
        let ex = if left { r.right() } else { r.x };
        let elbow = if left { ax - 18.0 } else { ax + 18.0 };
        x.c.line(ex, r.cy(), elbow, r.cy(), col, 1.0);
        x.c.line(elbow, r.cy(), ax, ay, col, 1.0);
        x.c.circle(ax, ay, 3.5, if selected { MINT } else { TEXT }, 0.0, true);
        if let Some(bb) = btn {
            let id = x.id(Cmd::BtnSel(bb));
            x.c.fill(r, 8.0, if selected { CARD_HOVER } else if x.hot(id) { CARD } else { 0x171A20 });
            if selected { x.c.stroke(r, 8.0, MINT, 1.0); }
            x.hits.push(Hit { id, r, tip: String::new(), focusable: true });
        }
        let al = if left { Align::Left } else { Align::Right };
        let tr = R::new(r.x + 10.0, r.y + 3.0, r.w - 20.0, 18.0);
        x.c.text(caption, tr, Font::Tiny, MUTED, al);
        x.c.text(&value, R::new(tr.x, r.y + 19.0, tr.w, 20.0), Font::Small, if btn.is_some() { TEXT } else { MUTED }, al);
    }
    y = top + 2.0 * b + 24.0;

    // Assignment of the selected button.
    let bsel = if v.btn == MButton::Dpi && !logi { MButton::Middle } else { v.btn };
    let bind = p.bind(bsel);
    let keys = bind.keys.trim().to_string();
    // One row: what the button does, then pick a command, record keys, or open the macro steps.
    x.c.text(bsel.label(), R::new(cx, y, 200.0, 20.0), Font::Small, MUTED, Align::Left);
    y += 22.0;
    let recording = v.capture == Some((bsel, true));
    let single = matches!(crate::macros::parse(&keys).as_deref(), Ok([crate::macros::Step::Combo { .. }]) | Ok([crate::macros::Step::Capture]) | Ok([crate::macros::Step::Click(_)]));
    let macro_open = v.bind_tab == 2 || recording || bind.repeat || (!keys.is_empty() && !single && COMMANDS.iter().all(|(_, c)| !c.eq_ignore_ascii_case(&keys)));
    let bw = [124.0, 84.0];
    let fw = cw - bw.iter().sum::<f32>() - 2.0 * 6.0;
    let fr = R::new(cx, y, fw, 32.0);
    x.c.fill(fr, 8.0, if recording { 0x0E0F14 } else { CARD });
    x.c.stroke(fr, 8.0, if recording { MINT } else { LINE }, 1.0);
    let t = if recording && keys.is_empty() { "Press the keys…".to_string() } else { bind_label(bsel, bind) };
    x.c.text(&t, R::new(fr.x + 12.0, fr.y, fr.w - 24.0, fr.h), Font::Label, TEXT, Align::Left);
    let mut bx = cx + fw + 6.0;
    let menu_open = v.menu.map(|m| m.0 == bsel).unwrap_or(false);
    let br = R::new(bx, y + 1.0, bw[0], 30.0);
    x.button(br, "Commands  ▾", Cmd::BindMenu(bsel), menu_open, "");
    if menu_open { MENU.with(|m| *m.borrow_mut() = Some(MenuOverlay { button: bsel, anchor: br, group: v.menu.map(|m| m.1).unwrap_or(0), current: keys.clone() })); }
    bx += bw[0] + 6.0;
    x.button(R::new(bx, y + 1.0, bw[1], 30.0), "Macro", Cmd::BindTab(2), macro_open, "Record keys; pauses between them are kept");
    y += 42.0;
    if !macro_open { return y; }
    let steps = crate::macros::split(&keys);
    let mut px = cx;
    for (i, st) in steps.iter().enumerate() {
        let delay = st.to_ascii_lowercase().ends_with("ms") && st[..st.len() - 2].trim().parse::<u32>().is_ok();
        let label = crate::config::short(st, 18);
        let w = 44.0 + label.chars().count() as f32 * 7.0;
        if px + w > cx + cw { px = cx; y += 38.0; }
        let r = R::new(px, y, w, 30.0);
        if delay {
            let id = x.id(Cmd::BindDelayCycle(bsel, i));
            x.c.fill(r, 8.0, if x.hot(id) { CARD_HOVER } else { 0x171A20 });
            x.c.stroke(r, 8.0, LINE, 1.0);
            x.hits.push(Hit { id, r: R::new(r.x, r.y, r.w - 26.0, r.h), tip: "Change the pause".into(), focusable: true });
        } else {
            x.c.fill(r, 8.0, CARD_HOVER);
        }
        x.c.text(&label, R::new(r.x + 10.0, r.y, r.w - 34.0, r.h), Font::Small, if delay { MUTED } else { TEXT }, Align::Left);
        x.icon_button(R::new(r.right() - 26.0, r.y + 3.0, 22.0, 24.0), Icon::Close, Cmd::BindStepRemove(bsel, i), "Remove", true);
        px += w + 6.0;
    }
    // Record sits after the steps when it fits.
    if px + 96.0 > cx + cw { px = cx; if !steps.is_empty() { y += 38.0; } }
    x.button(R::new(px, y, 96.0, 30.0), if recording { "Stop" } else { "Record" }, Cmd::BindRecord(bsel), recording, "Press keys one after another; Esc or Stop ends");
    y += 38.0;
    x.check(cx + 4.0, y + 20.0, bind.repeat, Cmd::MouseRepeat(bsel), "Repeat while held");
    x.c.text("Repeat while held", R::new(cx + 30.0, y, 200.0, 40.0), Font::Label, TEXT, Align::Left);
    if bind.repeat {
        let sx = cx + cw - 122.0;
        x.icon_button(R::new(sx, y + 6.0, 28.0, 28.0), Icon::Down, Cmd::MouseInterval(bsel, -10), "Faster", bind.interval_ms > 10);
        x.c.text(&format!("{} ms", bind.interval_ms), R::new(sx + 28.0, y, 66.0, 40.0), Font::Label, TEXT, Align::Center);
        x.icon_button(R::new(sx + 94.0, y + 6.0, 28.0, 28.0), Icon::Up, Cmd::MouseInterval(bsel, 10), "Slower", bind.interval_ms < 1000);
    }
    y + 44.0
}

/// A key or combination pressed while Settings captures for a button.
fn bind_key(app: &mut App, b: MButton, combo: String, record: bool) {
    let Some((m, t)) = mouse_target(app) else { return };
    let bb = app.cfg.mice[m].profiles[t].bind_mut(b);
    if record {
        // The pause since the previous key is kept as a step (rounded to 10 ms).
        let now = std::time::Instant::now();
        let gap = app.settings.as_mut().and_then(|s| s.last_key_at.replace(now)).map(|t| ((now - t).as_millis() as u32 + 5) / 10 * 10);
        let bb = app.cfg.mice[m].profiles[t].bind_mut(b);
        bb.keys = match (bb.keys.trim().is_empty(), gap) {
            (true, _) => combo,
            (false, Some(ms)) => format!("{}, {}ms, {combo}", bb.keys.trim(), ms.clamp(10, 5000)),
            (false, None) => format!("{}, {combo}", bb.keys.trim()),
        };
    } else {
        bb.keys = combo;
        if let Some(s) = app.settings.as_mut() { s.bind_capture = None; }
        app.register_hotkeys();
    }
    mouse_saved(app, m);
}

/// One tab per device on Settings › Devices: a battery device, a configurable mouse, or both.
struct DevTabInfo { name: String, icon: Icon, sub: String, dev: Option<usize>, mouse: Option<usize>, kbd: Option<usize>, pad: Option<usize> }

/// Model word of a mouse name ("G304", "R1"): the first word with a digit.
fn model_word(name: &str) -> Option<String> {
    name.split_whitespace().find(|w| w.chars().any(|c| c.is_ascii_digit())).map(|w| w.to_ascii_lowercase())
}

fn device_tabs(cfg: &crate::config::Config, snap: &crate::state::Snapshot, mice: &crate::mouse::State) -> Vec<DevTabInfo> {
    let mut used = vec![false; cfg.mice.len()];
    let mut pad_used = false;
    let mut out = Vec::new();
    for (i, d) in cfg.devices.iter().enumerate() {
        let name = d.label.clone().filter(|l| !l.trim().is_empty()).unwrap_or_else(|| if d.name.is_empty() { d.key.clone() } else { d.name.clone() });
        let low = d.name.to_ascii_lowercase();
        let mouse = if d.kind == "mouse" {
            cfg.mice.iter().enumerate().find(|(mi, m)| !used[*mi] && model_word(&m.name).map(|w| low.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| t == w)).unwrap_or(false)).map(|(mi, _)| mi)
        } else { None };
        if let Some(mi) = mouse { used[mi] = true; }
        let sub = match snap.devices.iter().find(|v| v.key == d.key) { Some(v) => views::device_item(v, d.threshold).value, None => "—".into() };
        // The BIGBIG WON battery entry (dongle) carries the controller's settings.
        let pad = if d.key.starts_with("bigbigwon") && !mice.pads.is_empty() && !pad_used { pad_used = true; Some(0) } else { None };
        out.push(DevTabInfo { name, icon: Icon::for_kind(d.icon.as_deref().unwrap_or(&d.kind)), sub, dev: Some(i), mouse, kbd: None, pad });
    }
    for (mi, m) in cfg.mice.iter().enumerate() {
        if !used[mi] { out.push(DevTabInfo { name: m.name.clone(), icon: Icon::Mouse, sub: "Settings".into(), dev: None, mouse: Some(mi), kbd: None, pad: None }); }
    }
    // Wired keyboards have no battery: they only come from the lighting scan.
    for (ki, k) in mice.keyboards.iter().enumerate() {
        out.push(DevTabInfo { name: k.kb.name.clone(), icon: Icon::Keyboard, sub: "Cable".into(), dev: None, mouse: None, kbd: Some(ki), pad: None });
    }
    for (pi, p) in mice.pads.iter().enumerate() {
        if pi == 0 && pad_used { continue; }
        out.push(DevTabInfo { name: p.pad.name.clone(), icon: Icon::Gamepad, sub: "Settings".into(), dev: None, mouse: None, kbd: None, pad: Some(pi) });
    }
    out
}

/// Battery options of device `i`: icon, name (click to rename), panel / bar / tray, alert, forget.
#[allow(clippy::too_many_arguments)]
fn device_card(x: &mut Ctx, cfg: &crate::config::Config, snap: &crate::state::Snapshot, i: usize, renaming: Option<usize>, rename_rect: &mut Option<R>, cx: f32, cw: f32, mut y: f32) -> f32 {
    let Some(d) = cfg.devices.get(i) else { return y };
    let cols = [("Panel", cw - 300.0), ("Bar", cw - 252.0), ("Tray", cw - 204.0), ("Alert below", cw - 144.0)];
    for (t, off) in cols { x.c.text(t, R::new(cx + off - 14.0, y, 76.0, 20.0), Font::Small, MUTED, if t == "Alert below" { Align::Center } else { Align::Left }); }
    y += 22.0;
    let card = R::new(cx, y, cw, 52.0);
    x.c.fill(card, 9.0, CARD);
    let live = snap.devices.iter().find(|s| s.key == d.key);
    let icon_id = x.id(Cmd::DevIcon(i));
    let ir = R::new(cx + 8.0, card.cy() - 16.0, 32.0, 32.0);
    if x.hot(icon_id) { x.c.fill(ir, 7.0, CARD_HOVER); }
    x.c.icon(Icon::for_kind(d.icon.as_deref().unwrap_or(&d.kind)), ir.cx(), ir.cy(), 20.0, TEXT);
    x.hits.push(Hit { id: icon_id, r: ir, tip: "Change icon".into(), focusable: true });
    let name = d.label.clone().filter(|l| !l.trim().is_empty()).unwrap_or_else(|| if d.name.is_empty() { d.key.clone() } else { d.name.clone() });
    let sub = match live {
        Some(v) => { let it = views::device_item(v, d.threshold); format!("{}{}", it.value, if v.stale { " · last read" } else if v.charging { " · charging" } else { "" }) }
        None => "Not seen recently".into(),
    };
    let nr = R::new(cx + 42.0, y + 5.0, cw - 352.0, 24.0);
    if renaming == Some(i) {
        x.c.fill(nr, 6.0, 0x0E0F14);
        x.c.stroke(nr, 6.0, MINT, 1.0);
        *rename_rect = Some(R::new(nr.x + 6.0, nr.y + 2.0, nr.w - 12.0, nr.h - 4.0));
    } else {
        let name_id = x.id(Cmd::DevRename(i));
        if x.hot(name_id) { x.c.fill(nr, 6.0, CARD_HOVER); }
        x.c.text(&crate::config::short(&name, 30), R::new(cx + 46.0, y + 6.0, cw - 360.0 + 4.0, 22.0), Font::Label, TEXT, Align::Left);
        x.hits.push(Hit { id: name_id, r: nr, tip: "Rename".into(), focusable: true });
    }
    x.c.text(&sub, R::new(cx + 46.0, y + 26.0, cw - 360.0, 18.0), Font::Small, MUTED, Align::Left);
    x.check(cx + cw - 300.0, card.cy(), d.panel, Cmd::DevPanel(i), "Show in panel");
    x.check(cx + cw - 252.0, card.cy(), d.bar, Cmd::DevBar(i), "Show in bar");
    let sx = cx + cw - 168.0;
    x.icon_button(R::new(sx, y + 12.0, 26.0, 28.0), Icon::Down, Cmd::DevThreshold(i, -5), "Lower threshold", d.threshold > 0);
    let t = if d.threshold == 0 { "Off".to_string() } else { format!("{}%", d.threshold) };
    x.c.text(&t, R::new(sx + 26.0, y, 44.0, 52.0), Font::Label, if d.threshold == 0 { MUTED } else { TEXT }, Align::Center);
    x.icon_button(R::new(sx + 70.0, y + 12.0, 26.0, 28.0), Icon::Up, Cmd::DevThreshold(i, 5), "Raise threshold", d.threshold < 90);
    x.check(cx + cw - 204.0, card.cy(), d.tray, Cmd::DevTray(i), "Show in tray");
    x.icon_button(R::new(cx + cw - 28.0, y + 11.0, 26.0, 30.0), Icon::Trash, Cmd::DevForget(i), "Forget device", true);
    y + 60.0
}

/// The profile being edited: (mouse index, tab).
fn mouse_target(app: &App) -> Option<(usize, usize)> {
    let s = app.settings.as_ref()?;
    let m = s.mouse_sel;
    if m >= app.cfg.mice.len() { return None; }
    Some((m, s.mouse_tab.min(crate::config::MOUSE_PROFILES - 1)))
}

fn mouse_caps(app: &App, m: usize) -> Option<glance_mouse::Caps> {
    let key = &app.cfg.mice.get(m)?.key;
    app.mice.snapshot().mice.into_iter().find(|l| &l.mouse.key == key).map(|l| l.mouse.caps)
}

/// Saves the config and sends the edited profile to the mouse.
fn mouse_saved(app: &mut App, m: usize) {
    app.cfg.normalize();
    app.cfg.save();
    let key = app.cfg.mice.get(m).map(|c| c.key.clone());
    app.apply_mouse(key.as_deref());
    if let Some(s) = app.settings.as_ref() { win::invalidate(s.surface.hwnd); }
}

fn run_mouse(app: &mut App, cmd: Cmd) {
    match cmd {
        Cmd::BtnSel(b) => { let stop = app.settings.as_mut().map(|s| { s.btn_sel = b; s.close_rename(); s.bind_capture.take().is_some() }).unwrap_or(false); if stop { app.register_hotkeys(); } return; }
        Cmd::BindTab(t) => { let stop = app.settings.as_mut().map(|s| { s.bind_tab = if s.bind_tab == t { 0 } else { t }; s.close_rename(); s.bind_capture.take().is_some() }).unwrap_or(false); if stop { app.register_hotkeys(); } return; }
        Cmd::MouseTab(i) => { if let Some(s) = app.settings.as_mut() { s.mouse_tab = i; s.close_rename(); } app.apply_mouse(None); return; }
        Cmd::MouseRescan => { app.mice.rescan(); set_message(app, "Scanning…".into(), false); return; }
        _ => {}
    }
    let Some((m, t)) = mouse_target(app) else { return };
    let caps = mouse_caps(app, m);
    match cmd {
        Cmd::MouseDpiEdit(i) => {
            let v = app.cfg.mice[m].profiles[t].dpi.get(i).copied().unwrap_or(800);
            if let Some(s) = app.settings.as_mut() { s.open_field(Field::Dpi(i), i, &v.to_string()); }
            return;
        }
        Cmd::BindRecord(b) => {
            let was = app.settings.as_ref().and_then(|s| s.bind_capture);
            if was == Some((b, true)) {
                if let Some(s) = app.settings.as_mut() { s.bind_capture = None; }
                app.register_hotkeys();
            } else {
                // Glance's own shortcuts would eat the keys while they are being recorded.
                unsafe { let _ = UnregisterHotKey(Some(app.main), 1); let _ = UnregisterHotKey(Some(app.main), 2); }
                crate::keyhook::uninstall();
                app.cfg.mice[m].profiles[t].bind_mut(b).keys.clear();
                app.cfg.save();
                if let Some(s) = app.settings.as_mut() { s.bind_capture = Some((b, true)); s.last_key_at = None; s.bind_tab = 2; s.menu = None; s.close_rename(); unsafe { let _ = SetFocus(Some(s.surface.hwnd)); } }
            }
            if let Some(s) = app.settings.as_ref() { win::invalidate(s.surface.hwnd); }
            return;
        }
        Cmd::BindMenu(b) => {
            if let Some(s) = app.settings.as_mut() { s.menu = if s.menu.map(|m| m.0 == b).unwrap_or(false) { None } else { Some((b, 0)) }; win::invalidate(s.surface.hwnd); }
            return;
        }
        Cmd::MenuGroup(g) => {
            if let Some(s) = app.settings.as_mut() { if let Some(m) = s.menu.as_mut() { m.1 = g; } win::invalidate(s.surface.hwnd); }
            return;
        }
        Cmd::MenuPick(b, keys) => {
            if let Some(s) = app.settings.as_mut() { s.menu = None; }
            let p = app.cfg.mice[m].profiles[t].bind_mut(b);
            p.keys = keys;
            p.repeat = false;
            mouse_saved(app, m);
            return;
        }
        Cmd::MouseAppAdd => {
            app.defer(move || {
                // Games on the desktop are shortcuts (.lnk) or Steam links (.url): find the exes they run.
                if let Some(path) = pick_ex(false, &[("Apps, shortcuts and games", "*.exe;*.lnk;*.url"), ("All files", "*.*")], "Choose an app or game", true) {
                    let exes = crate::apppick::exes_for(&path);
                    crate::log(&format!("mouse profile {}: {} -> {:?}", t + 1, path, exes));
                    with_app(|a| {
                        if exes.is_empty() {
                            set_message(a, "No app found in that shortcut: open the app, come back and click + its name".into(), true);
                            return;
                        }
                        if let Some(p) = a.cfg.mice.get_mut(m).and_then(|c| c.profiles.get_mut(t)) { for e in exes { if !p.apps.contains(&e) { p.apps.push(e); } } }
                        mouse_saved(a, m);
                    });
                }
            });
            return;
        }
        _ => {}
    }
    let p = &mut app.cfg.mice[m].profiles[t];
    match cmd {
        Cmd::MouseStage(i) => p.stage = i as u8,
        Cmd::MouseDpiAdd => {
            let max = caps.as_ref().map(|c| c.dpi_max).unwrap_or(12000);
            let next = (p.dpi.last().copied().unwrap_or(800) * 2).min(max);
            p.dpi.push(next);
        }
        Cmd::MouseDpiRemove => { if p.dpi.len() > 1 { p.dpi.pop(); p.colors.truncate(p.dpi.len()); } }
        Cmd::MouseRate(r) => p.rate = r,
        Cmd::MouseOpt(id, v) => { p.options.insert(id, v); }
        Cmd::MouseColor(i) => {
            while p.colors.len() <= i { let n = p.colors.len(); p.colors.push(STAGE_COLORS[n % STAGE_COLORS.len()]); }
            let pos = STAGE_COLORS.iter().position(|c| *c == p.colors[i]).map(|x| x + 1).unwrap_or(0);
            p.colors[i] = STAGE_COLORS[pos % STAGE_COLORS.len()];
        }
        Cmd::MouseRepeat(b) => { let bb = p.bind_mut(b); bb.repeat = !bb.repeat; }
        Cmd::BindSet(b, keys) => { p.bind_mut(b).keys = keys; }
        Cmd::BindStepRemove(b, i) => { let bb = p.bind_mut(b); let mut v = crate::macros::split(&bb.keys); if i < v.len() { v.remove(i); } bb.keys = v.join(", "); }
        Cmd::BindDelayCycle(b, i) => {
            const DELAYS: [u32; 7] = [10, 25, 50, 100, 250, 500, 1000];
            let bb = p.bind_mut(b);
            let mut v = crate::macros::split(&bb.keys);
            if let Some(st) = v.get_mut(i) {
                let cur = st.to_ascii_lowercase().trim_end_matches("ms").trim().parse::<u32>().unwrap_or(50);
                let next = DELAYS.iter().copied().find(|d| *d > cur).unwrap_or(DELAYS[0]);
                *st = format!("{next}ms");
            }
            bb.keys = v.join(", ");
        }
        Cmd::MouseInterval(b, d) => { let bb = p.bind_mut(b); bb.interval_ms = (bb.interval_ms as i32 + d).clamp(10, 1000) as u32; }
        Cmd::MouseAppQuick(exe) => { if !p.apps.contains(&exe) { p.apps.push(exe); } }
        Cmd::MouseAppRemove(i) => { if i < p.apps.len() { crate::log(&format!("mouse profile {}: app {} removed", t + 1, p.apps[i])); p.apps.remove(i); } }
        _ => return,
    }
    mouse_saved(app, m);
}

/// Enter in the DPI or button field.
fn finish_mouse_field(app: &mut App, field: Field, text: &str) {
    let Some((m, t)) = mouse_target(app) else { return };
    match field {
        Field::Dpi(i) => {
            let caps = mouse_caps(app, m);
            let Ok(v) = text.trim().parse::<u32>() else { set_message(app, "Type a number".into(), true); return };
            let (lo, hi, step) = caps.map(|c| (c.dpi_min, c.dpi_max, c.dpi_step.max(1))).unwrap_or((100, 26000, 50));
            let v = ((v.clamp(lo, hi) + step / 2) / step * step).clamp(lo, hi);
            if let Some(d) = app.cfg.mice[m].profiles[t].dpi.get_mut(i) { *d = v; }
        }
        Field::Device | Field::PadMacro(..) => return,
    }
    mouse_saved(app, m);
}

/// `--preview`: Settings › Mouse content for sample mice (no window, no hardware).
pub fn preview_mouse(c: &mut Canvas, cfg: &crate::config::Config, st: &crate::mouse::State, sel: usize, tab: usize) -> f32 {
    let mut hits = Vec::new();
    let mut cmds = Vec::new();
    let mut x = Ctx { c, hits: &mut hits, cmds: &mut cmds, hover: Id::None };
    let mut fr = None;
    let cw = W - NAV_W - 56.0;
    let v = MouseView { sel, tab, field: None, btn: MButton::Forward, bind_tab: 2, capture: None, menu: if tab == 1 { Some((MButton::Forward, 3)) } else { None } };
    let mut y = 22.0;
    if let Some(i) = cfg.devices.iter().position(|d| d.kind == "mouse") { y = device_card(&mut x, cfg, &crate::state::Snapshot::default(), i, None, &mut fr, 28.0, cw, y) + 8.0; }
    let end = paint_mouse(&mut x, cfg, st, &["game.exe".to_string()], v, 28.0, cw, y, &mut fr);
    if let Some(ov) = MENU.with(|m| m.borrow_mut().take()) { draw_menu(&mut x, ov); }
    end
}


/// Media keys a keyboard key can send: (label, consumer usage).
const KBD_MEDIA: [(&str, u16); 6] = [("Play / pause", 0xCD), ("Next track", 0xB5), ("Previous track", 0xB6), ("Volume up", 0xE9), ("Volume down", 0xEA), ("Mute", 0xE2)];

/// Name of a HID keyboard usage, in the app's key names.
fn hid_name(u: u8) -> String {
    match u {
        0xE0 => "Ctrl".into(), 0xE1 => "Shift".into(), 0xE2 => "Alt".into(), 0xE3 => "Win".into(),
        0xE4 => "Right Ctrl".into(), 0xE5 => "Right Shift".into(), 0xE6 => "Right Alt".into(), 0xE7 => "Right Win".into(),
        0x53 => "Num Lock".into(), 0x54 => "Num /".into(), 0x55 => "Num *".into(), 0x56 => "Num -".into(), 0x57 => "Num +".into(), 0x58 => "Num Enter".into(),
        0x59..=0x61 => format!("Num {}", u - 0x58), 0x62 => "Num 0".into(), 0x63 => "Num .".into(), 0x39 => "Caps Lock".into(), 0x46 => "Print Screen".into(),
        0x2D => "-".into(), 0x2E => "=".into(), 0x2F => "[".into(), 0x30 => "]".into(), 0x31 => "\\".into(), 0x33 => ";".into(), 0x34 => "'".into(),
        0x35 => "`".into(), 0x36 => ",".into(), 0x37 => ".".into(), 0x38 => "/".into(), 0x47 => "Scroll Lock".into(), 0x48 => "Pause".into(), 0x65 => "Menu".into(),
        _ => (0u16..=0xFF).find(|vk| kbd_hid(*vk, false) == Some(u)).and_then(crate::macros::vk_text).unwrap_or_else(|| format!("Key {u:#04x}")),
    }
}

/// What a key-map slot does, in words.
fn keycode_label(c: glance_mouse::akko::KeyCode, fn_layer: bool) -> String {
    match c {
        [0, 0, 0, 0] => if fn_layer { "Same as base".into() } else { "Off".into() },
        [0, 0, u, 0] => hid_name(u),
        [0, m, u, 0] if (0xE0..=0xE7).contains(&m) => format!("{}+{}", hid_name(m), hid_name(u)),
        [3, 0, lo, hi] => { let v = u16::from_le_bytes([lo, hi]); KBD_MEDIA.iter().find(|(_, x)| *x == v).map(|(l, _)| l.to_string()).unwrap_or_else(|| format!("Media {v:#06x}")) }
        [0x0A, 1, 0, 0] => "Fn".into(),
        _ => "Keyboard function".into(),
    }
}

/// A key or combination pressed while recording, as a key-map value (one modifier at most).
fn keycode_from_vk(vk: u16, extended: bool, mods: &[u8]) -> Option<glance_mouse::akko::KeyCode> {
    let u = kbd_hid(vk, extended)?;
    Some([0, mods.first().copied().unwrap_or(0), u, 0])
}

/// HID usage of a Windows virtual key for the keyboard's key map (the number-pad Enter is the
/// extended Enter).
fn kbd_hid(vk: u16, extended: bool) -> Option<u8> {
    Some(match vk {
        0x0D if extended => 0x58,
        0x14 => 0x39, 0x13 => 0x48, 0x91 => 0x47, 0x90 => 0x53, 0x5D => 0x65,
        0xBA => 0x33, 0xBB => 0x2E, 0xBC => 0x36, 0xBD => 0x2D, 0xBE => 0x37, 0xBF => 0x38, 0xC0 => 0x35,
        0xDB => 0x2F, 0xDC => 0x31, 0xDD => 0x30, 0xDE => 0x34,
        0x60 => 0x62, 0x61..=0x69 => (vk - 0x61 + 0x59) as u8, 0x6A => 0x55, 0x6B => 0x57, 0x6D => 0x56, 0x6E => 0x63, 0x6F => 0x54,
        _ => return crate::mouse::vk_usage(vk),
    })
}

/// Ends recording a key (any way: key pressed, another key chosen, tab or page changed, window
/// closed) and gives Glance its shortcuts back.
fn stop_kbd_capture(app: &mut App) {
    let was = app.settings.as_mut().map(|s| std::mem::replace(&mut s.kbd_capture, false)).unwrap_or(false);
    if was { app.register_hotkeys(); }
}

/// Keyboard tab: lighting, then the board with per-key colours or the key map.
fn paint_keyboard(x: &mut Ctx, ki: usize, k: &crate::mouse::KbdLive, kc: Option<&crate::config::KbdCfg>, v: KbdView, cx: f32, cw: f32, mut y: f32, on: bool) -> f32 {
    use glance_mouse::akko::MODES;
    let busy = k.busy.clone();
    let head = if k.kb.firmware.is_empty() { "Cable".to_string() } else { format!("Cable · firmware {}", k.kb.firmware) };
    let line = match (&busy, &k.error) {
        (Some(b), _) => (format!("{head} · {b}"), false),
        (None, Some(e)) => (format!("{head} · {}", crate::config::short(e, 50)), true),
        _ => (head, false),
    };
    x.c.text(&line.0, R::new(cx, y, cw, 22.0), Font::Small, if line.1 { ORANGE } else if busy.is_some() { MINT } else { MUTED }, Align::Left);
    y += 30.0;
    x.label(cx, y, cw - 60.0, "Glance sets this keyboard", if on { "Lighting and key map" } else { "Off: its own app sets it" });
    x.toggle(cx + cw - 40.0, y + ROW / 2.0, on, Cmd::DevControl(k.kb.key.clone()), "");
    y += ROW + 4.0;
    if !on { return y; }
    // Keyboards whose lighting Glance does not set (Leobog): the key map only.
    if !glance_mouse::akko::has_lighting(&k.kb) { return paint_board(x, ki, k, kc, KbdView { view: 1, ..v }, cx, cw, y, false); }
    let Some(l) = k.light else {
        x.c.text("Lighting could not be read", R::new(cx, y, cw, ROW), Font::Label, MUTED, Align::Left);
        return y + ROW;
    };
    let set = |f: &dyn Fn(&mut glance_mouse::akko::Light)| { let mut n = l; f(&mut n); Cmd::KbdLight(ki, n) };
    // Effects; per-key colours (13) are chosen below, with the picture.
    let modes: Vec<(u8, &str)> = glance_mouse::akko::modes(&k.kb).into_iter().filter(|(m, _)| *m != 13).collect();
    let name = MODES.iter().find(|(m, _)| *m == l.mode).map(|(_, n)| n.to_string()).unwrap_or_else(|| format!("Mode {}", l.mode));
    let i = modes.iter().position(|(m, _)| *m == l.mode);
    let prev = match i { Some(i) => modes[i.saturating_sub(1)].0, None => modes[0].0 };
    let next = match i { Some(i) => modes[(i + 1).min(modes.len() - 1)].0, None => modes[0].0 };
    let (can_prev, can_next) = match i { Some(i) => (i > 0, i + 1 < modes.len()), None => (true, true) };
    x.label(cx, y, 200.0, "Lighting", "");
    let sx = cx + cw - 222.0;
    x.icon_button(R::new(sx, y + 10.0, 28.0, 28.0), Icon::Down, set(&|n| n.mode = prev), "Previous effect", can_prev);
    x.c.text(&name, R::new(sx + 28.0, y, 166.0, ROW), Font::Label, TEXT, Align::Center);
    x.icon_button(R::new(sx + 194.0, y + 10.0, 28.0, 28.0), Icon::Up, set(&|n| n.mode = next), "Next effect", can_next);
    y += ROW;
    x.label(cx, y, 200.0, "Brightness", "");
    let items: Vec<(String, Cmd, bool)> = (0..=4u8).map(|b| (b.to_string(), set(&|n| n.brightness = b), l.brightness == b)).collect();
    segments(x, cx + cw, y, &items);
    y += ROW;
    if l.mode != 1 && l.mode != 13 {
        x.label(cx, y, 200.0, "Speed", "");
        let items: Vec<(String, Cmd, bool)> = (1..=5u8).map(|s| (s.to_string(), set(&|n| n.speed = s), l.speed == s)).collect();
        segments(x, cx + cw, y, &items);
        y += ROW;
    }
    if l.mode != 13 {
        x.label(cx, y, 120.0, "Colour", "");
        let mut px = cx + cw - (STAGE_COLORS.len() as f32 * 34.0) - 96.0;
        x.button(R::new(px, y + 9.0, 86.0, 30.0), "Rainbow", set(&|n| n.rainbow = !n.rainbow), l.rainbow, "");
        px += 96.0;
        for c in STAGE_COLORS {
            let r = R::new(px + 6.0, y + 12.0, 24.0, 24.0);
            let id = x.id(set(&|n| { n.rainbow = false; n.color = c; }));
            x.c.circle(r.cx(), r.cy(), 10.0, c, 0.0, true);
            if !l.rainbow && l.color == c { x.c.circle(r.cx(), r.cy(), 13.5, TEXT, 1.5, false); } else if x.hot(id) { x.c.circle(r.cx(), r.cy(), 13.5, MUTED, 1.0, false); }
            x.hits.push(Hit { id, r, tip: String::new(), focusable: true });
            px += 34.0;
        }
        y += ROW;
    }
    y += 4.0; x.divider(cx, y, cw); y += 12.0;
    paint_board(x, ki, k, kc, v, cx, cw, y, true)
}

/// The board drawing: per-key colours (`colours` boards only) or the key map with the chosen key.
fn paint_board(x: &mut Ctx, ki: usize, k: &crate::mouse::KbdLive, kc: Option<&crate::config::KbdCfg>, v: KbdView, cx: f32, cw: f32, mut y: f32, colours: bool) -> f32 {
    let busy = k.busy.clone();
    let Some(layout) = glance_mouse::akko::layout(&k.kb) else { return y };
    // Colours | Keys, and the layer for keys.
    let mut items: Vec<(String, Cmd, bool)> = vec![("Per-key colours".into(), Cmd::KbdView(0), v.view == 0), ("Keys".into(), Cmd::KbdView(1), v.view == 1)];
    if !colours { items.remove(0); }
    let mut bx = cx;
    for (t, c, on) in items { let w = 24.0 + t.chars().count() as f32 * 7.2; x.button(R::new(bx, y, w, 30.0), &t, c, on, ""); bx += w + 6.0; }
    if v.view == 1 {
        let items: Vec<(String, Cmd, bool)> = vec![("Base".into(), Cmd::KbdLayer(false), !v.fn_layer), ("Fn layer".into(), Cmd::KbdLayer(true), v.fn_layer)];
        segments(x, cx + cw, y - 9.0, &items);
    }
    y += 44.0;
    // The board, scaled to the column (layout canvas 893 x 295).
    let s = cw / 893.0;
    let colors: Vec<u32> = kc.map(|c| c.colors.clone()).unwrap_or_default();
    let layer = if v.fn_layer { k.fnl.as_ref() } else { k.base.as_ref() };
    let pending = v.pending;
    for kp in layout {
        let r = R::new(cx + kp.x * s, y + kp.y * s, kp.w * s - 3.0, kp.h * s - 3.0);
        let id = x.id(Cmd::KbdKey(kp.slot));
        let sel = v.slot == Some(kp.slot);
        if v.view == 0 {
            let col = colors.get(kp.slot as usize).copied().unwrap_or(0);
            x.c.fill(r, 4.0, 0x171A20);
            x.c.fill(r.inset(3.0), 3.0, if col == 0 { 0x0E0F14 } else { col });
            if x.hot(id) { x.c.stroke(r, 4.0, MUTED, 1.0); }
        } else {
            let changed = pending.map(|p| p.contains(&(v.fn_layer, kp.slot))).unwrap_or(false);
            x.c.fill(r, 4.0, if sel { CARD_HOVER } else if x.hot(id) { CARD } else { 0x171A20 });
            if changed { x.c.stroke(r, 4.0, ORANGE, 1.0); }
            let label = match layer { Some(l) => { let c = l[kp.slot as usize]; if c == [0, 0, 0, 0] && v.fn_layer { String::new() } else { keycode_label(c, v.fn_layer) } } None => kp.label.to_string() };
            let short: String = if label.chars().count() > 6 { label.chars().take(5).collect::<String>() + "…" } else { label };
            x.c.text(&short, r, Font::Tiny, if layer.is_some() { TEXT } else { MUTED }, Align::Center);
        }
        if sel { x.c.stroke(r, 4.0, MINT, 1.5); }
        x.hits.push(Hit { id, r, tip: kp.label.to_string(), focusable: true });
    }
    y += 295.0 * s + 14.0;
    if v.view == 0 {
        // Brush, fill, send.
        x.label(cx, y, 120.0, "Paint", "");
        let mut px = cx + 90.0;
        for c in STAGE_COLORS.iter().copied().chain([0u32]) {
            let r = R::new(px, y + 12.0, 24.0, 24.0);
            let id = x.id(Cmd::KbdBrush(c));
            if c == 0 { x.c.circle(r.cx(), r.cy(), 10.0, 0x4A515C, 1.5, false); x.c.line(r.x + 5.0, r.bottom() - 5.0, r.right() - 5.0, r.y + 5.0, 0x4A515C, 1.5); } else { x.c.circle(r.cx(), r.cy(), 10.0, c, 0.0, true); }
            if v.brush == c { x.c.circle(r.cx(), r.cy(), 13.5, TEXT, 1.5, false); } else if x.hot(id) { x.c.circle(r.cx(), r.cy(), 13.5, MUTED, 1.0, false); }
            x.hits.push(Hit { id, r, tip: if c == 0 { "Off".into() } else { String::new() }, focusable: true });
            px += 32.0;
        }
        y += ROW;
        x.button(R::new(cx, y, 110.0, 30.0), "Fill all keys", Cmd::KbdFill, false, "Paint every key with the brush colour");
        x.button(R::new(cx + cw - 160.0, y, 160.0, 30.0), "Send to keyboard", Cmd::KbdSendPicture(ki), true, "Stores the colours in the keyboard and shows them (takes a few seconds)");
        return y + 44.0;
    }
    // Keys: the chosen key's action.
    if layer.is_none() {
        x.button(R::new(cx, y, 140.0, 30.0), if busy.is_some() { "Reading…" } else { "Read key map" }, Cmd::KbdLoadKeys(ki), false, "Reads the keys from the keyboard (a few seconds)");
        return y + 44.0;
    }
    let Some(slot) = v.slot else {
        x.c.text("Choose a key", R::new(cx, y, cw, 30.0), Font::Small, MUTED, Align::Left);
        if pending.map(|p| !p.is_empty()).unwrap_or(false) { x.button(R::new(cx + cw - 160.0, y, 160.0, 30.0), "Save to keyboard", Cmd::KbdSaveKeys(ki), true, ""); }
        return y + 44.0;
    };
    let cur = layer.map(|l| l[slot as usize]).unwrap_or([0; 4]);
    let kname = layout.iter().find(|kp| kp.slot == slot).map(|kp| kp.label).unwrap_or("");
    x.c.text(&format!("{} key{}", if kname.is_empty() { "Space" } else { kname }, if v.fn_layer { " · Fn layer" } else { "" }), R::new(cx, y, 300.0, 20.0), Font::Small, MUTED, Align::Left);
    y += 22.0;
    let capturing = v.capture;
    let fw = cw - 2.0 * 6.0 - 110.0 - 118.0;
    let fr = R::new(cx, y, fw, 32.0);
    x.c.fill(fr, 8.0, if capturing { 0x0E0F14 } else { CARD });
    x.c.stroke(fr, 8.0, if capturing { MINT } else { LINE }, 1.0);
    x.c.text(&if capturing { "Press a key or combination…".to_string() } else { keycode_label(cur, v.fn_layer) }, R::new(fr.x + 12.0, fr.y, fr.w - 24.0, fr.h), Font::Label, TEXT, Align::Left);
    x.button(R::new(cx + fw + 6.0, y + 1.0, 110.0, 30.0), if capturing { "Cancel" } else { "Record" }, Cmd::KbdRecord, capturing, "Press the key or combination this key should send; Esc cancels");
    x.button(R::new(cx + fw + 122.0, y + 1.0, 118.0, 30.0), "Default", Cmd::KbdDefault(ki), false, "Back to what it was before Glance changed it");
    y += 42.0;
    let mut px = cx;
    let mut specials: Vec<(String, glance_mouse::akko::KeyCode)> = vec![(if v.fn_layer { "Same as base".into() } else { "Off".into() }, [0, 0, 0, 0])];
    specials.extend(KBD_MEDIA.iter().map(|(l, u)| (l.to_string(), { let [lo, hi] = u.to_le_bytes(); [3, 0, lo, hi] })));
    for (label, code) in specials {
        let w = 22.0 + label.chars().count() as f32 * 7.0;
        if px + w > cx + cw { px = cx; y += 38.0; }
        x.button(R::new(px, y, w, 30.0), &label, Cmd::KbdSet(slot, code), cur == code, "");
        px += w + 6.0;
    }
    y += 42.0;
    if pending.map(|p| !p.is_empty()).unwrap_or(false) {
        x.button(R::new(cx + cw - 160.0, y, 160.0, 30.0), "Save to keyboard", Cmd::KbdSaveKeys(ki), true, "Writes the changed layers to the keyboard (a few seconds)");
        y += 44.0;
    }
    y
}

/// The keyboard shown on the Devices page, from the worker's list.
fn kbd_live(app: &App) -> Option<crate::mouse::KbdLive> {
    let i = app.settings.as_ref()?.kbd_sel?;
    app.mice.snapshot().keyboards.get(i).cloned()
}

/// Sets the chosen key of the shown layer to `code` (kept until "Save to keyboard").
fn kbd_assign(app: &mut App, code: glance_mouse::akko::KeyCode) {
    let Some(s) = app.settings.as_mut() else { return };
    let (Some(i), Some(slot), fnl) = (s.kbd_sel, s.kbd_slot, s.kbd_fn) else { return };
    if let Ok(mut st) = app.mice.state.lock() {
        if let Some(k) = st.keyboards.get_mut(i) {
            let layer = if fnl { k.fnl.as_mut() } else { k.base.as_mut() };
            if let Some(l) = layer { l[slot as usize] = code; }
            if !k.pending.contains(&(fnl, slot)) { k.pending.push((fnl, slot)); }
        }
    }
    win::invalidate(s.surface.hwnd);
}

fn run_kbd(app: &mut App, cmd: Cmd) {
    let hwnd = match app.settings.as_ref() { Some(s) => s.surface.hwnd, None => return };
    let live = kbd_live(app);
    match cmd {
        Cmd::KbdView(v) => {
            stop_kbd_capture(app);
            if let Some(s) = app.settings.as_mut() { s.kbd_view = v; s.kbd_slot = None; }
            if v == 1 { if let Some(k) = &live { if k.base.is_none() && k.busy.is_none() { app.mice.load_keys(&k.kb); } } }
        }
        Cmd::KbdLayer(f) => { stop_kbd_capture(app); if let Some(s) = app.settings.as_mut() { s.kbd_fn = f; } }
        Cmd::KbdKey(slot) => {
            let view = app.settings.as_ref().map(|s| s.kbd_view).unwrap_or(0);
            // Boards without per-key colours only show their keys.
            let keys_only = live.as_ref().map(|k| !glance_mouse::akko::has_lighting(&k.kb)).unwrap_or(false);
            if view == 0 && !keys_only {
                let Some(k) = &live else { return };
                let brush = app.settings.as_ref().map(|s| s.kbd_brush).unwrap_or(0);
                let fill = k.light.map(|l| l.color).unwrap_or(0xF1F3F6);
                app.cfg.keyboard_mut(&k.kb.key, fill).colors[slot as usize] = brush;
                app.cfg.save();
            } else {
                stop_kbd_capture(app);
                if let Some(s) = app.settings.as_mut() { s.kbd_slot = if s.kbd_slot == Some(slot) { None } else { Some(slot) }; }
            }
        }
        Cmd::KbdBrush(c) => { if let Some(s) = app.settings.as_mut() { s.kbd_brush = c; } }
        Cmd::KbdFill => {
            let Some(k) = &live else { return };
            let brush = app.settings.as_ref().map(|s| s.kbd_brush).unwrap_or(0);
            let slots: Vec<u8> = glance_mouse::akko::layout(&k.kb).map(|l| l.iter().map(|kp| kp.slot).collect()).unwrap_or_default();
            let c = app.cfg.keyboard_mut(&k.kb.key, brush);
            for s in slots { c.colors[s as usize] = brush; }
            app.cfg.save();
        }
        Cmd::KbdSendPicture(_) => {
            let Some(k) = &live else { return };
            let fill = k.light.map(|l| l.color).unwrap_or(0xF1F3F6);
            let colors = app.cfg.keyboard_mut(&k.kb.key, fill).colors.clone();
            app.cfg.save();
            app.mice.send_picture(&k.kb, colors);
        }
        Cmd::KbdLoadKeys(_) => { if let Some(k) = &live { app.mice.load_keys(&k.kb); } }
        Cmd::KbdSaveKeys(_) => {
            let Some(k) = &live else { return };
            // Marks stay until the worker confirms each layer.
            let base = k.pending.iter().any(|(f, _)| !*f).then(|| k.base.clone()).flatten();
            let fnl = k.pending.iter().any(|(f, _)| *f).then(|| k.fnl.clone()).flatten();
            app.mice.save_keys(&k.kb, base, fnl);
        }
        Cmd::KbdRecord => {
            let on = !app.settings.as_ref().map(|s| s.kbd_capture).unwrap_or(false);
            if on {
                unsafe { let _ = UnregisterHotKey(Some(app.main), 1); let _ = UnregisterHotKey(Some(app.main), 2); }
                crate::keyhook::uninstall();
            } else {
                app.register_hotkeys();
            }
            if let Some(s) = app.settings.as_mut() { s.kbd_capture = on; unsafe { let _ = SetFocus(Some(s.surface.hwnd)); } }
        }
        Cmd::KbdDefault(_) => {
            let Some(k) = &live else { return };
            let (fnl, slot) = match app.settings.as_ref() { Some(s) => (s.kbd_fn, s.kbd_slot), None => return };
            let Some(slot) = slot else { return };
            let orig = if fnl { k.orig_fn.as_ref() } else { k.orig_base.as_ref() };
            if let Some(o) = orig { kbd_assign(app, o[slot as usize]); }
        }
        Cmd::KbdSet(_, code) => kbd_assign(app, code),
        _ => {}
    }
    win::invalidate(hwnd);
}

/// `--preview`: a keyboard tab (sample 3098B), colours (`view` 0) or keys (1) with a chosen key.
pub fn preview_keyboard(c: &mut Canvas, view: u8) -> f32 {
    let mut hits = Vec::new();
    let mut cmds = Vec::new();
    let mut x = Ctx { c, hits: &mut hits, cmds: &mut cmds, hover: Id::None };
    let (kb, light) = glance_mouse::akko::demo();
    let mut k = crate::mouse::KbdLive::new(kb, Ok(light));
    let mut base: Vec<glance_mouse::akko::KeyCode> = (0..128u8).map(|i| [0, 0, 0x04 + i % 26, 0]).collect();
    // view 2: the Leobog Hi75C (keys only) with its factory key map.
    if view == 2 { let (kb, b) = glance_mouse::akko::demo_leobog(); k = crate::mouse::KbdLive::new(kb, Err(String::new())); base = b; }
    k.base = Some(base.clone());
    k.fnl = Some(vec![[0; 4]; 128]);
    let colors: Vec<u32> = (0..128).map(|i| STAGE_COLORS[(i / 6) % STAGE_COLORS.len()]).collect();
    let kc = crate::config::KbdCfg { key: k.kb.key.clone(), colors };
    let pending = [(false, if view == 2 { 9u8 } else { 8 })];
    let v = KbdView { view, fn_layer: false, slot: if view >= 1 { Some(if view == 2 { 9 } else { 8 }) } else { None }, brush: STAGE_COLORS[6], capture: false, pending: Some(&pending) };
    let cw = W - NAV_W - 56.0;
    paint_keyboard(&mut x, 0, &k, Some(&kc), v, 28.0, cw, 22.0, true)
}

// ---------------------------------------------------------------- controllers (BIGBIG WON)

use glance_mouse::bigbig::{self as pad, Map as PadMap};

/// Choices offered for a button: its default, any controller button except itself, off.
fn pad_choices(slot: u8) -> Vec<PadMap> {
    let mut v = vec![PadMap::Default];
    v.extend(pad::SLOTS.iter().filter(|(s, _)| *s < 23 && *s != slot).map(|(s, _)| PadMap::Button(*s)));
    v.push(PadMap::Off);
    v
}

fn pad_map_label(c: &pad::Config, slot: u8, m: PadMap) -> String {
    match m {
        PadMap::Default if slot >= 23 => match c.macros.iter().position(|x| x.enabled && x.run_key == slot && !x.steps.is_empty()) { Some(i) => format!("Macro {}", i + 1), None => "Nothing".into() },
        PadMap::Default => "Default".into(),
        PadMap::Button(t) => pad::slot_name(t),
        PadMap::Off => "Off".into(),
        PadMap::Keyboard(..) => "Key".into(),
        PadMap::Other(_) => "Custom".into(),
    }
}

/// Back buttons a macro can be put on (M1..M4), then none.
const PAD_RUN_KEYS: [u8; 5] = [23, 24, 25, 26, pad::UNBOUND];

#[allow(clippy::too_many_arguments)]
fn paint_pad(x: &mut Ctx, pi: usize, p: &crate::mouse::PadLive, on: bool, field: Option<Field>, cx: f32, cw: f32, mut y: f32, field_rect: &mut Option<R>, app_running: bool) -> f32 {
    let key = p.pad.key.clone();
    let link = if p.pad.cable { "Cable" } else { "2.4 GHz receiver" };
    let (line, warn) = match (&p.busy, &p.error) {
        (Some(b), _) => (format!("{link} · {b}"), false),
        (None, Some(e)) => (format!("{link} · {}", crate::config::short(e, 70)), true),
        _ => (format!("{link} · settings stored in the controller"), false),
    };
    x.c.text(&line, R::new(cx, y, cw, 22.0), Font::Small, if warn { ORANGE } else if p.busy.is_some() { MINT } else { MUTED }, Align::Left);
    y += 30.0;
    x.label(cx, y, cw - 60.0, "Glance sets this controller", if on { "Button map, turbo and macros" } else { "Off: BIGBIG WON Assistants sets it" });
    x.toggle(cx + cw - 40.0, y + ROW / 2.0, on, Cmd::DevControl(key.clone()), "");
    y += ROW + 4.0;
    if !on { return y; }
    let Some(now) = &p.now else {
        x.label(cx, y, cw - 140.0, "Settings not read yet", "The controller must be switched on");
        x.button(R::new(cx + cw - 120.0, y + 9.0, 120.0, 30.0), "Read", Cmd::PadRead(key), false, "");
        return y + ROW;
    };
    if !now.editable() {
        x.label(cx, y, cw, "This controller's settings layout is not supported yet", &format!("{} bytes", now.profile.len()));
        return y + ROW;
    }
    let c = p.edit.as_ref().unwrap_or(now);
    if app_running {
        x.c.text("BIGBIG WON Assistants is open: quit it before saving here (it writes its own copy back).", R::new(cx, y, cw, 22.0), Font::Small, ORANGE, Align::Left);
        y += 28.0;
    }
    let row = |x: &mut Ctx, slot: u8, rx: f32, y: f32, w: f32, turbo: bool| {
        let m = c.map(slot);
        let choices = pad_choices(slot);
        let i = choices.iter().position(|v| *v == m);
        let changed = p.edit.is_some() && now.map(slot) != m;
        x.c.text(&pad::slot_name(slot), R::new(rx, y, 56.0, ROW), Font::Label, if changed { MINT } else { TEXT }, Align::Left);
        if turbo {
            let t = c.turbo() & (1 << slot) != 0;
            x.check(rx + 56.0, y + ROW / 2.0, t, Cmd::PadTurbo(key.clone(), slot), "Turbo: repeats while held");
            if t { x.c.text("T", R::new(rx + 78.0, y, 14.0, ROW), Font::Small, MINT, Align::Left); }
        }
        stepper(x, rx + w, y, &pad_map_label(c, slot, m), Cmd::PadMap(key.clone(), slot, -1), Cmd::PadMap(key.clone(), slot, 1), i.map(|i| i > 0).unwrap_or(true), i.map(|i| i + 1 < choices.len()).unwrap_or(true));
    };
    // Back buttons first: what they send, or the macro they play.
    x.heading(cx, y, "Back buttons");
    y += 34.0;
    let half = (cw - 24.0) / 2.0;
    for (n, slot) in [23u8, 24, 25, 26].into_iter().enumerate() {
        let (rx, ry) = (cx + (n % 2) as f32 * (half + 24.0), y + (n / 2) as f32 * ROW);
        row(x, slot, rx, ry, half, false);
    }
    y += 2.0 * ROW + 6.0;
    x.divider(cx, y, cw); y += 10.0;
    x.heading(cx, y, "Buttons");
    x.c.text("Tick = turbo", R::new(cx + cw - 200.0, y, 200.0, 30.0), Font::Small, MUTED, Align::Right);
    y += 34.0;
    let main: Vec<u8> = pad::SLOTS.iter().map(|s| s.0).filter(|s| *s < 23).collect();
    for (n, slot) in main.iter().enumerate() {
        let (rx, ry) = (cx + (n % 2) as f32 * (half + 24.0), y + (n / 2) as f32 * ROW);
        row(x, *slot, rx, ry, half, true);
    }
    y += ((main.len() + 1) / 2) as f32 * ROW + 4.0;
    x.label(cx, y, 200.0, "Turbo speed", "presses per second");
    let sp = c.turbo_speed();
    let items: Vec<(String, Cmd, bool)> = [(0u8, "5"), (1, "10"), (2, "20")].iter().map(|(v, t)| (t.to_string(), Cmd::PadTurboSpeed(key.clone(), *v), sp == *v)).collect();
    segments(x, cx + cw, y, &items);
    y += ROW + 4.0;
    x.divider(cx, y, cw); y += 10.0;
    x.heading(cx, y, "Macros");
    y += 34.0;
    for (mi, m) in c.macros.iter().enumerate() {
        let card = R::new(cx, y, cw, 64.0);
        x.c.fill(card, 9.0, CARD);
        let changed = p.edit.is_some() && now.macros.get(mi) != Some(m);
        x.c.text(&format!("Macro {}", mi + 1), R::new(cx + 12.0, y + 6.0, 90.0, 24.0), Font::Label, if changed { MINT } else { TEXT }, Align::Left);
        let text = pad::steps_text(&m.steps);
        let tr = R::new(cx + 12.0, y + 32.0, cw - 24.0, 26.0);
        if field == Some(Field::PadMacro(pi, mi)) {
            x.c.fill(tr, 6.0, 0x0E0F14);
            x.c.stroke(tr, 6.0, MINT, 1.0);
            *field_rect = Some(R::new(tr.x + 6.0, tr.y + 2.0, tr.w - 12.0, tr.h - 4.0));
        } else {
            let shown = match &text { Some(t) if !t.is_empty() => t.clone(), Some(_) => "Empty: click to type steps, e.g. A 100, 50, B 100".into(), None => "Recorded with stick moves (kept as it is)".into() };
            if text.is_some() {
                let id = x.id(Cmd::PadMacroEdit(key.clone(), mi));
                if x.hot(id) { x.c.fill(tr, 6.0, CARD_HOVER); }
                x.hits.push(Hit { id, r: tr, tip: "Steps: button(s) and ms, a bare number is a pause. Enter to keep".into(), focusable: true });
            }
            x.c.text(&crate::config::short(&shown, 80), R::new(tr.x + 6.0, tr.y, tr.w - 12.0, tr.h), Font::Small, if m.steps.is_empty() { MUTED } else { TEXT }, Align::Left);
        }
        // Back button it plays on, and on / off.
        let ki = PAD_RUN_KEYS.iter().position(|k| *k == m.run_key);
        let kl = if m.run_key == pad::UNBOUND { "None".to_string() } else { pad::slot_name(m.run_key) };
        let sx = cx + cw - 190.0;
        x.c.text("plays on", R::new(sx - 74.0, y + 2.0, 70.0, 30.0), Font::Small, MUTED, Align::Right);
        x.icon_button(R::new(sx, y + 4.0, 26.0, 26.0), Icon::Down, Cmd::PadMacroKey(key.clone(), mi, -1), "", ki.map(|i| i > 0).unwrap_or(true));
        x.c.text(&kl, R::new(sx + 26.0, y + 2.0, 54.0, 30.0), Font::Label, TEXT, Align::Center);
        x.icon_button(R::new(sx + 80.0, y + 4.0, 26.0, 26.0), Icon::Up, Cmd::PadMacroKey(key.clone(), mi, 1), "", ki.map(|i| i + 1 < PAD_RUN_KEYS.len()).unwrap_or(true));
        x.toggle(cx + cw - 52.0, y + 17.0, m.enabled, Cmd::PadMacroOn(key.clone(), mi), "Macro on / off");
        y += 72.0;
    }
    x.c.text("A back button plays its macro when it is set to Nothing / Macro.", R::new(cx, y, cw, 20.0), Font::Small, MUTED, Align::Left);
    y += 28.0;
    let dirty = p.changed();
    let busy = p.busy.is_some();
    if dirty && !busy { x.button(R::new(cx + cw - 170.0, y, 170.0, 32.0), "Save to controller", Cmd::PadSave(key.clone()), true, ""); }
    if dirty && !busy { x.button(R::new(cx + cw - 270.0, y, 90.0, 32.0), "Undo", Cmd::PadUndo(key.clone()), false, "Back to what the controller has"); }
    if !busy { x.button(R::new(cx, y, 120.0, 32.0), "Read again", Cmd::PadRead(key.clone()), false, "Read the controller's settings again"); }
    y + 44.0
}

fn pad_live(app: &App, key: &str) -> Option<crate::mouse::PadLive> { app.mice.snapshot().pads.into_iter().find(|p| p.pad.key == key) }

fn run_pad(app: &mut App, cmd: Cmd) {
    let hwnd = match app.settings.as_ref() { Some(s) => s.surface.hwnd, None => return };
    match cmd {
        Cmd::PadMap(key, slot, dir) => app.mice.pad_edit(&key, |c| {
            let ch = pad_choices(slot);
            let i = ch.iter().position(|v| *v == c.map(slot));
            let n = match i { Some(i) => (i as i32 + dir).clamp(0, ch.len() as i32 - 1) as usize, None => 0 };
            c.set_map(slot, ch[n]);
        }),
        Cmd::PadTurbo(key, slot) => app.mice.pad_edit(&key, |c| { let t = c.turbo() ^ (1 << slot); c.set_turbo(t); }),
        Cmd::PadTurboSpeed(key, v) => app.mice.pad_edit(&key, |c| c.set_turbo_speed(v)),
        Cmd::PadMacroKey(key, mi, dir) => app.mice.pad_edit(&key, |c| {
            if let Some(m) = c.macros.get_mut(mi) {
                let i = PAD_RUN_KEYS.iter().position(|k| *k == m.run_key);
                let n = match i { Some(i) => (i as i32 + dir).clamp(0, PAD_RUN_KEYS.len() as i32 - 1) as usize, None => 0 };
                m.run_key = PAD_RUN_KEYS[n];
            }
        }),
        Cmd::PadMacroOn(key, mi) => app.mice.pad_edit(&key, |c| { if let Some(m) = c.macros.get_mut(mi) { m.enabled = !m.enabled; } }),
        Cmd::PadMacroEdit(key, mi) => {
            let st = app.mice.snapshot();
            let Some(pi) = st.pads.iter().position(|p| p.pad.key == key) else { return };
            let p = &st.pads[pi];
            let text = p.edit.as_ref().or(p.now.as_ref()).and_then(|c| c.macros.get(mi)).and_then(|m| pad::steps_text(&m.steps)).unwrap_or_default();
            if let Some(s) = app.settings.as_mut() { s.open_field(Field::PadMacro(pi, mi), pi, &text); }
        }
        Cmd::PadSave(key) => {
            let Some(p) = pad_live(app, &key) else { return };
            if let (Some(now), Some(want)) = (p.now.clone(), p.edit.clone()) { app.mice.pad_save(&key, now, want); }
        }
        Cmd::PadUndo(key) => app.mice.pad_undo(&key),
        Cmd::PadRead(key) => app.mice.pad_read(&key),
        _ => {}
    }
    win::invalidate(hwnd);
}

fn finish_pad_macro(app: &mut App, pi: usize, mi: usize, text: &str) {
    let Some(key) = app.mice.snapshot().pads.get(pi).map(|p| p.pad.key.clone()) else { return };
    match pad::parse_steps(text) {
        Ok(steps) => app.mice.pad_edit(&key, |c| {
            if let Some(m) = c.macros.get_mut(mi) {
                if m.steps != steps {
                    // A new macro gets the header the official tool writes, and is switched on.
                    if m.steps.is_empty() && !steps.is_empty() { m.p9 = 0x0C; m.enabled = true; }
                    m.steps = steps;
                }
            }
        }),
        Err(e) => set_message(app, e, true),
    }
}

/// `--preview`: the controller tab (sample Gale Hall with a macro on M1).
pub fn preview_pad(c: &mut Canvas) -> f32 {
    let mut hits = Vec::new();
    let mut cmds = Vec::new();
    let mut x = Ctx { c, hits: &mut hits, cmds: &mut cmds, hover: Id::None };
    let (pad, now) = pad::demo();
    let mut edit = now.clone();
    edit.set_map(25, PadMap::Button(0));
    let p = crate::mouse::PadLive { pad, now: Some(now), edit: Some(edit), busy: None, error: None };
    let cw = W - NAV_W - 56.0;
    let mut fr = None;
    paint_pad(&mut x, 0, &p, true, None, 28.0, cw, 22.0, &mut fr, true)
}
