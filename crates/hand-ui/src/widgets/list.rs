//! Rows, and lists that scroll.

use super::controls::{draw_check, draw_switch, share};
use crate::font::{SMALL, UI, UI_BOLD};
use crate::geom::Rect;
use crate::image::{Image, icons};
use crate::keys::{Key, Mode, Press};
use crate::tokens::{layout, motion};
use crate::touch::{Dir, Gesture};
use crate::ui::{Request, Response, Ui};
use crate::{Canvas, Ink};

/// One row's content. Text that does not fit ends in "…".
#[derive(Clone, Copy, Debug, Default)]
pub struct Row<'r> {
    text: &'r str,
    sub: &'r str,
    value: &'r str,
    corner: &'r str,
    icon: Option<&'static Image>,
    mark: Option<&'static Image>,
    bold: bool,
    chevron: bool,
    toggle: Option<bool>,
    check: Option<bool>,
    last: bool,
}

impl<'r> Row<'r> {
    #[must_use]
    pub fn new(text: &'r str) -> Self {
        Self { text, ..Self::default() }
    }

    /// A second line in the small face.
    #[must_use]
    pub fn second(mut self, s: &'r str) -> Self {
        self.sub = s;
        self
    }

    /// The present value, at the right.
    #[must_use]
    pub fn value(mut self, s: &'r str) -> Self {
        self.value = s;
        self
    }

    /// A few small characters at the top right, such as a time.
    #[must_use]
    pub fn corner(mut self, s: &'r str) -> Self {
        self.corner = s;
        self
    }

    /// An action icon at the left.
    #[must_use]
    pub fn icon(mut self, im: &'static Image) -> Self {
        self.icon = Some(im);
        self
    }

    /// A status or action icon at the right.
    #[must_use]
    pub fn mark(mut self, im: Option<&'static Image>) -> Self {
        self.mark = im;
        self
    }

    #[must_use]
    pub fn bold(mut self) -> Self {
        self.bold = true;
        self
    }

    /// Opens something: an arrow at the right.
    #[must_use]
    pub fn chevron(mut self) -> Self {
        self.chevron = true;
        self
    }

    /// A switch at the right.
    #[must_use]
    pub fn toggle(mut self, on: bool) -> Self {
        self.toggle = Some(on);
        self
    }

    /// A checkbox at the left.
    #[must_use]
    pub fn check(mut self, on: bool) -> Self {
        self.check = Some(on);
        self
    }

    /// No dotted line below.
    #[must_use]
    pub fn last(mut self) -> Self {
        self.last = true;
        self
    }
}

/// Draws a row; `sel` gives it the black look of the focus.
pub fn draw_row(c: &mut Canvas<'_>, r: Rect, row: &Row<'_>, sel: bool) {
    c.fill(r, if sel { Ink::Black } else { Ink::White });
    let ink = if sel { Ink::White } else { Ink::Black };
    let (mut x, mut end) = (r.x + layout::MARGIN, r.right() - layout::MARGIN);
    let mid = r.y + (r.h - 9) / 2;
    let font = if row.bold { &UI_BOLD } else { &UI };
    if let Some(on) = row.check {
        draw_check(c, x, r.y + (r.h - 13) / 2, on, ink);
        x += 21;
    }
    if let Some(im) = row.icon {
        c.image(x, r.y + (r.h - 16) / 2, im, ink);
        x += 22;
    }
    if let Some(on) = row.toggle {
        draw_switch(c, end - 28, r.y + (r.h - 14) / 2, on, ink);
        end -= 34;
    }
    if row.chevron {
        c.image(end - 5, mid, &icons::CHEVRON, ink);
        end -= 12;
    }
    let two = !row.sub.is_empty();
    // What a large name leaves for the text beside it, from `x` to `end`. With
    // normal text nobody asks, and measuring takes time.
    let name = if c.is_large() { c.face(font).width(row.text) } else { 0 };
    if !row.value.is_empty() {
        // Beside all of the second line, too.
        let left = if c.is_large() { name.max(SMALL.width(row.sub)) } else { 0 };
        end = c.label_right(end, mid, (end - x - 8 - left).max(0), row.value, &UI, ink) - 8;
    }
    let (first, second) = c.two_lines(r, (6, 20));
    // With a corner note, the mark goes below it, beside the second line.
    let mut sub_end = end;
    if let Some(im) = row.mark {
        let middle = if row.corner.is_empty() { mid + 5 } else { second + 3 };
        c.image(end - im.w, middle - im.h / 2, im, ink);
        sub_end -= im.w + 4;
        if row.corner.is_empty() {
            end = sub_end;
        }
    }
    if !row.corner.is_empty() {
        end = c.label_right(end, first, (end - x - 8 - name).max(0), row.corner, &SMALL, ink) - 8;
    }
    c.label(x, if two { first } else { mid }, end - x, row.text, font, ink);
    if two {
        c.label(x, second, sub_end - x, row.sub, &SMALL, ink);
    }
    if !row.last && !sel {
        c.dots(r.x + 8, r.bottom() - 1, r.w - 16, Ink::Black);
    }
}

/// Draws a scroll bar over the right edge of `r`: the `shown` rows from
/// `first` out of `all`, in any unit.
pub fn draw_scrollbar(c: &mut Canvas<'_>, r: Rect, first: i32, shown: i32, all: i32) {
    let x = r.right() - 4;
    c.fill(Rect::new(x - 1, r.y, 5, r.h), Ink::White);
    c.dots_down(x + 1, r.y, r.h, Ink::Black);
    let h = share(r.h, shown, all).max(12);
    let y = share(r.h, first, all).min(r.h - h);
    c.fill(Rect::new(x, r.y + y, 3, h), Ink::Black);
}

/// The place in a list: the selected row and how far it is scrolled.
#[derive(Clone, Copy, Debug)]
pub struct ListState {
    sel: usize,
    /// Pixels above the first visible one.
    top: i32,
    /// The height of a row that `top` was counted with. Until the list is drawn
    /// that is 1, and `top` counts rows.
    row: i32,
    /// A finger moves the list now.
    moving: bool,
    /// It was moved by touch, so the selection may be out of sight.
    loose: bool,
    /// Sliding to `top` from this place, since then.
    slide: Option<(i32, u64)>,
}

/// What the owner did in a list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ListEvent {
    /// Tap or Enter on this row.
    Open(usize),
    /// Hold on this row: its menu.
    Hold(usize),
}

impl Default for ListState {
    fn default() -> Self {
        Self::new()
    }
}

impl ListState {
    #[must_use]
    pub const fn new() -> Self {
        Self::at(0)
    }

    /// With row `sel` selected; it scrolls into view when drawn.
    #[must_use]
    pub const fn at(sel: usize) -> Self {
        Self { sel, top: 0, row: 1, moving: false, loose: false, slide: None }
    }

    #[must_use]
    pub fn sel(&self) -> usize {
        self.sel
    }

    /// Selects a row, for look-up by letters.
    pub fn select(&mut self, sel: usize) {
        self.sel = sel;
        self.loose = false;
        self.slide = None;
    }

    /// The selected row is number `sel` now, since others have come or gone.
    /// It stays where it is on the screen.
    pub fn follow(&mut self, sel: usize) {
        let by = (sel as i32 - self.sel as i32) * self.row;
        self.sel = sel;
        self.top += by;
        if let Some((from, _)) = &mut self.slide {
            *from += by;
        }
    }

    /// The row that lies `y` pixels below the upper edge. There may be none.
    #[must_use]
    pub fn under(&self, y: i32) -> Option<usize> {
        usize::try_from((y + self.top).div_euclid(self.row)).ok()
    }

    /// The place stays the same rows when their height changes.
    fn size(&mut self, row: i32) {
        if self.row != row {
            (self.top, self.row, self.slide) = ((self.top / self.row).saturating_mul(row), row, None);
        }
    }

    /// Two numbers that restore this place, the chosen row and the first one in
    /// sight: see [`ListState::restore`].
    #[must_use]
    pub fn save(&self) -> (u32, u32) {
        (u32::try_from(self.sel).unwrap_or(0), (self.top / self.row).unsigned_abs())
    }

    #[must_use]
    pub fn restore((sel, top): (u32, u32)) -> Self {
        Self { top: i32::try_from(top).unwrap_or(0), loose: true, ..Self::at(sel as usize) }
    }

    /// The scroll position to draw at `now`, on its way to `top`.
    fn shown(&self, now: u64) -> (i32, bool) {
        match self.slide {
            Some((from, since)) if now < since + motion::SLIDE => {
                let left = (since + motion::SLIDE - now) as i32;
                (self.top + (from - self.top) * left / motion::SLIDE as i32, true)
            }
            _ => (self.top, false),
        }
    }
}

impl Ui<'_> {
    /// One row that is not part of a list.
    pub fn row(&mut self, r: Rect, row: &Row<'_>) -> Response {
        let mut hit = self.target_in(r, r);
        if hit.clicked && !hit.focused {
            // Keys go on from the row that a finger chose.
            self.focus_here();
        }
        if hit.focused && (row.toggle.is_some() || row.check.is_some()) {
            hit.clicked |= self.key(Key::Char(' '));
        }
        draw_row(&mut self.c, r, row, hit.lit);
        hit
    }

    /// A list of `count` rows, each `row_h` high with normal text, in `area`. `draw` draws one
    /// row, given whether it is selected; only visible rows are drawn.
    ///
    /// Arrows move by a row, page keys by a page, a finger by pixels, or by a
    /// page where little is to [move](crate::Movement). When it is let go the
    /// list settles on a whole row. With the focus, letters are left for the
    /// caller to look up ([`Ui::typed`]).
    pub fn list(
        &mut self,
        area: Rect,
        row_h: i32,
        count: usize,
        st: &mut ListState,
        mut draw: impl FnMut(&mut Canvas<'_>, Rect, usize, bool),
    ) -> Option<ListEvent> {
        let row_h = self.c.row_height(row_h.max(1), area.h);
        st.size(row_h);
        let n = i32::try_from(count).unwrap_or(i32::MAX / row_h).min(i32::MAX / row_h);
        let page = (area.h / row_h).max(1);
        let most = (n - page).max(0) * row_h;
        st.sel = st.sel.min(count.saturating_sub(1));
        if count > 0 {
            // Rows may have gone since.
            st.top = st.top.clamp(0, most);
        }
        let sel = st.sel as i32;

        let row_at = |i: i32, top: i32| Rect::new(area.x, area.y + i * row_h - top, area.w, row_h);
        let focused = count > 0 && self.focusable(row_at(sel, st.top).intersect(&area));
        if focused {
            self.set_mode(Mode::List);
            self.claim_enter();
        }
        let mut event = None;
        if focused && let Some(Press { key, .. }) = self.press() {
            let to = match key {
                Key::Up => sel - 1,
                Key::Down => sel + 1,
                Key::PageUp => (sel - page).max(0),
                Key::PageDown => (sel + page).min(n - 1),
                Key::Enter => {
                    event = Some(ListEvent::Open(st.sel));
                    sel
                }
                _ => -1,
            };
            // Past either end the arrow leads out of the list.
            if (0..n).contains(&to) {
                self.take();
                st.select(to as usize);
            }
        }
        let hit = |y: i32| usize::try_from((y - area.y + st.top) / row_h).ok().filter(|i| *i < count);
        match self.gesture(area) {
            Some(Gesture::Tap(p)) => {
                event = hit(p.y).map(ListEvent::Open);
                self.take();
            }
            Some(Gesture::Hold(p)) => {
                event = hit(p.y).map(ListEvent::Hold);
                if event.is_some() {
                    self.request(Request::RowMenu);
                }
                self.take();
            }
            // Sideways movement is for whoever holds the list.
            Some(Gesture::Drag { from, at, .. }) if st.moving || (at.y - from.y).abs() >= (at.x - from.x).abs() => {
                if let Some((_, dy)) = self.pulled(area, None) {
                    st.top = (st.top - dy).clamp(0, most);
                }
                (st.moving, st.loose, st.slide) = (true, true, None);
            }
            Some(Gesture::Drop { swipe, .. }) if st.moving => {
                // One row stays, to go on reading from.
                let turn = (page - 1).max(1);
                let more = match swipe {
                    _ if self.is_calm() => -self.pulled(area, Some(turn)).map_or(0, |p| p.1),
                    Some(Dir::Up) => turn,
                    Some(Dir::Down) => -turn,
                    _ => 0,
                };
                let from = st.top;
                st.top = ((from + row_h / 2) / row_h + more).saturating_mul(row_h).clamp(0, most);
                (st.moving, st.slide) = (false, self.slides().then_some((from, self.now)));
                self.take();
            }
            _ => {}
        }
        if let Some(ListEvent::Open(i) | ListEvent::Hold(i)) = event {
            st.sel = i;
            self.focus_here();
        } else if !st.loose {
            // Keys and look-up bring the selection into view, by whole rows.
            let sel = st.sel as i32;
            st.top = st.top.min(sel * row_h).max((sel - page + 1) * row_h).clamp(0, most);
        }

        if !self.drawing() {
            return event;
        }
        let (top, sliding) = st.shown(self.now);
        if sliding {
            self.wake_at(self.now + motion::FRAME);
        }
        let pressed = self.finger_row(area, top, row_h);
        let lit = focused && self.focus_shown();
        self.c.clipped(area, |c| {
            for i in top / row_h..=(top + area.h - 1) / row_h {
                // A cut row is only shown while the list moves.
                let r = row_at(i, top);
                if (0..n).contains(&i) && (st.moving || sliding || r.bottom() <= area.bottom()) {
                    draw(c, r, i as usize, (lit && i as usize == st.sel) || pressed == Some(i));
                }
            }
            if n > page {
                c.tell_part(area, row_h, top, n * row_h);
                draw_scrollbar(c, area, top, page * row_h, n * row_h);
            }
        });
        event
    }
}
