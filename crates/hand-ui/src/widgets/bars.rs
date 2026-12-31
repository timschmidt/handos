//! The title bar with its status area, and the command bar.

use super::controls::Button;
use crate::font::{UI, UI_BOLD};
use crate::geom::Rect;
use crate::image::{Image, icons};
use crate::string::Str;
use crate::tokens::{layout, screen, touch};
use crate::touch::Dir;
use crate::ui::{BAR_TOP, Movement, Request, Ui};
use crate::{Canvas, Gesture, Ink};

/// What the status area shows.
#[derive(Clone, Copy, Debug, Default)]
pub struct Status {
    /// The time, ready to draw.
    pub clock: Str<8>,
    pub percent: u8,
    pub charging: bool,
    /// What is switched on, from the clock outwards.
    pub icons: [Option<&'static Image>; 8],
    /// A keyboard modifier that is on, as a word or sign.
    pub sign: Option<&'static str>,
    /// The page was opened from another one: its title has the arrow back,
    /// whichever page it is.
    pub came_from: bool,
    /// How much moves, also in what lies over the screen.
    pub movement: Movement,
    /// Text is large where there is room for it.
    pub large: bool,
}

/// The battery, 18 × 10 pixels.
pub fn draw_battery(c: &mut Canvas<'_>, x: i32, y: i32, percent: u8, charging: bool, ink: Ink) {
    c.frame(Rect::new(x, y, 16, 10), 1, ink);
    c.fill(Rect::new(x + 16, y + 3, 2, 4), ink);
    let level = 1 + (11 * i32::from(percent.min(100)) + 50) / 100;
    c.fill(Rect::new(x + 2, y + 2, level, 6), ink);
    if charging {
        // First column and length of each row.
        const BOLT: [(i32, i32); 8] = [(8, 1), (7, 1), (6, 1), (5, 6), (9, 1), (8, 1), (7, 1), (6, 1)];
        // A halo first, so that the bolt is seen on a full battery too.
        for (halo, ink) in [(1, ink.flip()), (0, ink)] {
            for (i, (bx, n)) in BOLT.iter().enumerate() {
                let left = (bx - halo).max(1);
                let right = (bx + n + halo).min(15);
                c.fill(Rect::new(x + left, y + 1 + i as i32, right - left, 1), ink);
            }
        }
    }
}

/// Signal strength: a status icon with `n` of four bars.
#[must_use]
pub fn signal_bars(n: u8) -> &'static Image {
    match n {
        0 => &icons::BARS_0,
        1 => &icons::BARS_1,
        2 => &icons::BARS_2,
        3 => &icons::BARS_3,
        _ => &icons::BARS_4,
    }
}

/// Draws the status from right to left, ending at `right`: battery, clock,
/// then what is switched on. Returns its left edge.
pub fn draw_status(c: &mut Canvas<'_>, right: i32, y: i32, s: &Status, ink: Ink) -> i32 {
    let mut x = right - 18;
    draw_battery(c, x, y, s.percent, s.charging, ink);
    x -= 5 + UI_BOLD.width(&s.clock);
    c.quiet_text(x, y, &s.clock, &UI_BOLD, ink);
    for im in s.icons.iter().flatten() {
        x -= 15;
        c.image(x, y - 1, im, ink);
    }
    if let Some(sign) = s.sign {
        x -= super::controls::keycap_width(sign) + 4;
        super::draw_keycap(c, x, y - 2, sign, ink);
    }
    x
}

impl<'a> Ui<'a> {
    /// The title bar of an app's first screen: a tap on the tab opens the
    /// menu, a hold the app switcher; the status opens the quick panel. If it
    /// was opened from another app, it has the arrow back too.
    pub fn title(&mut self, name: &str) {
        self.title_bar(name, false);
    }

    /// The title bar of a detail view, with an arrow that goes back.
    pub fn title_back(&mut self, name: &str) {
        self.title_bar(name, true);
    }

    fn title_bar(&mut self, name: &str, back: bool) {
        let back = back || self.status.came_from;
        let h = layout::TITLE_BAR;
        let bar = Rect::new(0, 0, screen::WIDTH, h);
        self.c.fill(bar, Ink::White);
        let status = Status { sign: self.sign.or(self.status.sign), ..*self.status };
        let left = draw_status(&mut self.c, screen::WIDTH - 4, 5, &status, Ink::Black);
        let start = if back { 16 } else { 8 };
        let mark = self.mark.map_or(0, |m| m.w + 4);
        let extra = start + 8 + mark + if back { 4 } else { 0 };
        let room = left - 6 - extra;
        let (head, cut) = UI_BOLD.fit(name, room);
        let w = UI_BOLD.width(head) + if cut { UI_BOLD.advance('…') } else { 0 } + extra;
        // Rounded at the top right only.
        self.c.round(Rect::new(0, 0, w, h), layout::RADIUS_TAB, Ink::Black);
        self.c.fill(Rect::new(0, 0, 6, h), Ink::Black);
        self.c.fill(Rect::new(0, h - 6, w, 6), Ink::Black);
        self.c.fill(Rect::new(0, h - layout::RULE, screen::WIDTH, layout::RULE), Ink::Black);
        if back {
            self.c.image(5, 4, &icons::TAB_BACK, Ink::White);
        }
        if let Some(m) = self.mark {
            self.c.image(start - 2, (h - m.h) / 2, m, Ink::White);
        }
        self.c.text_fit(start + mark, 5, room, name, &UI_BOLD, Ink::White);

        let reach = h + touch::SLOP;
        if let Some(Gesture::Drop { swipe: Some(Dir::Down), .. }) = self.gesture(bar) {
            self.take();
            self.request(Request::QuickPanel);
        }
        let arrow = Rect::new(0, 0, if back { touch::TARGET_MIN } else { 0 }, reach);
        let arrow = self.touched(arrow);
        if arrow.clicked {
            self.request(Request::Back);
        }
        let tab = self.touched(Rect::new(0, 0, w.max(touch::TARGET_MIN), reach));
        if tab.clicked {
            self.request(Request::Menu);
        } else if tab.held || arrow.held {
            self.request(Request::Switcher);
        }
        if self.touched(Rect::new(w, 0, screen::WIDTH - w, reach)).clicked {
            self.request(Request::QuickPanel);
        }
    }

    /// The command bar. Add at most three actions at the left; a view or
    /// category choice goes to the right.
    pub fn bar(&mut self) -> Bar<'_, 'a> {
        self.c.fill(Rect::new(0, BAR_TOP, screen::WIDTH, layout::COMMAND_BAR), Ink::White);
        self.c.hline(0, BAR_TOP, screen::WIDTH);
        Bar { ui: self, left: 6, right: screen::WIDTH - 6 }
    }
}

/// The command bar being filled. Each call places the next item inwards from
/// its side and returns true when it is used.
pub struct Bar<'u, 'a> {
    ui: &'u mut Ui<'a>,
    left: i32,
    right: i32,
}

impl Bar<'_, '_> {
    /// The next action from the left.
    pub fn left<'b>(&mut self, b: impl Into<Button<'b>>) -> bool {
        let b = b.into();
        let w = b.bar_width();
        let r = Rect::new(self.left, BAR_TOP + 5, w, 26);
        self.left += w + 5;
        self.ui.button(r, b)
    }

    /// The next action from the right.
    pub fn right<'b>(&mut self, b: impl Into<Button<'b>>) -> bool {
        let b = b.into();
        let w = b.bar_width();
        let r = Rect::new(self.right - w, BAR_TOP + 5, w, 26);
        self.right -= w + 5;
        self.ui.button(r, b)
    }

    /// The next choice from the right: its present value with a triangle.
    pub fn pop(&mut self, value: &str) -> bool {
        let w = UI.width(value) + 14;
        self.right -= w;
        let used = self.ui.bar_popup(self.right, BAR_TOP + 14, value);
        self.right -= 5;
        used
    }
}
