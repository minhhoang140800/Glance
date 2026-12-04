#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    pub fn offset(self, x: i32, y: i32) -> Self {
        Self::new(self.x + x, self.y + y)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn from_drag(a: Point, b: Point) -> Self {
        Self::new(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y))
    }

    pub fn at(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self::new(x, y, x + width, y + height)
    }

    pub fn width(self) -> i32 {
        self.right - self.left
    }
    pub fn height(self) -> i32 {
        self.bottom - self.top
    }
    pub fn empty(self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    pub fn contains(self, p: Point) -> bool {
        self.left <= p.x && p.x < self.right && self.top <= p.y && p.y < self.bottom
    }

    pub fn clamp(self, p: Point) -> Point {
        Point::new(
            p.x.clamp(self.left, self.right),
            p.y.clamp(self.top, self.bottom),
        )
    }

    pub fn intersection(self, other: Self) -> Self {
        Self::new(
            self.left.max(other.left),
            self.top.max(other.top),
            self.right.min(other.right),
            self.bottom.min(other.bottom),
        )
    }

    pub fn fit(self, screen: Self) -> Self {
        let width = self.width().min(screen.width());
        let height = self.height().min(screen.height());
        Self::at(
            self.left.clamp(screen.left, screen.right - width),
            self.top.clamp(screen.top, screen.bottom - height),
            width,
            height,
        )
    }

    pub fn offset(self, x: i32, y: i32) -> Self {
        Self::new(self.left + x, self.top + y, self.right + x, self.bottom + y)
    }
}

#[derive(Clone, Copy)]
pub struct Handle {
    pub x: i32,
    pub y: i32,
}

impl Handle {
    pub fn resize(self, old: Rect, p: Point) -> Rect {
        let mut a = Point::new(old.left, old.top);
        let mut b = Point::new(old.right, old.bottom);
        match self.x {
            -1 if p.x != b.x => a.x = p.x,
            1 if p.x != a.x => b.x = p.x,
            _ => {}
        }
        match self.y {
            -1 if p.y != b.y => a.y = p.y,
            1 if p.y != a.y => b.y = p.y,
            _ => {}
        }
        Rect::from_drag(a, b)
    }
}

pub fn handles(r: Rect, size: i32, screen: Rect) -> impl Iterator<Item = (Handle, Rect)> {
    let xs = [r.left, r.left + r.width() / 2, r.right];
    let ys = [r.top, r.top + r.height() / 2, r.bottom];
    [
        (-1, -1),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
    ]
    .into_iter()
    .map(move |(x, y)| {
        let p = Point::new(xs[(x + 1) as usize], ys[(y + 1) as usize]);
        (
            Handle { x, y },
            Rect::at(p.x - size / 2, p.y - size / 2, size, size).fit(screen),
        )
    })
}

pub const TOOL_COUNT: i32 = 8;
pub const ACTION_COUNT: i32 = 3;
pub const COLORS: [u32; 7] = [
    0xE5484D, 0xF5A524, 0xF7D154, 0x46A758, 0x3E8EED, 0xFFFFFF, 0x111111,
];

pub struct Layout {
    pub tools: Rect,
    pub actions: Rect,
    pub palette: Rect,
    pub label: Rect,
    pub button: i32,
    pub padding: i32,
}

impl Layout {
    pub fn new(r: Rect, screen: Rect, dpi: f32) -> Self {
        let px = |n: f32| (n * dpi).round().max(1.0) as i32;
        let padding = px(3.0).min(screen.height() / 32).min(screen.width() / 16);
        let gap = px(10.0);
        let button = px(24.0) // 30% smaller than the first design (34)
            .min((screen.height() - 4 * padding) / (TOOL_COUNT + 1))
            .min((screen.width() - 4 * padding) / 4)
            .max(1);
        let width = button + 2 * padding;
        let height = button * TOOL_COUNT + 2 * padding;
        let (tool_x, tool_y) = if r.right + gap + width <= screen.right {
            (r.right + gap, r.top)
        } else if r.left - gap - width >= screen.left {
            (r.left - gap - width, r.top)
        } else {
            (r.right - width - gap, r.top + gap)
        };
        let mut tools = Rect::at(tool_x, tool_y, width, height).fit(screen);
        let action_width = button * ACTION_COUNT + 2 * padding;
        let action_y = if r.bottom + gap + width <= screen.bottom {
            r.bottom + gap
        } else if r.top - gap - width >= screen.top {
            r.top - gap - width
        } else {
            r.bottom - gap - width
        };
        let actions = Rect::at(r.right - action_width, action_y, action_width, width).fit(screen);
        if !actions.intersection(tools).empty() {
            // Preserve the action bar's right alignment. Move the tool bar by
            // the smallest amount that keeps every action and tool reachable.
            tools = [
                Rect::at(actions.left - width, tools.top, width, height),
                Rect::at(actions.right, tools.top, width, height),
                Rect::at(tools.left, actions.top - height, width, height),
                Rect::at(tools.left, actions.bottom, width, height),
            ]
            .into_iter()
            .filter(|candidate| candidate.intersection(screen) == *candidate)
            .min_by_key(|candidate| {
                (candidate.left - tools.left).abs() + (candidate.top - tools.top).abs()
            })
            .unwrap_or(tools);
        }

        let palette_width = button * 4 + 2 * padding;
        let palette_x = if tools.left - palette_width - gap >= screen.left {
            tools.left - palette_width - gap
        } else {
            tools.right + gap
        };
        let palette = Rect::at(
            palette_x,
            tools.top + 6 * button,
            palette_width,
            button * 2 + 2 * padding,
        )
        .fit(screen);
        let label_width = px(134.0);
        let label_height = px(24.0);
        let label_y = if r.top >= screen.top + label_height + gap {
            r.top - label_height - gap
        } else {
            r.top + gap
        };
        let label = Rect::at(
            r.left + (r.width() - label_width) / 2,
            label_y,
            label_width,
            label_height,
        )
        .fit(screen);
        Self {
            tools,
            actions,
            palette,
            label,
            button,
            padding,
        }
    }

    pub fn tool(&self, index: i32) -> Rect {
        Rect::at(
            self.tools.left + self.padding,
            self.tools.top + self.padding + index * self.button,
            self.button,
            self.button,
        )
        .intersection(self.tools)
    }

    pub fn action(&self, index: i32) -> Rect {
        Rect::at(
            self.actions.left + self.padding + index * self.button,
            self.actions.top + self.padding,
            self.button,
            self.button,
        )
        .intersection(self.actions)
    }

    pub fn swatch(&self, index: i32) -> Rect {
        Rect::at(
            self.palette.left + self.padding + (index % 4) * self.button,
            self.palette.top + self.padding + (index / 4) * self.button,
            self.button,
            self.button,
        )
        .intersection(self.palette)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backwards_drag_normalizes_both_axes() {
        let expected = Rect::new(7, 11, 30, 40);
        assert_eq!(
            Rect::from_drag(Point::new(30, 40), Point::new(7, 11)),
            expected
        );
        assert_eq!(
            Rect::from_drag(Point::new(7, 40), Point::new(30, 11)),
            expected
        );
    }

    #[test]
    fn toolbar_follows_right_left_inside_priority() {
        let screen = Rect::at(0, 0, 900, 600);
        let region = Rect::new(110, 100, 500, 400);
        let layout = Layout::new(region, screen, 1.0);
        assert!(layout.tools.left > region.right);
        assert!(layout.actions.top > region.bottom);
        assert_eq!(layout.actions.right, region.right);

        let region = Rect::new(110, 320, 895, 596);
        let layout = Layout::new(region, screen, 1.0);
        assert!(layout.tools.right < region.left);
        assert!(layout.actions.bottom < region.top);

        let layout = Layout::new(screen, screen, 1.5);
        assert_eq!(layout.actions.right, screen.right);
        assert!(layout.tools.left > screen.left + screen.width() / 2);
        assert!(layout.actions.top > screen.top + screen.height() / 2);
        assert!(layout.actions.intersection(layout.tools).empty());
        for rect in [layout.tools, layout.actions, layout.palette, layout.label] {
            assert_eq!(rect.intersection(screen), rect);
        }

        let compact = Rect::at(0, 0, 180, 300);
        let layout = Layout::new(compact, compact, 2.0);
        assert_eq!(layout.actions.right, compact.right);
        assert!(layout.actions.intersection(layout.tools).empty());
        assert_eq!(layout.swatch(6).width(), layout.button);
    }
}
