//! Small pieces that several screens share.

use crate::screen::{Cx, Resume};
use crate::services::{Level, Part, Pref};
use crate::strings::Strings;
use hand_ui::font::{NUM26, SMALL, SMALL_BOLD, UI};
use hand_ui::{BAR_TOP, Button, Edit, Image, Ink, Key, ListState, Menu, Rect, Str, Ui, icons};

/// A label at the left and a pop-up trigger with the present value; 28
/// pixels high. True when it is used.
pub fn pop_row(ui: &mut Ui<'_>, y: i32, label: &str, value: &str) -> bool {
    ui.c.label(8, y + 8, 58, label, &SMALL_BOLD, Ink::Black);
    let used = ui.wide_popup(70, y + 8, 162, value);
    ui.c.dots(8, y + 26, 224, Ink::Black);
    used
}

/// A button for what is chosen in a list of `count`: over an empty one it only
/// says why nothing happens.
pub fn over<'b>(s: &Strings, count: usize, b: impl Into<Button<'b>>) -> Button<'b> {
    if count == 0 { b.into().disabled(s.empty_list) } else { b.into() }
}

/// Looks for words in the text above it; it takes the place of the command
/// bar.
#[derive(Default)]
pub struct Finder {
    pub what: Str<32>,
    edit: Edit,
    begun: bool,
}

pub enum FinderEvent {
    /// The next place.
    Next,
    Close,
}

impl Finder {
    pub fn view(&mut self, ui: &mut Ui<'_>, s: &Strings) -> Option<FinderEvent> {
        if !self.begun {
            // From the text above to this line.
            ui.refocus();
            self.begun = true;
        }
        let mut close = false;
        let mut bar = ui.bar();
        let shut = Button::only(&icons::CLOSE, s.close);
        close |= bar.right(shut);
        let next = bar.right(Button::new(s.next).enter());
        let w = 224 - 5 - shut.bar_width() - 5 - Button::new(s.next).bar_width();
        ui.autofocus().field(Rect::new(8, BAR_TOP + 5, w, 26), &mut self.edit, &mut self.what, s.find_what);
        // Backspace in the empty line leaves it.
        close |= (self.what.is_empty() && ui.key(Key::Backspace)) || ui.key(Key::Leave);
        match () {
            () if close => Some(FinderEvent::Close),
            () if next && !self.what.trim().is_empty() => Some(FinderEvent::Next),
            () => None,
        }
    }
}

/// The next place of `what` in a text after byte `from`, and round to its
/// beginning; without regard to case.
pub fn find_after(text: &str, what: &str, from: usize) -> Option<core::ops::Range<usize>> {
    let begins = |at: usize| {
        let mut words = what.chars().flat_map(char::to_lowercase).peekable();
        for (i, c) in text.get(at..)?.char_indices() {
            for l in c.to_lowercase() {
                if words.next_if_eq(&l).is_none() {
                    // It may end within a letter that is two small ones.
                    return words.peek().is_none().then_some(at + i);
                }
            }
            if words.peek().is_none() {
                return Some(at + i + c.len_utf8());
            }
        }
        None
    };
    let places = || text.char_indices().map(|c| c.0);
    let hit = |at| begins(at).map(|end| at..end);
    let from = text.floor_char_boundary(from);
    places().filter(|i| *i >= from).find_map(hit).or_else(|| places().filter(|i| *i < from).find_map(hit))
}

/// What a key of a number pad shows.
pub enum Face<'a> {
    Digit(&'a str),
    Word(&'a str),
    Icon(&'static Image),
}

/// A key of a number pad.
pub fn pad_key(ui: &mut Ui<'_>, r: Rect, face: &Face<'_>) -> bool {
    let hit = ui.target(r);
    let (ink, paper) = if hit.lit { (Ink::White, Ink::Black) } else { (Ink::Black, Ink::White) };
    let round = if matches!(face, Face::Digit(_)) { 5 } else { 4 };
    ui.c.card(r, round, 1, Ink::Black, paper);
    let x = r.x + r.w / 2;
    match face {
        Face::Digit(s) => ui.c.text_centre(x, r.y + 11, s, &NUM26, ink),
        Face::Word(s) => {
            let font = if UI.width(s) > r.w - 8 { &SMALL } else { &UI };
            ui.c.label_centre(x, r.y + (r.h - font.cap) / 2, r.w - 8, s, font, ink);
        }
        Face::Icon(im) => ui.c.image(x - 8, r.y + (r.h - 16) / 2, im, ink),
    }
    hit.clicked
}

/// Place `i` of a number pad three keys wide.
pub fn pad_place(i: usize, y: i32) -> Rect {
    let i = i as i32;
    Rect::new(12 + i % 3 * 74, y + i / 3 * 43, 68, 39)
}

/// Opens a list of choices whose answers start at `base`.
pub fn choose<S: AsRef<str>>(cx: &mut Cx<'_>, base: u16, names: impl IntoIterator<Item = S>, on: Option<usize>) {
    let mut m = Menu::new();
    for (i, name) in names.into_iter().enumerate() {
        m.choice(name.as_ref(), base + i as u16, Some(i) == on);
    }
    cx.choose(m);
}

/// The place in a list, with two more numbers.
pub fn save_list(list: &ListState, a: u32, b: u32) -> Resume {
    let (sel, top) = list.save();
    Resume([sel, top, a, b, 0, 0])
}

pub fn restore_list(r: &Resume) -> ListState {
    ListState::restore((r.0[0], r.0[1]))
}

/// What the chosen row of a list is called: lists are read anew behind the
/// owner's back, and then it may have another number.
pub struct Chosen<K> {
    now: Option<K>,
    /// The one before it, which has gone by itself or was deleted. If it comes
    /// back before the owner chooses another one, it is the chosen one again.
    gone: Option<K>,
}

impl<K> Default for Chosen<K> {
    fn default() -> Self {
        Self { now: None, gone: None }
    }
}

impl<K: PartialEq> Chosen<K> {
    /// Where it is now, first of all at `sel`. `None` if it is gone.
    pub fn find(&mut self, sel: usize, count: usize, name: impl Fn(usize) -> Option<K>) -> Option<usize> {
        let find = |own: &K| core::iter::once(sel).chain(0..count).find(|i| name(*i).as_ref() == Some(own));
        if let Some(i) = self.gone.as_ref().and_then(find) {
            self.now = self.gone.take();
            return Some(i);
        }
        let i = self.now.as_ref().and_then(find);
        if i.is_none() {
            // The row in its place, until the owner goes on from there.
            let next = name(sel.min(count.saturating_sub(1)));
            self.gone = core::mem::replace(&mut self.now, next).or(self.gone.take());
        }
        i
    }

    /// The owner sees this row as the chosen one, if there is any.
    pub fn note(&mut self, name: Option<K>) {
        if name.is_some() && name != self.now {
            if self.now.is_some() {
                self.gone = None;
            }
            self.now = name;
        }
    }
}

/// What the level of the light is of; `None` if nothing shines.
pub fn light_name(cx: &Cx<'_>) -> Option<&'static str> {
    if cx.sys.has(Part::ScreenLight) {
        return Some(cx.s.screen_light);
    }
    cx.sys.has(Part::KeyLight).then_some(cx.s.key_light)
}

pub fn set_level(cx: &mut Cx<'_>, l: Level, v: i32) {
    cx.sys.set_level(l, v);
    // Whoever wants the keys brighter wants them to shine at all.
    if l == Level::ScreenLight && v > 0 && !cx.sys.has(Part::ScreenLight) && cx.sys.pref(Pref::KeyLight) == 0 {
        cx.sys.set_pref(Pref::KeyLight, 1);
    }
}

#[cfg(test)]
mod tests {
    use super::{Chosen, find_after};

    #[test]
    fn words_are_found_round_the_end() {
        let t = "Rope, tarp. ROPE and Äpfel; rope";
        let all = [(0, 0..4), (1, 12..16), (13, 29..33), (30, 0..4), (99, 0..4)];
        for (from, want) in all {
            assert_eq!(find_after(t, "rope", from), Some(want), "{from}");
        }
        assert_eq!(find_after(t, "äPFEL", 25).map(|r| &t[r]), Some("Äpfel"));
        assert_eq!((find_after(t, "ropes", 0), find_after("", "a", 5)), (None, None));
    }

    #[test]
    fn the_chosen_one_is_known_by_its_name() {
        let mut c = Chosen::default();
        // What a screen does: it looks for the row, and then the owner may go
        // so many rows on.
        let mut view = |list: &str, sel: usize, on: usize| {
            let name = |i| list.chars().nth(i);
            let now = (c.find(sel, list.len(), name).unwrap_or(sel) + on).min(list.len().saturating_sub(1));
            c.note(name(now));
            now
        };
        assert_eq!((view("abc", 0, 1), view("xxabc", 1, 0), view("bac", 3, 0)), (1, 3, 0));
        // While the list is read for the first time after a card, there is none.
        assert_eq!((view("", 0, 0), view("ab", 0, 0)), (0, 1));
        // Deleted, others come, and it is brought back.
        assert_eq!((view("acd", 1, 0), view("xacd", 1, 0), view("xabcd", 2, 0)), (1, 2, 2));
        // The owner has gone on since: then that row is the chosen one.
        assert_eq!((view("acd", 1, 1), view("abcd", 2, 0)), (2, 3));
    }
}
