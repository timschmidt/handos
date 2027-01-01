//! Buttons, switches, sliders and other small controls.

use crate::font::{Font, LARGE, SMALL, SMALL_BOLD, TERM8, UI, UI_BOLD};
use crate::geom::Rect;
use crate::image::{Image, icons};
use crate::keys::Key;
use crate::tokens::{layout, screen};
use crate::touch::{Dir, Gesture};
use crate::ui::{Response, Ui};
use crate::{Canvas, Ink, Str, Told};

/// A key of [`Ui::key_strip`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StripKey {
    Press(Key),
    /// Ctrl for the next key.
    Ctrl,
}

/// A key of [`Ui::code_strip`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CodeKey {
    /// Both signs of a pair, with the caret between them, or a single sign.
    Pair(&'static str),
    /// Held: only the closing sign.
    Close(&'static str),
    /// The last key, with a picture.
    Last,
}

/// A button's looks. A plain label converts into one.
#[derive(Clone, Copy, Debug, Default)]
pub struct Button<'b> {
    label: &'b str,
    /// For whoever hears it, if there is no label.
    name: &'b str,
    icon: Option<&'static Image>,
    default: bool,
    disabled: Option<&'b str>,
    width: i32,
    on: bool,
    size: Size,
}

/// Of the word on a button.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Size {
    /// Where the words of a language are too long for their place.
    Small,
    #[default]
    Normal,
    Large,
}

impl Size {
    pub(super) fn face(self) -> &'static Font {
        match self {
            Size::Small => &SMALL,
            Size::Normal => &UI,
            Size::Large => &LARGE,
        }
    }

    /// Of a button in the command bar, both sides together.
    fn margin(self) -> i32 {
        if self == Size::Small { 12 } else { 18 }
    }
}

impl<'b> From<&'b str> for Button<'b> {
    fn from(label: &'b str) -> Self {
        Self::new(label)
    }
}

impl<'b> Button<'b> {
    #[must_use]
    pub fn new(label: &'b str) -> Self {
        Self { label, ..Self::default() }
    }

    /// A button without a word. Only for the icons that need none: find,
    /// locate, layers, trash, back, forward, plus, minus, transport. A screen
    /// reader says its `name`, which nobody sees.
    #[must_use]
    pub fn only(icon: &'static Image, name: &'b str) -> Self {
        Self { name, ..Self::new("").icon(icon) }
    }

    #[must_use]
    pub fn icon(mut self, icon: &'static Image) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Enter presses it unless the focused widget uses Enter itself.
    #[must_use]
    pub fn enter(mut self) -> Self {
        self.default = true;
        self
    }

    /// Cannot be used; a tap shows `why` in a toast.
    #[must_use]
    pub fn disabled(mut self, why: &'b str) -> Self {
        self.disabled = Some(why);
        self
    }

    /// Fixed width in the command bar.
    #[must_use]
    pub fn width(mut self, w: i32) -> Self {
        self.width = w;
        self
    }

    /// Drawn black: something that is on.
    #[must_use]
    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }

    /// Its width in a command bar.
    #[must_use]
    pub fn bar_width(&self) -> i32 {
        if self.width > 0 {
            return self.width;
        }
        match (self.label.is_empty(), self.icon.is_some()) {
            (false, icon) => self.label_width() + self.size.margin() + if icon { 18 } else { 0 },
            (true, _) => 30,
        }
    }

    /// Its word in another size. For whoever has looked at the room.
    pub(super) fn sized(mut self, size: Size) -> Self {
        self.size = size;
        self
    }

    fn face(&self) -> &'static Font {
        self.size.face()
    }

    /// How wide its picture and word are.
    pub(super) fn content(&self) -> i32 {
        match (self.label.is_empty(), self.icon.is_some()) {
            (false, true) => self.label_width() + 16 + layout::GAP,
            (true, _) => 16,
            (false, false) => self.label_width(),
        }
    }

    fn label_width(&self) -> i32 {
        self.face().width(self.label)
    }

    pub(super) fn is_default(&self) -> bool {
        self.default
    }

    fn draw(&self, c: &mut Canvas<'_>, r: Rect, ring: bool, on: bool) {
        let (ink, paper) = if on { (Ink::White, Ink::Black) } else { (Ink::Black, Ink::White) };
        if ring {
            c.card(r.inset(-2), 6, 1, Ink::Black, Ink::White);
        }
        c.card(r, layout::RADIUS, 1, Ink::Black, paper);
        let font = self.face();
        let text = font.width(self.label);
        let icon = if self.icon.is_some() { 16 } else { 0 };
        let gap = if icon > 0 && text > 0 { layout::GAP } else { 0 };
        let mut x = r.x + (r.w - icon - text - gap) / 2;
        if let Some(im) = self.icon {
            c.image(x, r.y + (r.h - 16) / 2, im, ink);
            x += icon + gap;
        }
        c.text(x, r.y + (r.h - font.cap) / 2, self.label, font, ink);
        if self.label.is_empty() {
            // Also without a name, so that a test finds it.
            c.tell(r, |at| Told::Text { at, text: self.name, goes_on: false });
        }
        if self.disabled.is_some() {
            c.fade(r.inset(1));
        }
    }
}

/// A triangle and the present value; returns where the text ends.
pub fn draw_popup(c: &mut Canvas<'_>, x: i32, y: i32, value: &str, ink: Ink) -> i32 {
    popup_in(c, x, y, value, &UI, ink)
}

/// The same in another face; `y` is that of the normal one, and the middle
/// stays.
pub fn popup_in(c: &mut Canvas<'_>, x: i32, y: i32, value: &str, font: &Font, ink: Ink) -> i32 {
    for i in 0..4 {
        c.fill(Rect::new(x + i, y + 3 + i, 7 - 2 * i, 1), ink);
    }
    c.text(x + 11, y - (font.cap - UI.cap) / 2, value, font, ink)
}

/// A checkbox, 13 × 13.
pub fn draw_check(c: &mut Canvas<'_>, x: i32, y: i32, on: bool, ink: Ink) {
    c.tell(Rect::new(x, y, 13, 13), |at| Told::Switch { at, on });
    c.frame(Rect::new(x, y, 13, 13), 1, ink);
    if on {
        c.image(x + 3, y + 3, &icons::TICK, ink);
    }
}

/// A radio button, 13 × 13.
pub fn draw_radio(c: &mut Canvas<'_>, x: i32, y: i32, on: bool, ink: Ink) {
    c.tell(Rect::new(x, y, 13, 13), |at| Told::Switch { at, on });
    c.ring(Rect::new(x, y, 13, 13), 1, ink);
    if on {
        c.disc(Rect::new(x + 3, y + 3, 7, 7), ink);
    }
}

/// A switch, 28 × 14.
pub fn draw_switch(c: &mut Canvas<'_>, x: i32, y: i32, on: bool, ink: Ink) {
    c.tell(Rect::new(x, y, 28, 14), |at| Told::Switch { at, on });
    let paper = ink.flip();
    c.card(Rect::new(x, y, 28, 14), 7, 1, ink, if on { ink } else { paper });
    let knob = Rect::new(if on { x + 15 } else { x + 2 }, y + 2, 10, 10);
    c.disc(knob, if on { paper } else { ink });
}

/// A progress bar: `part` of `whole` is done.
pub fn draw_progress(c: &mut Canvas<'_>, r: Rect, part: i32, whole: i32) {
    c.frame(r, 1, Ink::Black);
    c.fill(Rect::new(r.x + 2, r.y + 2, share(r.w - 4, part, whole), r.h - 4), Ink::Black);
}

/// `n * part / whole`, rounded, with `part` kept inside `0..=whole`.
pub(super) fn share(n: i32, part: i32, whole: i32) -> i32 {
    let whole = i64::from(whole.max(1));
    let part = i64::from(part).clamp(0, whole);
    ((2 * i64::from(n) * part + whole) / (2 * whole)) as i32
}

fn keycap_face(large: bool) -> &'static Font {
    if large { &UI_BOLD } else { &SMALL_BOLD }
}

pub(super) fn keycap_width(key: &str, large: bool) -> i32 {
    (keycap_face(large).width(key) + 7).max(15)
}

/// A key cap, 14 pixels high.
pub fn draw_keycap(c: &mut Canvas<'_>, x: i32, y: i32, key: &str, ink: Ink) {
    // Several keys in one stand beside other words.
    let large = c.is_large() && key.chars().count() == 1;
    keycap_in(c, x, y, key, large, ink);
}

pub(super) fn keycap_in(c: &mut Canvas<'_>, x: i32, y: i32, key: &str, large: bool, ink: Ink) {
    let (w, face) = (keycap_width(key, large), keycap_face(large));
    c.round_frame(Rect::new(x, y, w, 14), 3, 1, ink);
    c.quiet_text(x + (w + 1) / 2 - face.width(key) / 2, y + (15 - face.cap) / 2, key, face, ink);
}

/// One of a few choices with a line of explanation.
pub fn draw_option(c: &mut Canvas<'_>, r: Rect, text: &str, sub: &str, on: bool, framed: bool) {
    if framed {
        c.round_frame(r, 5, layout::RULE, Ink::Black);
    }
    draw_radio(c, r.x + 8, r.y + 11, on, Ink::Black);
    let down = if c.is_large() { 1 } else { 0 };
    c.label(r.x + 30, r.y + 7, r.w - 34, text, &UI_BOLD, Ink::Black);
    c.label(r.x + 30, r.y + 22 + down, r.w - 34, sub, &SMALL, Ink::Black);
}

impl Ui<'_> {
    /// A button; true when it is used.
    pub fn button<'b>(&mut self, r: Rect, b: impl Into<Button<'b>>) -> bool {
        let mut b = b.into();
        if self.c.is_large() && r.h >= 20 && b.sized(Size::Large).content() + 8 <= r.w {
            b = b.sized(Size::Large);
        } else if b.size == Size::Normal && b.content() + 6 > r.w {
            b = b.sized(Size::Small);
        }
        let mut hit = self.target(r);
        // What Enter does is ringed: the focused button, else the default.
        let mine = b.default && (hit.focused || self.enter_is_free());
        hit.clicked |= mine && self.key(Key::Enter);
        let ring = mine || (hit.focused && self.focus_shown());
        let pressed = self.touching(r);
        b.draw(&mut self.c, r, ring, b.on || pressed);
        if let Some(why) = b.disabled {
            if hit.clicked || hit.held {
                self.say(why);
            }
            return false;
        }
        hit.clicked
    }

    /// A pop-up trigger with its text at `(x, y)`; true when it is used. It
    /// stands in a row of its own behind a label, and the whole row is touched:
    /// it looks like one thing.
    pub fn popup(&mut self, x: i32, y: i32, value: &str) -> bool {
        self.popup_in(x, y, value, &UI, true)
    }

    /// The same in large text, if the owner wants that and `w` pixels are
    /// enough.
    pub fn wide_popup(&mut self, x: i32, y: i32, w: i32, value: &str) -> bool {
        self.popup_in(x, y, value, self.c.face_for(&UI, value, w - 11), true)
    }

    /// The same in the command bar, where others stand beside it.
    pub(super) fn bar_popup(&mut self, x: i32, y: i32, value: &str, font: &'static Font) -> bool {
        self.popup_in(x, y, value, font, false)
    }

    /// `alone`: the whole row is its target.
    fn popup_in(&mut self, x: i32, y: i32, value: &str, font: &'static Font, alone: bool) -> bool {
        let w = font.width(value) + 11;
        let r = Rect::new(x, y, w, 9);
        // The word is small, so the target is as wide as the thumb needs.
        let grow = ((34 - w + 1) / 2).max(4);
        let hit = self.target_in(r, Rect::new(x - grow, y - 13, w + 2 * grow, 34));
        let row = if alone { self.touched(Rect::new(0, y - 8, screen::WIDTH, 28)) } else { Response::default() };
        let on = hit.lit || row.lit;
        if on {
            self.c.round(Rect::new(x - 5, y - 5, w + 9, 19), layout::RADIUS, Ink::Black);
        }
        popup_in(&mut self.c, x, y, value, font, if on { Ink::White } else { Ink::Black });
        hit.clicked || row.clicked
    }

    /// One option of a radio group: a dot, a bold word and a second line.
    /// The whole row is the target.
    pub fn option(&mut self, r: Rect, text: &str, sub: &str, on: bool) -> Response {
        let hit = self.target(r);
        let framed = hit.focused && self.focus_shown();
        draw_option(&mut self.c, r, text, sub, on, framed);
        hit
    }

    /// A slider `w` pixels wide with its knob's top at `y`, for a value in
    /// `0..=max`. Arrows move it by a tenth, a tap jumps, a drag follows.
    /// True when the value changed.
    pub fn slider(&mut self, x: i32, y: i32, w: i32, value: &mut i32, max: i32) -> bool {
        let r = Rect::new(x, y, w, 15);
        let focused = self.focusable(r);
        let area = Ui::reach(r);
        let old = *value;
        let max = max.max(1);
        let at = |px: i32| share(max, px - x - 5, w - 10);
        match self.gesture(area) {
            Some(Gesture::Tap(p)) => *value = at(p.x),
            Some(Gesture::Drag { at: p, .. }) => *value = at(p.x),
            _ => {}
        }
        if self.gesture(area).is_some() {
            self.take();
        }
        if focused {
            let step = (max / 10).max(1);
            if self.key(Key::Left) {
                *value = value.saturating_sub(step);
            } else if self.key(Key::Right) {
                *value = value.saturating_add(step);
            }
        }
        *value = (*value).clamp(0, max);
        let percent = share(100, *value, max) as u8;
        self.c.tell(r, |at| Told::Level { at, percent });
        let knob = x + share(w - 10, *value, max);
        self.c.fill(Rect::new(x, y + 6, w, 2), Ink::Black);
        self.c.fill(Rect::new(x, y + 5, knob - x, 4), Ink::Black);
        let paper = if focused && self.focus_shown() { Ink::Black } else { Ink::White };
        self.c.card(Rect::new(knob, y, 10, 15), 3, 2, Ink::Black, paper);
        *value != old
    }

    /// A row of tabs, 26 pixels high. Arrows and swipes over `page` change
    /// the tab too. True when `on` changed.
    pub fn tabs(&mut self, y: i32, labels: &[&str], on: &mut usize, page: Rect) -> bool {
        let n = labels.len().max(1);
        let w = screen::WIDTH / n as i32;
        let old = *on;
        let bar = Rect::new(0, y, screen::WIDTH, 26);
        self.tabs = Some((self.count(), bar));
        let focused = self.focusable(bar);
        let swipe = match self.gesture(page) {
            Some(Gesture::Drop { swipe: Some(d @ (Dir::Left | Dir::Right)), .. }) => Some(d),
            _ => None,
        };
        if swipe.is_some() {
            self.take();
        }
        if swipe == Some(Dir::Left) || (focused && self.key(Key::Right)) {
            *on = (*on + 1).min(n - 1);
        } else if swipe == Some(Dir::Right) || (focused && self.key(Key::Left)) {
            *on = on.saturating_sub(1);
        }
        for i in 0..labels.len() {
            let x = i as i32 * w;
            let r = Rect::new(x, y, if i + 1 == n { screen::WIDTH - x } else { w }, 26);
            if self.touched(Ui::reach(r)).clicked {
                *on = i;
            }
        }
        // All of them in one size, also where another language has long words.
        let fits = labels.iter().all(|l| UI_BOLD.width(l) <= w - 2);
        let [plain, bold] = if fits { [&UI, &UI_BOLD] } else { [&SMALL, &SMALL_BOLD] };
        for (i, label) in labels.iter().enumerate() {
            let x = i as i32 * w;
            let r = Rect::new(x, y, if i + 1 == n { screen::WIDTH - x } else { w }, 26);
            let (font, ink) = if i == *on { (bold, Ink::White) } else { (plain, Ink::Black) };
            if i == *on {
                self.c.fill(r, Ink::Black);
            }
            self.c.label_centre(x + r.w / 2, y + 8, r.w - 6, label, font, ink);
            if i == *on && focused && self.focus_shown() {
                self.c.dots(x + 8, y + 21, r.w - 16, Ink::White);
            }
        }
        self.c.hline(0, y + 25, screen::WIDTH);
        *on != old
    }

    /// A section head with its line; returns the `y` below it.
    pub fn section(&mut self, y: i32, name: &str) -> i32 {
        let end = self.c.label(8, y + 5, 200, name, &SMALL_BOLD, Ink::Black);
        self.c.hline(end + 6, y + 9, screen::WIDTH - 14 - end);
        y + 20
    }

    /// The keys that a shell needs and the keyboard lacks, in place of the
    /// command bar. Returns the key used; Ctrl is for the caller to keep,
    /// and drawn black while `ctrl` is on.
    pub fn key_strip(&mut self, ctrl: bool) -> Option<StripKey> {
        use StripKey::{Ctrl, Press};
        const KEYS: [(&str, StripKey); 7] = [
            ("Esc", Press(Key::Escape)),
            ("Tab", Press(Key::Tab)),
            ("Ctrl", Ctrl),
            ("←", Press(Key::Left)),
            ("↓", Press(Key::Down)),
            ("↑", Press(Key::Up)),
            ("→", Press(Key::Right)),
        ];
        let (w, bar) = (self.screen().w, self.bar_top());
        self.c.fill(Rect::new(0, bar, w, layout::COMMAND_BAR), Ink::White);
        self.c.hline(0, bar, w);
        let (mut x, mut used) = ((w - screen::WIDTH) / 2 + 3, None);
        for (word, key) in KEYS {
            let w = if word.is_ascii() { 40 } else { 27 };
            let r = Rect::new(x, bar + 5, w, 26);
            // Not part of the focus: arrows belong to the terminal.
            let hit = self.touched(Ui::reach(r));
            let (ink, paper) =
                if (ctrl && key == Ctrl) || hit.lit { (Ink::White, Ink::Black) } else { (Ink::Black, Ink::White) };
            self.c.card(r, layout::RADIUS, 1, Ink::Black, paper);
            // Whoever listens has these on the keyboard.
            let face = self.c.face_for(&UI, word, w - 6);
            self.c.quiet_text(x + (w - face.width(word)) / 2, bar + 13 - (face.cap - UI.cap) / 2, word, face, ink);
            if hit.clicked {
                used = Some(key);
            }
            x += w + 1;
        }
        used
    }

    /// The signs that code is full of, by touch, and one more key with a
    /// picture and a name, in place of the command bar.
    pub fn code_strip(&mut self, last: &'static Image, name: &str) -> Option<CodeKey> {
        const KEYS: [&str; 7] = ["{}", "()", "[]", "||", "\"\"", ";", ":"];
        const STEP: i32 = crate::tokens::code::STRIP_KEY;
        let (w, bar) = (self.screen().w, self.bar_top());
        self.c.fill(Rect::new(0, bar, w, layout::COMMAND_BAR), Ink::White);
        self.c.hline(0, bar, w);
        let (mut x, mut used) = ((w - screen::WIDTH) / 2 + 3, None);
        for key in KEYS {
            let r = Rect::new(x, bar + 5, STEP - 1, 26);
            // Not part of the focus: arrows belong to the text.
            let hit = self.touched(Ui::reach(r));
            let (ink, paper) = if hit.lit { (Ink::White, Ink::Black) } else { (Ink::Black, Ink::White) };
            self.c.card(r, layout::RADIUS, 1, Ink::Black, paper);
            // The two quotes stand apart, or they look like one sign.
            let (step, shift) = if key == "\"\"" { (12, 2) } else { (8, 0) };
            for j in 0..key.len() {
                let at = x + 14 - 4 * key.len() as i32 + step * j as i32 - shift;
                self.c.quiet_text(at, bar + 10, &key[j..=j], &TERM8, ink);
            }
            if hit.clicked {
                used = Some(CodeKey::Pair(key));
            } else if hit.held {
                used = Some(CodeKey::Close(&key[key.len() - 1..]));
            }
            x += STEP;
        }
        let r = Rect::new(x + 1, bar + 5, 37, 26);
        let hit = self.touched(Ui::reach(r));
        Button::only(last, name).draw(&mut self.c, r, false, hit.lit);
        if hit.clicked { Some(CodeKey::Last) } else { used }
    }

    /// Something is empty, missing or failed: a picture, a heading, one
    /// sentence a line and one action. True when the action is used.
    pub fn empty(&mut self, im: &Image, head: &str, lines: &str, action: Option<&str>) -> bool {
        let mid = screen::WIDTH / 2;
        self.c.image(mid - im.w / 2, 62, im, Ink::Black);
        self.c.text_centre(mid, 142, head, &crate::font::HEAD, Ink::Black);
        let mut y = 168;
        let wide = screen::WIDTH - 2 * layout::MARGIN;
        let room = self.bar_top() - y - if action.is_some() { 48 } else { 4 };
        // Sentences that need two lines each read better as one paragraph.
        let mut joined: Str<160> = Str::new();
        let fits = || LARGE.lines(lines, wide).count() == UI.lines(lines, wide).count();
        if self.c.is_large() && lines.len() <= 160 && !fits() {
            for l in lines.lines() {
                // A new sentence after one without a full stop: that one goes
                // on from the heading, and stays by itself.
                let alone = !joined.ends_with('.') && l.starts_with(char::is_uppercase);
                if !joined.is_empty() {
                    joined.push(if alone { '\n' } else { ' ' });
                }
                joined.push_str(l);
            }
        }
        let whole = if joined.is_empty() { lines } else { &joined };
        let large = self.c.is_large() && 23 * LARGE.lines(whole, wide).count() as i32 <= room;
        let (font, lead, lines) = if large { (&LARGE, 23, whole) } else { (&UI, 18, lines) };
        for (i, line) in font.lines(lines, wide).enumerate() {
            self.c.one_line(mid - font.width(line) / 2, y, line, font, Ink::Black, i > 0);
            y += lead;
        }
        let Some(action) = action else { return false };
        let w = (UI.width(action) + 34).max(90);
        self.button(Rect::new(mid - w / 2, y + 14, w, 30), Button::new(action).enter())
    }
}
