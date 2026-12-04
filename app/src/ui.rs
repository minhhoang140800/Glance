//! A drawn surface: one popup window + Direct2D canvas + clickable regions ("hits").
use crate::gfx::{Canvas, R};
use crate::win;
use windows::Win32::Foundation::HWND;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Id {
    #[default]
    None,
    Drag,
    Pin,
    Collapse,
    Gear,
    Expand,
    Metric(u8),
    Device(u8),
    Action(u8),
    Close,
    Body,
    /// Settings controls, numbered by the settings page.
    S(u32),
}

#[derive(Clone, Debug)]
pub struct Hit { pub id: Id, pub r: R, pub tip: String, pub focusable: bool }

pub struct Surface {
    pub hwnd: HWND,
    pub canvas: Option<Canvas>,
    pub hits: Vec<Hit>,
    pub hover: Id,
    pub pressed: Id,
    pub focus: Option<usize>,
    pub tracking: bool,
    /// Drag in progress: cursor and window origin at the start (physical px).
    pub drag: Option<((i32, i32), (i32, i32))>,
    pub moved: bool,
    /// Size in DIPs used for the last layout.
    pub size: (f32, f32),
}

impl Surface {
    pub fn new(hwnd: HWND) -> Surface {
        Surface { hwnd, canvas: None, hits: Vec::new(), hover: Id::None, pressed: Id::None, focus: None, tracking: false, drag: None, moved: false, size: (0.0, 0.0) }
    }

    pub fn scale(&self) -> f32 { win::dpi_of(self.hwnd) / 96.0 }

    /// Window-pixel point to the hit under it.
    pub fn hit_at(&self, x: i32, y: i32) -> Option<&Hit> {
        let s = self.scale();
        let (dx, dy) = (x as f32 / s, y as f32 / s);
        self.hits.iter().rev().find(|h| h.r.contains(dx, dy))
    }

    pub fn id_at(&self, x: i32, y: i32) -> Id { self.hit_at(x, y).map(|h| h.id).unwrap_or(Id::None) }

    pub fn hit(&self, id: Id) -> Option<&Hit> { self.hits.iter().find(|h| h.id == id) }

    pub fn focused(&self) -> Id { self.focus.and_then(|i| self.hits.get(i)).map(|h| h.id).unwrap_or(Id::None) }

    /// Tab / Shift+Tab through focusable hits.
    pub fn move_focus(&mut self, back: bool) {
        let order: Vec<usize> = self.hits.iter().enumerate().filter(|(_, h)| h.focusable).map(|(i, _)| i).collect();
        if order.is_empty() { self.focus = None; return; }
        let pos = self.focus.and_then(|f| order.iter().position(|&i| i == f));
        let next = match (pos, back) {
            (None, false) => 0,
            (None, true) => order.len() - 1,
            (Some(p), false) => (p + 1) % order.len(),
            (Some(p), true) => (p + order.len() - 1) % order.len(),
        };
        self.focus = Some(order[next]);
    }

    /// Re-finds the focused control after a re-layout (hits are rebuilt every paint).
    pub fn keep_focus(&mut self, id: Id) {
        self.focus = if id == Id::None { None } else { self.hits.iter().position(|h| h.id == id) };
    }

    /// Screen rect (physical px) of a hit.
    pub fn screen_rect(&self, id: Id) -> Option<(i32, i32, i32, i32)> {
        let h = self.hit(id)?;
        let s = self.scale();
        let wr = win::window_rect(self.hwnd);
        Some((wr.left + (h.r.x * s) as i32, wr.top + (h.r.y * s) as i32, (h.r.w * s) as i32, (h.r.h * s) as i32))
    }

    pub fn ensure_canvas(&mut self) -> bool {
        if self.canvas.is_none() { self.canvas = Canvas::new(self.hwnd); }
        self.canvas.is_some()
    }

    pub fn resize_canvas(&mut self) { if let Some(c) = self.canvas.as_mut() { c.resize(); } }
}
