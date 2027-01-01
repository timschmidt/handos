//! What lies over a screen: dialog, menu, banner, toast, symbol sheet.
//!
//! They get their own [`UiState`](crate::UiState) and pass; the screen below
//! is drawn first and receives no events.

use super::controls::{Button, Size, StripKey};
use crate::font::{Font, HEAD, LARGE, SMALL, TERM6, TERM8, UI, UI_BOLD};
use crate::geom::{Point, Rect};
use crate::image::{Image, icons};
use crate::keys::{Key, Mode, Press};
use crate::string::Str;
use crate::surface::Told;
use crate::tokens::{layout, screen};
use crate::touch::{Dir, Gesture};
use crate::ui::Ui;
use crate::{Canvas, Ink};

const TITLE: i32 = layout::TITLE_BAR;
/// From line to line of large text.
const LEAD_LARGE: i32 = 21;

/// A question or a small form.
#[derive(Clone, Copy, Debug, Default)]
pub struct Dialog<'d> {
    pub head: &'d str,
    pub body: &'d str,
    /// What a screen reader says in place of the text, if that is not for
    /// everybody's ears.
    pub said: Option<&'d str>,
    pub icon: Option<&'static Image>,
    /// Height of the content that the caller draws below the text.
    pub room: i32,
    /// Top edge, if it should not be centred.
    pub y: Option<i32>,
    /// An app asks this, not HandOS: the title of the app stays above it.
    pub by_app: bool,
}

impl Ui<'_> {
    /// Dims everything below the title bar.
    fn scrim(&mut self) {
        let s = self.screen();
        self.c.fade(Rect::new(0, TITLE, s.w, s.h - TITLE));
    }

    /// A dialog with at most three buttons, the last one at the right. Mark
    /// the safe one with [`Button::enter`]. `content` draws into the area
    /// that [`Dialog::room`] reserved. Returns the button used.
    ///
    /// A tap outside does nothing; the caller treats an unused Backspace as
    /// Cancel.
    pub fn dialog(
        &mut self,
        d: &Dialog<'_>,
        buttons: &[Button<'_>],
        content: impl FnOnce(&mut Self, Rect),
    ) -> Option<usize> {
        // Two functions for all dialogs: this one is made anew for each.
        let room = self.dialog_sheet(d);
        content(self, room);
        self.dialog_buttons(room, buttons)
    }

    /// The sheet with its head and its words. Returns the place that is left
    /// for more, above the buttons.
    fn dialog_sheet(&mut self, d: &Dialog<'_>) -> Rect {
        let screen = self.screen();
        // Lines are longer sideways, where there is less height.
        let wide = if screen.w > screen.h { 288 } else { 216 };
        let indent = if d.icon.is_some() { 24 } else { 0 };
        let count =
            |font: &'static Font| if d.body.is_empty() { 0 } else { font.lines(d.body, wide - 24 - indent).count() };
        let height = |font, lead| TITLE + 10 + lead * count(font) as i32 + d.room + 42;
        // Large text as long as all of it has room.
        let large = self.c.is_large() && height(&LARGE, LEAD_LARGE) <= screen.h - 4;
        let (font, lead) = if large { (&LARGE, LEAD_LARGE) } else { (&UI, 16) };
        let body = || font.lines(d.body, wide - 24 - indent).filter(|_| !d.body.is_empty());
        let h = height(font, lead);
        // Never lower than the screen has room for.
        let y = d.y.unwrap_or((screen.h - h) / 2).min(screen.h - h - 2).max(0);
        let r = Rect::new((screen.w - wide) / 2, y, wide, h);

        self.scrim();
        if !d.by_app {
            self.system_line(true);
        }
        self.c.round(r.inset(-2), 6, Ink::White);
        self.c.card(r, 5, layout::RULE, Ink::Black, Ink::White);
        self.c.round(Rect::new(r.x, r.y, wide, TITLE), 5, Ink::Black);
        self.c.fill(Rect::new(r.x, r.y + 12, wide, 10), Ink::Black);
        self.c.label_centre(r.x + wide / 2, r.y + 6, wide - 16, d.head, &UI_BOLD, Ink::White);
        if let Some(im) = d.icon {
            self.c.image(r.x + 12, r.y + 32, im, Ink::Black);
        }
        let mut y = r.y + 33;
        for (i, line) in body().enumerate() {
            let x = r.x + 12 + indent;
            match d.said {
                None => _ = self.c.one_line(x, y, line, font, Ink::Black, i > 0),
                Some(said) => {
                    self.c.quiet_text(x, y, line, font, Ink::Black);
                    if i == 0 {
                        self.c.tell(Rect::new(x, y, 1, 9), |at| Told::Text { at, text: said, goes_on: false });
                    }
                }
            }
            y += lead;
        }
        Rect::new(r.x, y, wide, d.room)
    }

    /// The buttons below `room`, and the one that is used.
    fn dialog_buttons(&mut self, room: Rect, buttons: &[Button<'_>]) -> Option<usize> {
        let width = |b: &Button<'_>, size| match size {
            Size::Small => b.sized(size).label_width() + 14,
            _ => (b.sized(size).label_width() + 20).max(56),
        };
        let all = |size| buttons.iter().map(|b| width(b, size) + 10).sum::<i32>();
        let size = match self.c.is_large() {
            true if all(Size::Large) <= room.w - 14 => Size::Large,
            _ if all(Size::Normal) <= room.w - 6 => Size::Normal,
            _ => Size::Small,
        };
        let (mut x, mut used) = (room.right() - 12, None);
        for (i, b) in buttons.iter().map(|b| b.sized(size)).enumerate().rev() {
            let w = width(&b, size);
            x -= w;
            if b.is_default() {
                self.autofocus();
            }
            if self.button(Rect::new(x, room.bottom() + 5, w, 26), b) {
                used = Some(i);
            }
            x -= if size == Size::Small { 7 } else { 10 };
        }
        used
    }
}

/// Most items in one menu.
pub const MENU_MAX: usize = 10;

#[derive(Clone, Copy, Debug, Default)]
struct Item {
    label: Str<28>,
    letter: Option<char>,
    id: u16,
    /// A dotted line above it.
    group: bool,
    marked: bool,
    off: Option<&'static str>,
}

/// Where a menu opens.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Place {
    /// Below the title tab.
    #[default]
    Title,
    /// Above the command bar at the right: the list of a pop-up trigger.
    Corner,
}

/// A menu's items: at most ten, in up to four groups. More are dropped.
#[derive(Clone, Copy, Debug, Default)]
pub struct Menu {
    items: [Item; MENU_MAX],
    count: usize,
    group: bool,
    pub place: Place,
}

/// How a menu ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuEvent {
    Pick(u16),
    Close,
}

impl Menu {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an item. `letter` is shown, and works after `sym` without
    /// opening the menu. `id` comes back when it is picked.
    pub fn item(&mut self, label: &str, letter: char, id: u16) -> &mut Self {
        self.add(Item { label: label.into(), letter: Some(letter.to_ascii_uppercase()), id, ..Item::default() })
    }

    /// Adds a choice without a letter; the present one is ticked.
    pub fn choice(&mut self, label: &str, id: u16, marked: bool) -> &mut Self {
        self.add(Item { label: label.into(), id, marked, ..Item::default() })
    }

    /// Greys out the item added last; picking it shows `why`.
    pub fn off(&mut self, why: &'static str) -> &mut Self {
        if let Some(i) = self.items[..self.count].last_mut() {
            i.off = Some(why);
        }
        self
    }

    /// Starts the next group.
    pub fn group(&mut self) -> &mut Self {
        self.group = self.count > 0;
        self
    }

    fn add(&mut self, mut item: Item) -> &mut Self {
        item.group = core::mem::take(&mut self.group);
        // Nobody would notice that the last row is missing.
        debug_assert!(self.count < MENU_MAX, "no room in the menu for {}", item.label);
        if let Some(slot) = self.items.get_mut(self.count) {
            *slot = item;
            self.count += 1;
        }
        self
    }

    fn items(&self) -> &[Item] {
        self.items.get(..self.count).unwrap_or(&[])
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The item with this letter: its id, or why it cannot be used.
    #[must_use]
    pub fn find(&self, letter: char) -> Option<Result<u16, &'static str>> {
        let i = self.items().iter().find(|i| i.letter == Some(letter.to_ascii_uppercase()))?;
        Some(i.off.map_or(Ok(i.id), Err))
    }

    /// The ids and texts of the items.
    pub fn lines(&self) -> impl Iterator<Item = (u16, &str)> {
        self.items().iter().map(|i| (i.id, &*i.label))
    }

    /// Height of the sheet with items of `h` pixels.
    fn height(&self, h: i32) -> i32 {
        h * self.count as i32 + 5 * self.items().iter().filter(|i| i.group).count() as i32 + 8
    }
}

impl Ui<'_> {
    /// The height of an item. Large ones share what there is between the bars.
    fn item_height(&self, m: &Menu) -> i32 {
        let room = self.bar_top() - TITLE - m.height(0);
        if self.c.is_large() { (room / m.count.max(1) as i32).clamp(24, 32) } else { 24 }
    }

    /// Height of an open menu, for sliding it in.
    #[must_use]
    pub fn menu_height(&self, m: &Menu) -> i32 {
        m.height(self.item_height(m))
    }

    /// An open menu, of which `lag` pixels are still to come.
    pub fn menu(&mut self, m: &Menu, lag: i32) -> Option<MenuEvent> {
        let (screen, bar) = (self.screen(), self.bar_top());
        let face = self.c.face(&UI);
        let widest = m.items().iter().map(|i| face.width(&i.label)).max().unwrap_or(0);
        let (w, h) = ((widest + 44).clamp(164, screen.w - 12), self.menu_height(m));
        let r = match m.place {
            Place::Title => Rect::new(6, TITLE - 2, w, h),
            Place::Corner => Rect::new(screen.w - 6 - w, bar - h - 2, w, h),
        };
        self.scrim();
        let visible = match m.place {
            Place::Title => Rect::new(0, 0, screen.w, r.bottom() + 2 - lag),
            Place::Corner => Rect::new(0, r.y + lag, screen.w, bar - r.y - lag),
        };
        let mut out = self.clipped(visible, |ui| ui.menu_items(m, r));
        if out.is_none() {
            if let Some(Press { key: Key::Char(c) | Key::Command(c), .. }) = self.press() {
                self.take();
                match m.find(c) {
                    Some(Ok(id)) => out = Some(MenuEvent::Pick(id)),
                    Some(Err(why)) => self.say(why),
                    None => {}
                }
            } else if self.key(Key::Backspace) || self.key(Key::Menu) || self.touched(screen).clicked {
                out = Some(MenuEvent::Close);
            }
        }
        out
    }

    fn menu_items(&mut self, m: &Menu, r: Rect) -> Option<MenuEvent> {
        self.c.fill(r.moved(2, 2), Ink::Black);
        self.c.card(r, 4, layout::RULE, Ink::Black, Ink::White);
        let (mut y, mut out) = (r.y + 4, None);
        let h = self.item_height(m);
        // Where something `cap` pixels high lies in the middle of an item.
        let middle = |cap: i32| (h - cap + 1) / 2;
        for i in m.items() {
            if i.group {
                self.c.dots(r.x + 6, y + 2, r.w - 12, Ink::Black);
                y += 5;
            }
            let row = Rect::new(r.x + 3, y, r.w - 6, h);
            if i.marked || m.items().iter().all(|i| !i.marked) {
                self.autofocus();
            }
            let hit = self.target_in(row, row);
            let on = hit.lit;
            let ink = if on { Ink::White } else { Ink::Black };
            if on {
                self.c.fill(row, Ink::Black);
            }
            let face = self.c.face_for(&UI, &i.label, r.w - 40);
            self.c.text(r.x + 10, y + middle(face.cap), &i.label, face, ink);
            if let Some(l) = i.letter {
                super::draw_keycap(&mut self.c, r.right() - 24, y + middle(14), l.encode_utf8(&mut [0; 4]), ink);
            }
            if i.marked {
                self.c.image(r.right() - 20, y + middle(9), &icons::TICK, ink);
            }
            if i.off.is_some() {
                self.c.fade(row);
            }
            if hit.clicked {
                match i.off {
                    Some(why) => self.say(why),
                    None => out = Some(MenuEvent::Pick(i.id)),
                }
            }
            y += h;
        }
        // The frame of the sheet is not outside.
        self.touched(r);
        out
    }
}

/// Lines of the longest toast.
const TOAST_LINES: usize = 4;

/// The face of a toast, its lines and how far they are apart: large if that
/// needs no more lines than there may be.
fn toast_look(s: &str, width: i32, large: bool) -> (&'static Font, i32, i32) {
    let lines = |f: &'static Font| if f.width(s) <= width - 24 { 1 } else { f.lines(s, width - 32).count() };
    if large && lines(&HEAD) <= TOAST_LINES {
        (&HEAD, lines(&HEAD) as i32, 20)
    } else {
        (&UI_BOLD, lines(&UI_BOLD).min(TOAST_LINES) as i32, 15)
    }
}

/// The height of a toast on a screen of this width.
#[must_use]
pub fn toast_height(s: &str, width: i32, large: bool) -> i32 {
    let (font, count, lead) = toast_look(s, width, large);
    15 + font.cap + lead * (count - 1)
}

/// Words above the command bar, or where that would be: one line, or a few if
/// they need more.
///
/// A screen reader hears `said` in its place, if there is one.
pub fn draw_toast(c: &mut Canvas<'_>, s: &str, said: Option<&str>) {
    let (width, height) = c.size();
    let (font, count, lead) = toast_look(s, width, c.is_large());
    let h = toast_height(s, width, c.is_large());
    if count > 1 {
        let lines = || font.lines(s, width - 32).take(TOAST_LINES);
        let widest = lines().map(|l| font.width(l)).max().unwrap_or(0);
        let w = widest + 24;
        let r = Rect::new((width - w) / 2, height - layout::COMMAND_BAR - 8 - h, w, h);
        c.round(r.inset(-2), 8, Ink::White);
        c.round(r, 6, Ink::Black);
        for (i, line) in lines().enumerate() {
            let x = width / 2 - font.width(line) / 2;
            let y = r.y + 8 + lead * i as i32;
            if said.is_some() {
                c.quiet_text(x, y, line, font, Ink::White);
            } else {
                c.one_line(x, y, line, font, Ink::White, i > 0);
            }
        }
        if let Some(text) = said {
            c.tell(r, |at| Told::Text { at, text, goes_on: false });
        }
        return;
    }
    let w = (font.width(s) + 24).min(width - 8);
    let r = Rect::new((width - w) / 2, height - layout::COMMAND_BAR - 8 - h, w, h);
    c.round(r.inset(-2), 8, Ink::White);
    c.round(r, 6, Ink::Black);
    let (head, dots) = font.fit(s, w - 16);
    let x = width / 2 - (font.width(head) + if dots { font.advance('…') } else { 0 }) / 2;
    if let Some(text) = said {
        c.quiet_fit(x, r.y + 8, w - 16, s, font, Ink::White);
        c.tell(r, |at| Told::Text { at, text, goes_on: false });
    } else {
        c.text_fit(x, r.y + 8, w - 16, s, font, Ink::White);
    }
}

/// News over the top 44 pixels.
#[derive(Clone, Copy, Debug)]
pub struct Banner {
    pub icon: &'static Image,
    pub head: Str<32>,
    pub when: Str<12>,
    pub text: Str<64>,
}

/// Height of a [`Banner`] with the white line below it.
pub const BANNER_H: i32 = 46;

impl Banner {
    /// Draws the banner, of which `lag` pixels are still to come.
    pub fn draw(&self, c: &mut Canvas<'_>, lag: i32) {
        let w = screen::WIDTH;
        let old = c.set_clip(Rect::new(0, 0, w, BANNER_H - lag));
        c.fill(Rect::new(0, 0, w, 44), Ink::Black);
        c.image(8, 9, self.icon, Ink::White);
        let end = c.label_right(w - 8, 9, 60, &self.when, &SMALL, Ink::White) - 8;
        c.label(28, 8, end - 28, &self.head, &UI_BOLD, Ink::White);
        c.label(28, 26, w - 36, &self.text, &UI, Ink::White);
        c.fill(Rect::new(0, 44, w, 2), Ink::White);
        c.restore_clip(old);
    }
}

/// The symbol sheet's state: the marked symbol.
#[derive(Clone, Copy, Debug, Default)]
pub struct Symbols {
    row: usize,
    col: usize,
}

/// What came out of the symbol sheet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Symbol {
    /// Type this and close.
    Char(char),
    /// A key of the strip; the sheet stays.
    Key(Key),
    /// Ctrl for the next key; the sheet closes.
    Ctrl,
    Close,
}

/// The state of the sheet of signs for code: the marked one, once an arrow
/// was used.
#[derive(Clone, Copy, Debug, Default)]
pub struct Signs(Option<(usize, usize)>);

/// What came out of [`Ui::signs`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sign {
    /// The sign of this letter; the sheet closes.
    Letter(char),
    /// The strip below was touched, which belongs to the screen.
    Strip,
    Close,
}

const SIGNS: [&str; 3] = ["=%&<>[]{}|", "~`\\^€£°§•©", "→←↑↓…–«»¿¡"];
const LETTERS: [&str; 3] = ["QWERTYUIOP", "ASDFGHJKL", "ZXCVBNM"];

fn nth(s: &str, i: usize) -> Option<char> {
    s.chars().nth(i)
}

impl Ui<'_> {
    /// The symbol sheet over the lower half: what the key caps lack. The
    /// letter shown below a symbol types it.
    pub fn symbols(&mut self, st: &mut Symbols) -> Option<Symbol> {
        let screen = self.screen();
        // The keys stay together in the middle.
        let (left, top) = ((screen.w - 240) / 2, screen.h - 160);
        let sheet = Rect::new(0, top, screen.w, screen.h - top);
        let cell = |r: usize, i: usize| Rect::new(left + 24 * i as i32 + 1, top + 6 + 38 * r as i32, 22, 35);
        self.set_mode(Mode::Text);
        let mut out = None;
        if let Some(p) = self.press() {
            self.take();
            match p.key {
                Key::Up => st.row = st.row.saturating_sub(1),
                Key::Down => st.row = (st.row + 1).min(2),
                Key::Left => st.col = st.col.saturating_sub(1),
                Key::Right => st.col = (st.col + 1).min(9),
                Key::Enter => out = nth(SIGNS[st.row.min(2)], st.col).map(Symbol::Char),
                Key::Char(c) => {
                    let find = |l: &str| l.chars().position(|k| k == c.to_ascii_uppercase());
                    let at = LETTERS.iter().enumerate().find_map(|(r, l)| Some((r, find(l)?)));
                    out = at.and_then(|(r, i)| nth(SIGNS[r], i)).map(Symbol::Char);
                }
                Key::Backspace | Key::Leave | Key::Symbols | Key::Menu => out = Some(Symbol::Close),
                _ => {}
            }
        }
        self.c.fill(sheet, Ink::White);
        self.c.fill(Rect::new(0, top, screen.w, 2), Ink::Black);
        // What hangs down from a large letter stays off the frame.
        let low = i32::from(self.c.is_large());
        for (r, line) in SIGNS.iter().enumerate() {
            for (i, sign) in line.chars().enumerate() {
                let b = cell(r, i);
                let hit = self.touched(b.inset(-1));
                let on = hit.lit || (r, i) == (st.row, st.col);
                let (ink, paper) = if on { (Ink::White, Ink::Black) } else { (Ink::Black, Ink::White) };
                self.c.card(b, 3, 1, Ink::Black, paper);
                let mut utf8 = [0; 4];
                self.c.text_centre(b.x + 11, b.y + 6, sign.encode_utf8(&mut utf8), &HEAD, ink);
                if let Some(k) = nth(LETTERS[r], i) {
                    self.c.label_centre(b.x + 11, b.y + 25 - low, 18, k.encode_utf8(&mut utf8), &SMALL, ink);
                }
                if hit.clicked {
                    out = Some(Symbol::Char(sign));
                }
            }
        }
        match self.key_strip(false) {
            Some(StripKey::Ctrl) => out = Some(Symbol::Ctrl),
            Some(StripKey::Press(k)) => out = Some(Symbol::Key(k)),
            None => {}
        }
        // A tap or a quick movement above the sheet puts it away.
        let away = Rect::new(0, 0, screen.w, top);
        let down = matches!(self.gesture(sheet), Some(Gesture::Drop { swipe: Some(Dir::Down), .. }));
        if out.is_none() && (down || self.touched(away).clicked) {
            self.take();
            out = Some(Symbol::Close);
        }
        out
    }

    /// The signs of code over the lower half, down to the strip. `sign` gives
    /// what a letter types; a line feed is shown as an arrow.
    pub fn signs(&mut self, st: &mut Signs, sign: impl Fn(char) -> Option<&'static str>) -> Option<Sign> {
        let screen = self.screen();
        let (left, top, bar) = ((screen.w - 240) / 2, screen.h - 156, self.bar_top());
        let letter = |(r, i): (usize, usize)| LETTERS.get(r).and_then(|l| nth(l, i)).map(|c| c.to_ascii_lowercase());
        self.set_mode(Mode::Text);
        let mut out = None;
        if let Some(p) = self.press() {
            self.take();
            let (r, i) = st.0.unwrap_or_default();
            let go = |r: usize, i: usize| Some((r, i.min(LETTERS[r].len() - 1)));
            match p.key {
                Key::Up => st.0 = go(r.saturating_sub(1), i),
                Key::Down => st.0 = go((r + 1).min(2), i),
                Key::Left => st.0 = go(r, i.saturating_sub(1)),
                Key::Right => st.0 = go(r, i + 1),
                Key::Enter => out = st.0.and_then(letter).map(Sign::Letter),
                Key::Char(c) | Key::Sign(c) if c.is_ascii_alphabetic() => {
                    out = Some(Sign::Letter(c.to_ascii_lowercase()));
                }
                Key::Backspace | Key::Leave | Key::Symbols | Key::Menu => out = Some(Sign::Close),
                _ => {}
            }
        }
        self.c.fill(Rect::new(0, top, screen.w, bar - top), Ink::White);
        self.c.fill(Rect::new(0, top, screen.w, 2), Ink::Black);
        let low = i32::from(self.c.is_large());
        for (r, line) in LETTERS.iter().enumerate() {
            for (i, key) in line.chars().enumerate() {
                let b = Rect::new(left + 24 * i as i32 + 1, top + 6 + 38 * r as i32, 22, 35);
                let hit = self.touched(b.inset(-1));
                let on = hit.lit || st.0 == Some((r, i));
                let (ink, paper) = if on { (Ink::White, Ink::Black) } else { (Ink::Black, Ink::White) };
                self.c.card(b, 3, 1, Ink::Black, paper);
                match sign(key.to_ascii_lowercase()).unwrap_or("") {
                    "\n" => self.c.label_centre(b.x + 11, b.y + 8, 20, "⏎", &UI_BOLD, ink),
                    s if s.len() == 2 => self.c.label_centre(b.x + 11, b.y + 5, 18, s, &TERM6, ink),
                    s => _ = self.c.text(b.x + 7, b.y + 5, s, &TERM8, ink),
                }
                self.c.label_centre(b.x + 11, b.y + 25 - low, 18, key.encode_utf8(&mut [0; 4]), &SMALL, ink);
                if hit.clicked {
                    out = Some(Sign::Letter(key.to_ascii_lowercase()));
                }
            }
        }
        let strip = Rect::new(0, bar, screen.w, screen.h - bar);
        if out.is_none() && matches!(self.gesture(strip), Some(Gesture::Tap(_) | Gesture::Hold(_))) {
            return Some(Sign::Strip);
        }
        let sheet = Rect::new(0, top, screen.w, bar - top);
        let down = matches!(self.gesture(sheet), Some(Gesture::Drop { swipe: Some(Dir::Down), .. }));
        if out.is_none() && (down || self.touched(Rect::new(0, 0, screen.w, top)).clicked) {
            self.take();
            out = Some(Sign::Close);
        }
        out
    }

    /// Whether the gesture of this pass lies on a banner: `Some(true)` for a
    /// tap, `Some(false)` for a movement up that dismisses it.
    pub fn banner_touched(&mut self) -> Option<bool> {
        let area = Rect::new(0, 0, screen::WIDTH, BANNER_H);
        let used = match self.gesture(area)? {
            Gesture::Tap(_) => true,
            Gesture::Drag { from: Point { y, .. }, at, .. } if at.y < y => false,
            _ => return None,
        };
        self.take();
        Some(used)
    }
}
