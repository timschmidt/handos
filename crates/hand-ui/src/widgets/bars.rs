//! The title bar with its status area, and the command bar.

use super::controls::Button;
use super::controls::Size;
use crate::font::{Font, HEAD, UI_BOLD};
use crate::geom::Rect;
use crate::image::{Image, icons};
use crate::string::Str;
use crate::surface::Told;
use crate::tokens::{layout, screen, touch};
use crate::touch::Dir;
use crate::ui::{BAR_TOP, Maker, Movement, Request, Ui};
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

/// The face of the clock.
fn clock_face(s: &Status) -> &'static Font {
    if s.large { &HEAD } else { &UI_BOLD }
}

/// How wide [`draw_status`] is.
fn status_width(s: &Status) -> i32 {
    let sign = s.sign.map_or(0, |k| super::controls::keycap_width(k, s.large) + 4);
    18 + 5 + clock_face(s).width(&s.clock) + 15 * s.icons.iter().flatten().count() as i32 + sign
}

/// Draws the status from right to left, ending at `right`: battery, clock,
/// then what is switched on. `y` is the top of normal capitals. Returns its
/// left edge.
pub fn draw_status(c: &mut Canvas<'_>, right: i32, y: i32, s: &Status, ink: Ink) -> i32 {
    let mut x = right - 18;
    draw_battery(c, x, y, s.percent, s.charging, ink);
    let face = clock_face(s);
    x -= 5 + face.width(&s.clock);
    c.quiet_text(x, y - (face.cap - UI_BOLD.cap) / 2, &s.clock, face, ink);
    for im in s.icons.iter().flatten() {
        x -= 15;
        c.image(x, y - 1, im, ink);
    }
    if let Some(sign) = s.sign {
        x -= super::controls::keycap_width(sign, s.large) + 4;
        super::controls::keycap_in(c, x, y - 2, sign, s.large, ink);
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
        let mut status = Status { sign: self.sign.or(self.status.sign), ..*self.status };
        let start = if back { 16 } else { 8 };
        // One of somebody else is told from the others by its colour, not only
        // by a small picture.
        let (mark, ink) = match self.maker {
            Maker::HandOs => (None, Ink::White),
            Maker::Owner => (Some(&icons::OWN), Ink::White),
            Maker::Other(_) => (Some(&icons::PERSON), Ink::Black),
        };
        let before = mark.map_or(0, |m| m.w + 4);
        let extra = start + 8 + before + if back { 4 } else { 0 };
        let room = |s: &Status| screen::WIDTH - 4 - status_width(s) - 6 - extra;
        // The clock is large only where that takes nothing from the name.
        let whole = |s: &Status| [&HEAD, &UI_BOLD].map(|f| f.width(name) <= room(s));
        let small = Status { large: false, ..status };
        if whole(&status) != whole(&small) {
            status = small;
        }
        let room = room(&status);
        draw_status(&mut self.c, screen::WIDTH - 4, 5, &status, Ink::Black);
        let face = self.c.face_for(&UI_BOLD, name, room);
        let (head, cut) = face.fit(name, room);
        let w = face.width(head) + if cut { face.advance('…') } else { 0 } + extra;
        // Rounded at the top right only.
        self.c.round(Rect::new(0, 0, w, h), layout::RADIUS_TAB, Ink::Black);
        self.c.fill(Rect::new(0, 0, 6, h), Ink::Black);
        self.c.fill(Rect::new(0, h - 6, w, 6), Ink::Black);
        self.c.fill(Rect::new(0, h - layout::RULE, screen::WIDTH, layout::RULE), Ink::Black);
        if let Maker::Other(said) = self.maker {
            let inner = Rect::new(2, 2, w - 4, h - 4);
            self.c.round(inner, layout::RADIUS_TAB - 2, Ink::White);
            self.c.fill(Rect::new(2, 2, 6, h - 4), Ink::White);
            self.c.fill(Rect::new(2, h - 8, w - 4, 6), Ink::White);
            self.c.tell(inner, |at| Told::Text { at, text: said, goes_on: false });
        }
        if back {
            self.c.image(5, 4, &icons::TAB_BACK, ink);
        }
        if let Some(m) = mark {
            self.c.image(start - 2, (h - m.h) / 2, m, ink);
        }
        self.c.label(start + before, 5, room, name, &UI_BOLD, ink);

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

    /// The line of HandOS itself, in place of the title bar: filled from edge to
    /// edge, with the hand. It stands above whatever HandOS asks, so that the
    /// owner can tell it from a page of an app, which has no part in this line.
    pub fn system_line(&mut self, with_status: bool) {
        let w = self.screen().w;
        self.c.fill(Rect::new(0, 0, w, layout::TITLE_BAR), Ink::Black);
        self.c.image(6, 3, &icons::HAND_16, Ink::White);
        self.c.label(27, 5, 80, "HandOS", &UI_BOLD, Ink::White);
        if with_status {
            let status = Status { sign: self.sign.or(self.status.sign), ..*self.status };
            draw_status(&mut self.c, w - 4, 5, &status, Ink::White);
        }
    }

    /// The command bar. Add at most three actions at the left; a view or
    /// category choice goes to the right.
    pub fn bar(&mut self) -> Bar<'_, 'a> {
        self.c.fill(Rect::new(0, BAR_TOP, screen::WIDTH, layout::COMMAND_BAR), Ink::White);
        self.c.hline(0, BAR_TOP, screen::WIDTH);
        self.st.bar.begin();
        Bar { ui: self, left: 6, right: screen::WIDTH - 6 }
    }
}

impl Ui<'_> {
    /// A number at the right end of a command bar that has only actions at its
    /// left. Comes after them.
    pub fn bar_number(&mut self, n: &str) {
        let (normal, large) = (UI_BOLD.width(n) + 2, self.c.face(&UI_BOLD).width(n) + 2);
        let size = self.st.bar.next(normal, self.c.is_large().then_some(large));
        let wide = if size == Size::Large { large } else { normal };
        self.c.label_right(screen::WIDTH - 8, BAR_TOP + 13, wide, n, &UI_BOLD, Ink::Black);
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
    /// The button in its size, and its width.
    fn size<'b>(&mut self, b: Button<'b>) -> (Button<'b>, i32) {
        let wide = |size| b.sized(size).bar_width();
        let size = self.next(wide);
        (b.sized(size), wide(size))
    }

    fn next(&mut self, wide: impl Fn(Size) -> i32) -> Size {
        self.ui.st.bar.next(wide(Size::Normal), self.ui.c.is_large().then(|| wide(Size::Large)))
    }

    /// The next action from the left.
    pub fn left<'b>(&mut self, b: impl Into<Button<'b>>) -> bool {
        let (b, w) = self.size(b.into());
        let r = Rect::new(self.left, BAR_TOP + 5, w, 26);
        self.left += w + 5;
        self.ui.button(r, b)
    }

    /// The next action from the right.
    pub fn right<'b>(&mut self, b: impl Into<Button<'b>>) -> bool {
        let (b, w) = self.size(b.into());
        let r = Rect::new(self.right - w, BAR_TOP + 5, w, 26);
        self.right -= w + 5;
        self.ui.button(r, b)
    }

    /// The next choice from the right: its present value with a triangle.
    pub fn pop(&mut self, value: &str) -> bool {
        let wide = |f: &Font| f.width(value) + 14;
        let face = self.next(|size| wide(size.face())).face();
        self.right -= wide(face);
        let used = self.ui.bar_popup(self.right, BAR_TOP + 14, value, face);
        self.right -= 5;
        used
    }
}
