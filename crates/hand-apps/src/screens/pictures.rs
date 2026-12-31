//! `73b-pictures` and `73-pictures`.

use super::Id;
use super::parts::{Chosen, over};
use crate::screen::{Cx, Message, Nav, Resume, Screen};
use crate::services::{DateTime, Listing, Moment, PICTURE, THUMB};
use hand_ui::font::{SMALL, UI};
use hand_ui::{Button, CONTENT, Dir, Gesture, Ink, Key, Menu, Rect, Str, Ui, draw_scrollbar, icons, text};

const ACROSS: usize = 3;
const ROWS: usize = 3;
const CELL_W: i32 = 77;
const CELL_H: i32 = 86;

#[derive(Default)]
pub struct Pictures {
    sel: usize,
    /// The first row shown.
    top: usize,
    chosen: Chosen<(Str<48>, Moment)>,
}

/// By which a picture is known again.
fn name(cx: &Cx<'_>, i: usize) -> Option<(Str<48>, Moment)> {
    cx.sys.picture(i).map(|p| (p.name, p.at))
}

/// Into the trash with the `i`th.
fn delete(cx: &mut Cx<'_>, i: usize) {
    if cx.sys.picture(i).is_some() {
        let id = cx.sys.trash_picture(i);
        cx.toast_file(cx.s.picture_deleted, id);
    }
}

impl Screen for Pictures {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        cx.sys.look_for_pictures();
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.pictures);
        let count = cx.sys.pictures();
        let rows = count.div_ceil(ACROSS);
        let last = count.saturating_sub(1);
        if let Some(i) = self.chosen.find(self.sel, count, |i| name(cx, i)) {
            self.top = (self.top + i / ACROSS).saturating_sub(self.sel / ACROSS);
            self.sel = i;
        }
        let mut open = ui.key(Key::Enter);
        for (k, to) in [
            (Key::Left, self.sel.saturating_sub(1)),
            (Key::Right, self.sel + 1),
            (Key::Up, if self.sel < ACROSS { self.sel } else { self.sel - ACROSS }),
            (Key::Down, if self.sel / ACROSS + 1 < rows { self.sel + ACROSS } else { self.sel }),
            (Key::PageDown, self.sel + ACROSS * ROWS),
            (Key::PageUp, self.sel.saturating_sub(ACROSS * ROWS)),
        ] {
            if ui.key(k) {
                self.sel = to;
                self.top = self.top.clamp((to.min(last) / ACROSS + 1).saturating_sub(ROWS), to.min(last) / ACROSS);
            }
        }
        self.sel = self.sel.min(last);
        match ui.swipe(CONTENT) {
            Some(Dir::Up) => self.top += ROWS - 1,
            Some(Dir::Down) => self.top = self.top.saturating_sub(ROWS - 1),
            _ => {}
        }
        self.top = self.top.min(rows.saturating_sub(ROWS));
        if count == 0 {
            match cx.sys.picture_list() {
                Listing::Ready => ui.empty(&icons::APP_PICTURES, s.no_pictures, s.no_pictures_why, None),
                Listing::Looking(n) => {
                    ui.empty(&icons::APP_PICTURES, s.looking_for_pictures, &s.count(n.into(), s.pictures_found), None)
                }
                Listing::NoCard => ui.empty(&icons::CARD_64, s.no_card, s.no_pictures_card, None),
            };
        }
        for i in (self.top * ACROSS..count).take(ACROSS * ROWS) {
            let k = (i - self.top * ACROSS) as i32;
            let (x, y) = (6 + k % 3 * CELL_W, CONTENT.y + 6 + k / 3 * CELL_H);
            if ui.touched(Rect::new(x - 1, y - 3, CELL_W, CELL_H)).clicked {
                (self.sel, open) = (i, true);
            }
            if ui.drawing() {
                for v in 0..THUMB {
                    for (w, bits) in cx.sys.thumb_row(i, v).into_iter().enumerate() {
                        ui.c.bits(x + w as i32 * 32, y + v, bits, u32::MAX);
                    }
                }
            }
            if i == self.sel && ui.focus_shown() {
                ui.c.frame(Rect::new(x - 3, y - 3, 80, 80), 2, Ink::Black);
            }
            let name = cx.sys.picture(i).unwrap_or_default().name;
            ui.c.text_centre(x + 37, y + 77, SMALL.fit(&name, 74).0, &SMALL, Ink::Black);
        }
        self.chosen.note(name(cx, self.sel));
        if rows > ROWS {
            draw_scrollbar(&mut ui.c, CONTENT, self.top as i32, ROWS as i32, rows as i32);
        }
        let mut bar = ui.bar();
        open |= bar.left(over(s, count, s.open));
        if bar.left(over(s, count, Button::only(&icons::TRASH, s.delete))) {
            delete(cx, self.sel);
        }
        if cx.planned() {
            _ = bar.pop(s.card);
        }
        if open && count > 0 { Nav::Go(Id::Picture, self.sel as u32) } else { Nav::Stay }
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        if cx.sys.picture(self.sel).is_some() {
            m.item(cx.s.open, 'O', 0).group().item(cx.s.delete, 'T', 1);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(0) => return Nav::Go(Id::Picture, self.sel as u32),
            Message::Command(_) => delete(cx, self.sel),
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        Resume([self.sel as u32, self.top as u32, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.sel, self.top) = (r.0[0] as usize, r.0[1] as usize);
    }
}

const AREA: Rect = Rect::new(0, CONTENT.y, PICTURE.0, PICTURE.1);

/// Argument of [`Picture`]: the one that was chosen in Files.
pub const ASKED: u32 = u32::MAX;

/// One picture. Argument: its place in the list, or [`ASKED`].
#[derive(Default)]
pub struct Picture {
    i: usize,
    chosen: Chosen<(Str<48>, Moment)>,
}

impl Screen for Picture {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.i = arg as usize;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        if self.i == ASKED as usize {
            let Some(i) = cx.sys.asked_picture() else {
                ui.title_back(s.pictures);
                ui.empty(&icons::APP_PICTURES, s.opening_picture, "", None);
                return Nav::Stay;
            };
            self.i = i;
        }
        let count = cx.sys.pictures();
        self.i = self.chosen.find(self.i, count, |i| name(cx, i)).unwrap_or(self.i).min(count.saturating_sub(1));
        let p = cx.sys.picture(self.i).unwrap_or_default();
        ui.title_back(&p.name);
        let shown = cx.sys.picture_shown(self.i);
        if shown != Some(true) {
            let text = if shown.is_none() { s.opening_picture } else { s.bad_picture };
            ui.c.text_centre(AREA.w / 2, AREA.y + AREA.h / 2 - 8, text, &UI, Ink::Black);
        } else if ui.drawing() {
            for y in 0..AREA.h {
                for (w, bits) in cx.sys.picture_row(self.i, y).into_iter().enumerate() {
                    ui.c.bits(w as i32 * 32, AREA.y + y, bits, u32::MAX);
                }
            }
        }
        let t = DateTime::at(p.at);
        let mut line: Str<64> = text!("{} {} {count}", self.i + 1, s.of);
        if p.at.is_known() {
            let at: Str<40> = text!(" · {} {}, {}", s.day_month(p.at.day), t.year, cx.clock(p.at.minute));
            line.push_str(&at);
        }
        ui.c.text(8, AREA.bottom() + 10, &line, &SMALL, Ink::Black);
        let mut by = match ui.gesture(AREA) {
            Some(Gesture::Drop { swipe: Some(Dir::Left), .. }) => 1,
            Some(Gesture::Drop { swipe: Some(Dir::Right), .. }) => -1,
            _ => 0,
        };
        if by != 0 {
            ui.take();
        } else if ui.key(Key::Right) || ui.key(Key::Char(' ')) {
            by = 1;
        } else if ui.key(Key::Left) {
            by = -1;
        }
        let mut bar = ui.bar();
        if bar.left(Button::only(&icons::BACK, cx.s.previous)) {
            by = -1;
        }
        if bar.left(Button::only(&icons::FORWARD, cx.s.next)) {
            by = 1;
        }
        if bar.left(Button::only(&icons::TRASH, cx.s.delete)) {
            return self.message(cx, Message::Command(0));
        }
        if cx.planned() {
            _ = bar.right(Button::new(s.send).icon(&icons::SHARE));
        }
        self.i = self.i.saturating_add_signed(by).min(count.saturating_sub(1));
        self.chosen.note(name(cx, self.i));
        Nav::Stay
    }

    fn grey_area(&self) -> Option<(Rect, usize)> {
        Some((AREA, self.i))
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        if cx.sys.picture(self.i).is_some() {
            m.item(cx.s.delete, 'T', 0);
        }
    }

    /// The next one takes its place; after the last one comes the list.
    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if matches!(m, Message::Command(_)) {
            delete(cx, self.i);
            if cx.sys.pictures() == 0 {
                return Nav::Back;
            }
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        Resume([self.i as u32, 0, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.i = r.0[0] as usize;
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.sys.picture(self.i).map_or(Str::new(), |p| p.name.as_str().into())
    }
}
