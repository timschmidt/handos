//! Text that is being edited: one line, or a page.

use crate::Told;
use crate::edit::{self, Edit, Move, column};
use crate::font::{Font, UI};
use crate::geom::{Point, Rect};
use crate::keys::{Key, Mode, Press};
use crate::string::{Str, TextBuf};
use crate::tools::{Refused, TextTools};
use crate::touch::Gesture;
use crate::ui::{TextNews, Ui};
use crate::{Canvas, Ink};

/// The looks of a text page.
#[derive(Clone, Copy, Debug)]
pub struct Page {
    pub font: &'static Font,
    /// The first paragraph is a title in this face.
    pub title: &'static Font,
    /// From one line to the next.
    pub lead: i32,
    /// Dotted lines to write on.
    pub ruled: bool,
}

impl Page {
    /// The same in large text, unless its face has a size of its own.
    #[must_use]
    pub fn larger(&self) -> Self {
        let font = self.font.larger();
        let more = if core::ptr::eq(font, self.font) { 0 } else { 5 };
        Self { font, title: self.title.larger(), lead: self.lead + more, ..*self }
    }

    /// From the top of the capitals to the ruled line below them.
    fn rule(&self) -> i32 {
        // Below what hangs down from the letters.
        self.font.cap + if self.font.cap > UI.cap { 4 } else { 3 }
    }

    fn font(&self, text: &str, at: usize) -> &'static Font {
        if text.get(..at).unwrap_or("").contains('\n') { self.font } else { self.title }
    }

    fn after(&self, text: &str, w: i32, start: usize) -> Option<usize> {
        edit::line_after(text, self.font(text, start), w, start).map(|l| l.start)
    }

    fn before(&self, text: &str, w: i32, start: usize) -> Option<usize> {
        edit::line_before(text, self.font(text, start.saturating_sub(1)), w, start).map(|l| l.start)
    }
}

/// From the top of a page to the first capitals.
const FIRST: i32 = 10;

/// The caret's room above and below the capitals.
const CARET_UP: i32 = 3;

/// Letters with their accents, in the order in which [`Key::Accent`] goes
/// through them: first what German and French need.
const ACCENTS: [&str; 11] =
    ["aäàâáãåæ", "cçćč", "eéèêë", "iîïíì", "lł", "nñń", "oöôœóòõø", "sßśš", "uüùûú", "yÿý", "zžźż"];

/// The next one after `c`, which may have an accent already; after the last
/// comes the plain letter again.
fn next_accent(c: char) -> Option<char> {
    let small = c.to_lowercase().next()?;
    let row = ACCENTS.iter().find(|r| r.contains(small))?;
    let after = row.chars().cycle().skip_while(|x| *x != small).skip(1);
    if small == c {
        return after.take(1).next();
    }
    // ß has no capital letter that is one sign.
    after.take(row.chars().count()).find_map(|x| x.to_uppercase().next().filter(|_| x.to_uppercase().count() == 1))
}

/// Replaces the selection by `s`, with a way back if there are tools.
fn replace(tools: Option<&mut TextTools>, st: &mut Edit, buf: &mut dyn TextBuf, s: &str) -> Option<TextNews> {
    let done = match tools {
        Some(t) => t.replace(st, buf, s),
        None if st.insert(buf, s) => Ok(()),
        None => Err(Refused::NoRoom),
    };
    done.err().map(TextNews::Refused)
}

/// Copy, cut, paste, undo and select all, by their letters. `None` if it is
/// another letter.
fn text_command(t: &mut TextTools, st: &mut Edit, buf: &mut dyn TextBuf, letter: char) -> Option<Option<TextNews>> {
    st.settle(buf.text());
    let sel = st.selection();
    Some(match letter.to_ascii_uppercase() {
        'C' => {
            let range = if sel.is_empty() { 0..buf.text().len() } else { sel };
            let part = buf.text().get(range).unwrap_or("");
            Some(t.copy(part).map_or_else(TextNews::Refused, |()| TextNews::Copied))
        }
        'X' if sel.is_empty() => Some(TextNews::NothingSelected),
        'X' => match t.copy(buf.text().get(sel).unwrap_or("")) {
            Ok(()) => replace(Some(t), st, buf, ""),
            Err(e) => Some(TextNews::Refused(e)),
        },
        'V' => {
            let clip = t.clip;
            replace(Some(t), st, buf, &clip)
        }
        'Z' => (!t.undo(st, buf)).then_some(TextNews::NothingToUndo),
        'A' => {
            st.select_all(buf.text());
            None
        }
        _ => return None,
    })
}

/// Draws the part of `line` that is selected in reverse, and the caret.
#[allow(clippy::too_many_arguments)]
fn draw_marks(c: &mut Canvas<'_>, line: &str, start: usize, st: &Edit, font: &Font, x: i32, y: i32, caret: bool) {
    let at = |byte: usize| x + font.width(line.get(..byte.saturating_sub(start).min(line.len())).unwrap_or(line));
    let sel = st.selection();
    let end = start + line.len();
    let high = font.cap + 2 * CARET_UP;
    if sel.start < sel.end && sel.start <= end && sel.end >= start {
        let (l, r) = (at(sel.start), at(sel.end));
        c.invert(Rect::new(l, y - CARET_UP, r - l, high));
    } else if caret && (start..=end).contains(&st.caret()) {
        // Behind the last letter there is a pixel to spare; between two
        // letters the caret stands on the gap.
        let x = at(st.caret()) + if st.caret() == end { 1 } else { -1 };
        c.fill(Rect::new(x, y - CARET_UP, 2, high), Ink::Black);
    }
}

impl Ui<'_> {
    /// Handles the keys that every text shares. False if the key is not one.
    fn edit_key(&mut self, st: &mut Edit, buf: &mut dyn TextBuf, p: Press, mode: Mode) -> bool {
        let mut tools = self.tools.as_deref_mut();
        let mut news = None;
        if st.secret {
            // Only pasting: a copy or an undo step would outlive the field.
            match p.key {
                Key::Command('V' | 'v') => {
                    let mut clip = tools.map_or(Str::new(), |t| t.clip);
                    if let Some(n) = replace(None, st, buf, &clip) {
                        self.text_news(n);
                    }
                    clip.wipe();
                    return true;
                }
                Key::Command(c) if !"Aa".contains(c) => return "CcXxZz".contains(c),
                Key::Command(_) => {}
                _ => tools = None,
            }
        }
        let used = match p.key {
            Key::Char(c) if mode != Mode::Number || c.is_ascii_digit() || "+-.,:#*".contains(c) => {
                news = replace(tools, st, buf, c.encode_utf8(&mut [0; 4]));
                true
            }
            // Letters that do not belong into a number are swallowed.
            Key::Char(_) => true,
            Key::Backspace => {
                st.settle(buf.text());
                if st.selection().is_empty() {
                    st.go(buf.text(), Move::Left, true);
                }
                // On an empty field Backspace means back, unless it is still
                // held down from deleting.
                if st.selection().is_empty() {
                    !buf.text().is_empty() || p.repeat
                } else {
                    news = replace(tools, st, buf, "");
                    true
                }
            }
            Key::Accent => {
                st.settle(buf.text());
                let before = buf.text().get(..st.caret()).and_then(|t| t.chars().next_back());
                let accent = before.and_then(next_accent).filter(|_| st.selection().is_empty());
                if accent.is_some() {
                    st.go(buf.text(), Move::Left, true);
                }
                news = replace(tools, st, buf, accent.unwrap_or(' ').encode_utf8(&mut [0; 4]));
                true
            }
            // At the end of the text it does nothing, and leads nowhere.
            Key::Delete => {
                st.settle(buf.text());
                if st.selection().is_empty() {
                    st.go(buf.text(), Move::Right, true);
                }
                if !st.selection().is_empty() {
                    news = replace(tools, st, buf, "");
                }
                true
            }
            Key::Left | Key::Right => {
                let before = (st.caret(), st.selection());
                st.go(buf.text(), if p.key == Key::Left { Move::Left } else { Move::Right }, p.shift);
                // At the end of the text an arrow leads out of the field.
                before != (st.caret(), st.selection())
            }
            Key::LineStart | Key::LineEnd => {
                st.go(buf.text(), if p.key == Key::LineStart { Move::LineStart } else { Move::LineEnd }, p.shift);
                true
            }
            Key::Command(c) => match tools.and_then(|t| text_command(t, st, buf, c)) {
                Some(n) => {
                    news = n;
                    true
                }
                None => false,
            },
            _ => false,
        };
        if let Some(n) = news {
            self.text_news(n);
        }
        used
    }

    /// Selecting with a finger: a tap puts the caret at `under`, a hold
    /// selects the word, moving on extends it, and lifting offers the menu.
    /// False if the gesture is something else.
    fn edit_touch(&mut self, st: &mut Edit, text: &str, g: Gesture, under: impl Fn(&Edit, Point) -> usize) -> bool {
        match g {
            Gesture::Tap(p) => st.set(under(st, p), false),
            Gesture::Hold(p) => {
                st.select_word(text, under(st, p));
                st.held = true;
            }
            Gesture::Drag { at, held: true, .. } => st.set(under(st, at), true),
            Gesture::Lift(_) | Gesture::Drop { .. } if core::mem::take(&mut st.held) => {
                self.text_news(TextNews::Menu);
            }
            _ => return false,
        }
        true
    }

    /// A field for one line of text. True when the text changed.
    ///
    /// Enter, Up and Down are left for others: the default button, the list
    /// of results.
    pub fn field(&mut self, r: Rect, st: &mut Edit, buf: &mut dyn TextBuf, hint: &str) -> bool {
        self.field_for(Mode::Text, r, st, buf, hint)
    }

    /// A field for a password. It is seen while it is typed: the keyboard is
    /// small. But it can be pasted only, not copied, cut or undone. Whoever
    /// owns `buf` wipes it.
    pub fn secret_field(&mut self, r: Rect, st: &mut Edit, buf: &mut dyn TextBuf, hint: &str) -> bool {
        st.secret = true;
        self.field_for(Mode::Text, r, st, buf, hint)
    }

    /// A field for digits, whose keys need no `alt`.
    pub fn number_field(&mut self, r: Rect, st: &mut Edit, buf: &mut dyn TextBuf, hint: &str) -> bool {
        self.field_for(Mode::Number, r, st, buf, hint)
    }

    /// The same for a PIN.
    pub fn secret_number_field(&mut self, r: Rect, st: &mut Edit, buf: &mut dyn TextBuf, hint: &str) -> bool {
        st.secret = true;
        self.field_for(Mode::Number, r, st, buf, hint)
    }

    /// Whoever empties a field presses Backspace once more than needed. Shortly
    /// after the last letter that does not lead back.
    fn one_too_many(&mut self, p: Press, used: bool) {
        const SOON_MS: u64 = 800;
        if p.key != Key::Backspace {
            self.st.erased = None;
        } else if used || self.st.erased.is_some_and(|t| self.now.saturating_sub(t) < SOON_MS) {
            self.st.erased = Some(self.now);
            self.take();
        }
    }

    fn field_for(&mut self, mode: Mode, r: Rect, st: &mut Edit, buf: &mut dyn TextBuf, hint: &str) -> bool {
        let mut focused = self.focusable(r);
        let font = self.c.face(&UI);
        let (x, y, w) = (r.x + 7, r.y + (r.h - font.cap) / 2, r.w - 14);
        st.settle(buf.text());
        if core::mem::replace(&mut st.large, self.c.is_large()) != self.c.is_large() {
            st.follow = true;
        }
        let mut changed = false;
        if focused {
            self.set_mode(mode);
            if let Some(p) = self.press() {
                if self.edit_key(st, buf, p, mode) {
                    self.take();
                    self.caret_moved();
                    changed =
                        matches!(p.key, Key::Char(_) | Key::Accent | Key::Backspace | Key::Delete | Key::Command(_));
                }
                self.one_too_many(p, changed);
            }
        }
        let under = |st: &Edit, p: Point| {
            let shown = buf.text().get(st.top..).unwrap_or("");
            st.top + column(shown, font, p.x - x)
        };
        if let Some(g) = self.gesture(Ui::reach(r)) {
            self.edit_touch(st, buf.text(), g, under);
            self.take();
            self.focus_here();
            self.caret_moved();
            focused = true;
        }

        // Keep the caret in sight, showing as much before it as fits.
        let text = buf.text();
        if !focused {
            st.top = 0;
        } else if core::mem::take(&mut st.follow) {
            st.top = st.top.min(st.caret());
            while font.width(text.get(st.top..st.caret()).unwrap_or("")) > w {
                st.top += text.get(st.top..).and_then(|t| t.chars().next()).map_or(1, char::len_utf8);
            }
            if font.width(text) <= w {
                st.top = 0;
            }
        }

        self.c.card(r, 3, if focused { 2 } else { 1 }, Ink::Black, Ink::White);
        if focused {
            self.c.tell(r, Told::Field);
        }
        if text.is_empty() {
            // The caret stands before it, not on it.
            self.hint(x, y, r.right() - 3 - x, w - 4, hint);
        } else if focused {
            let shown = text.get(st.top..).unwrap_or("");
            let secret = st.secret;
            if secret {
                self.c.tell_hidden(r.inset(2), text, false);
            }
            self.c.clipped(Rect::new(x - 1, r.y, w + 4, r.h), |c| {
                // Whoever stands beside the owner hears a screen reader too.
                if secret { c.quiet_text(x, y, shown, font, Ink::Black) } else { c.text(x, y, shown, font, Ink::Black) }
            });
        } else if st.secret {
            self.c.tell_hidden(r.inset(2), text, false);
            self.c.quiet_fit(x, y, w, text, font, Ink::Black);
        } else {
            self.c.label(x, r.y + (r.h - UI.cap) / 2, w, text, &UI, Ink::Black);
        }
        if focused {
            let caret = self.caret_shown();
            let shown = text.get(st.top..).unwrap_or("");
            let clip = Rect::new(x - 3, r.y, w + 6, r.h);
            self.c.clipped(clip, |c| draw_marks(c, shown, st.top, st, font, x, y, caret));
        }
        changed
    }

    /// What an empty field is for, in grey, behind the caret. `y` is that of
    /// what will be typed.
    fn hint(&mut self, x: i32, y: i32, wide: i32, w: i32, hint: &str) {
        let cap = self.c.face(&UI).cap;
        self.c.label(x + 4, y + (cap - UI.cap) / 2, w, hint, &UI, Ink::Black);
        self.c.fade(Rect::new(x, y - 2, wide, cap + 6));
    }

    /// A field in which Enter makes a new line. `r` is its place with one line
    /// of text; with more it grows upwards, up to `most` lines. Returns the
    /// row where its frame begins.
    pub fn tall_field(&mut self, r: Rect, most: i32, st: &mut Edit, buf: &mut dyn TextBuf, hint: &str) -> i32 {
        static LOOK: Page = Page { font: &UI, title: &UI, lead: 15, ruled: false };
        let look = if self.c.is_large() { LOOK.larger() } else { LOOK };
        let (font, w) = (look.font, r.w - 14);
        let rows = |text: &str| font.lines(text, w).take(most.max(1) as usize).count().max(1) as i32;
        let place = |rows: i32| {
            let up = (rows - 1) * look.lead;
            Rect::new(r.x, r.y - up, r.w, r.h + up)
        };
        // Where the text begins: 7 pixels in, and in the middle of one line.
        let inside = |f: Rect| Rect::new(f.x - 1, f.y + (r.h - font.cap) / 2 - FIRST, w + 16, f.h);
        let lines = rows(buf.text());
        if font.lines(buf.text(), w).nth(most.max(1) as usize).is_none() {
            // The field has grown with the text, so that all of it is seen,
            // also after a key for which it was still too small.
            st.top = 0;
        }
        let frame = place(lines);
        let focused = self.focusable(frame);
        self.c.card(frame, 3, if focused { 2 } else { 1 }, Ink::Black, Ink::White);
        if buf.text().is_empty() {
            let (x, y) = (r.x + 7, r.y + (r.h - font.cap) / 2);
            self.hint(x, y, r.right() - 3 - x, w - 4, hint);
        }
        self.text_lines((frame, focused), inside(frame), lines, st, buf, &look);
        place(rows(buf.text())).y
    }

    /// A page of text that is written on directly. True when the text
    /// changed.
    pub fn page(&mut self, area: Rect, st: &mut Edit, buf: &mut dyn TextBuf, look: &Page) -> bool {
        let look = if self.c.is_large() { look.larger() } else { *look };
        let lines = ((area.h - FIRST - look.rule()) / look.lead + 1).max(1);
        let focused = self.focusable(area);
        self.text_lines((area, focused), area, lines, st, buf, &look)
    }

    /// The same for a text that a screen reader says only when asked. It can be
    /// copied like any other.
    pub fn secret_page(&mut self, area: Rect, st: &mut Edit, buf: &mut dyn TextBuf, look: &Page) -> bool {
        st.unsaid = true;
        self.page(area, st, buf, look)
    }

    /// The common part: text in `area`, touched in `r`.
    fn text_lines(
        &mut self,
        (r, mut focused): (Rect, bool),
        area: Rect,
        lines: i32,
        st: &mut Edit,
        buf: &mut dyn TextBuf,
        look: &Page,
    ) -> bool {
        let (x, w) = (area.x + 8, area.w - 16);
        st.settle(buf.text());
        if core::mem::replace(&mut st.large, self.c.is_large()) != self.c.is_large() {
            // Other lines: the one that begins with, or before, what was first.
            st.top = edit::line_of(buf.text(), look.font(buf.text(), st.top), w, st.top).start;
        }
        let mut changed = false;
        if focused {
            self.set_mode(Mode::Text);
            self.claim_enter();
            if let Some(p) = self.press() {
                let used = match p.key {
                    Key::Enter => {
                        if let Some(n) = replace(self.tools.as_deref_mut(), st, buf, "\n") {
                            self.text_news(n);
                        }
                        true
                    }
                    Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                        let n = match p.key {
                            Key::Up => -1,
                            Key::Down => 1,
                            Key::PageUp => 1 - lines,
                            _ => lines - 1,
                        };
                        let font = look.font(buf.text(), st.caret());
                        st.go_lines(buf.text(), font, w, n, p.shift)
                    }
                    _ => self.edit_key(st, buf, p, Mode::Text),
                };
                if used {
                    self.take();
                    self.caret_moved();
                    changed = matches!(
                        p.key,
                        Key::Char(_) | Key::Accent | Key::Enter | Key::Backspace | Key::Delete | Key::Command(_)
                    );
                }
                self.one_too_many(p, changed);
            }
        }
        let text = buf.text();
        let under = |st: &Edit, p: Point| {
            let mut start = st.top;
            for _ in 0..(p.y - area.y - FIRST + look.lead / 2) / look.lead {
                start = look.after(text, w, start).unwrap_or(start);
            }
            let font = look.font(text, start);
            let line = text.get(edit::line_of(text, font, w, start)).unwrap_or("");
            start + column(line, font, p.x - x)
        };
        let gesture = self.gesture(Ui::reach(r));
        // Nothing but a selection follows the finger: then this is a page.
        let turn = if self.is_calm() && !st.held { self.pulled(Ui::reach(r), Some(lines - 1)) } else { None };
        for _ in 0..turn.map_or(0, |p| p.1.abs()) {
            let next =
                if turn.is_some_and(|p| p.1 > 0) { look.before(text, w, st.top) } else { look.after(text, w, st.top) };
            st.top = next.unwrap_or(st.top);
        }
        if matches!(gesture, Some(Gesture::Tap(_) | Gesture::Hold(_))) {
            self.focus_here();
            focused = true;
        }
        match gesture {
            Some(g) if self.edit_touch(st, text, g, under) => {}
            Some(Gesture::Drag { .. }) if self.is_calm() => {}
            // The page moves by lines: one for each line the finger passes.
            Some(Gesture::Drag { from, at, dy, .. }) => {
                let passed = |y: i32| (y - from.y).div_euclid(look.lead);
                for _ in passed(at.y - dy)..passed(at.y) {
                    st.top = look.before(text, w, st.top).unwrap_or(st.top);
                }
                for _ in passed(at.y)..passed(at.y - dy) {
                    st.top = look.after(text, w, st.top).unwrap_or(st.top);
                }
            }
            _ => {}
        }
        if gesture.is_some() {
            self.take();
            self.caret_moved();
        }
        if core::mem::take(&mut st.follow) {
            // The caret's line comes into sight at the nearer edge.
            let line = edit::line_of(text, look.font(text, st.caret()), w, st.caret()).start;
            if line < st.top {
                st.top = line;
            } else {
                let mut first = line;
                for _ in 1..lines {
                    first = look.before(text, w, first).unwrap_or(first);
                }
                st.top = st.top.max(first);
            }
        }
        if !self.drawing() {
            return changed;
        }

        if focused {
            self.c.tell(area, Told::Field);
        }
        if st.unsaid {
            self.c.tell_hidden(area.inset(2), text, false);
        }
        let caret = focused && self.caret_shown();
        // On a page, what a search has found shows while its line is typed in.
        let marks = focused || r == area && !st.selection().is_empty();
        let mut start = Some(st.top);
        for i in 0..lines {
            let y = area.y + FIRST + i * look.lead;
            if look.ruled {
                self.c.dots(x, y + look.rule(), w, Ink::Black);
            }
            let Some(s) = start else { continue };
            let font = look.font(text, s);
            let line = text.get(edit::line_of(text, font, w, s)).unwrap_or("");
            // A line that begins in the middle of a paragraph goes on with it.
            let goes_on = i > 0 && !text.get(..s).unwrap_or("").ends_with('\n');
            if st.unsaid {
                self.c.quiet_text(x, y, line, font, Ink::Black);
            } else {
                self.c.one_line(x, y, line, font, Ink::Black, goes_on);
            }
            if marks {
                draw_marks(&mut self.c, line, s, st, font, x, y, caret);
            }
            start = look.after(text, w, s);
        }
        changed
    }
}
