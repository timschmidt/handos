//! Small pieces that several screens share.

use crate::screen::{Cx, Resume};
use hand_ui::font::{NUM26, SMALL_BOLD};
use hand_ui::{Image, Ink, ListState, Menu, Rect, Ui};

/// A label at the left and a pop-up trigger with the present value; 28
/// pixels high. True when it is used.
pub fn pop_row(ui: &mut Ui<'_>, y: i32, label: &str, value: &str) -> bool {
    ui.c.text(8, y + 8, label, &SMALL_BOLD, Ink::Black);
    let used = ui.popup(70, y + 8, value);
    ui.c.dots(8, y + 26, 224, Ink::Black);
    used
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
        Face::Word(s) => ui.c.text_centre(x, r.y + (r.h - 9) / 2, s, &hand_ui::font::UI, ink),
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
