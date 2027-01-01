//! `73b-pictures` and `73-pictures`.

use super::Id;
use super::messages::writable;
use super::parts::{Chosen, choose, over};
use crate::screen::{Cx, Message, Nav, Question, Resume, Screen};
use crate::services::{Chat, DateTime, Feature, Listing, Look, Moment, Net, PICTURE, THUMB};
use hand_ui::font::{SMALL, SMALL_BOLD, UI};
use hand_ui::{
    BAR_TOP, Button, CONTENT, Dir, Extent, Gesture, Ink, Input, Key, Menu, Rect, Str, Told, Ui, draw_scrollbar, icons,
    text,
};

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
            let (first, is_end) = (self.top as i32 * CELL_H, self.top + ROWS >= rows);
            let part = Extent { group: 0, first, row: CELL_H, across: ACROSS as u8, is_top: self.top == 0, is_end };
            let all = Rect::new(0, CONTENT.y + 6, CONTENT.w, ROWS as i32 * CELL_H);
            ui.c.tell(all, |at| Told::View { at, part });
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

/// How near the keys go: a third to a half more at each press.
const STEPS: [u16; 9] = [256, 384, 512, 768, 1024, 1536, 2048, 3072, Look::NEAREST];
/// Dots that an arrow moves a picture by that is larger than the screen.
const STEP: i32 = 80;

/// Commands of the menu, and the question.
const DELETE: u16 = 0;
const NEARER: u16 = 1;
const FARTHER: u16 = 2;
const TURN: u16 = 3;
const TO_LOCK: u16 = 4;
const SEND: u16 = 5;

/// Argument of [`SendPicture`] for the picture in this place, turned so often.
pub const fn to_send(i: usize, turn: u8) -> u32 {
    ((i as u32) << 2) | (turn as u32 % 4)
}

/// To whom a picture can go: the network of the radio is too slow for one. First those of the inbox, then the others
/// whom the owner keeps.
fn receivers<'a>(cx: &'a Cx<'_>) -> impl Iterator<Item = Chat> + 'a {
    let ours = |c: &Chat| c.net == Net::Reticulum;
    let kept = (0..cx.sys.nodes()).filter_map(|i| cx.sys.node(i)).filter(|n| !n.stranger).filter_map(|n| n.chat);
    let others = kept.filter(move |id| writable(cx).all(|c| c.id != *id)).filter_map(|id| cx.sys.chat(id));
    let may = cx.sys.built(Feature::App(Id::SendPicture));
    writable(cx).chain(others).filter(move |c| may && ours(c))
}

/// One picture. Argument: its place in the list, or [`ASKED`].
#[derive(Default)]
pub struct Picture {
    i: usize,
    look: Look,
    /// The zoom when two fingers came down.
    pinch: Option<u16>,
    chosen: Chosen<(Str<48>, Moment)>,
}

impl Picture {
    /// By one step, around the middle.
    fn zoom(&mut self, size: (u32, u32), nearer: bool) {
        let now = self.look.zoom;
        let to = match nearer {
            true => STEPS.into_iter().find(|s| *s > now),
            false => STEPS.into_iter().rev().find(|s| *s < now),
        };
        self.look.zoom_to(to.unwrap_or(now).into(), (PICTURE.0 / 2, PICTURE.1 / 2), size);
    }

    /// Fingers and keys that change how it is looked at.
    fn handle(&mut self, ui: &mut Ui<'_>, size: (u32, u32)) {
        if let Some(Input::Touch(Gesture::PinchEnd | Gesture::Cancel | Gesture::Down(_))) = ui.input() {
            self.pinch = None;
        }
        if let Some(Gesture::Pinch { at, dx, dy, scale }) = ui.gesture(AREA) {
            ui.take();
            let from = u32::from(*self.pinch.get_or_insert(self.look.zoom));
            let mut to = from * scale.clamp(1, 1 << 16) as u32 / 256;
            if ui.is_calm() {
                // Few pictures instead of many.
                to = STEPS.iter().rev().find(|s| u32::from(**s) <= to).map_or(0, |s| u32::from(*s));
            } else {
                self.look.shift(dx, dy, size);
            }
            self.look.zoom_to(to, (at.x - AREA.x, at.y - AREA.y), size);
            return;
        }
        if self.look.is_near() {
            if let Some((dx, dy)) = ui.pulled(AREA, None) {
                self.look.shift(dx, dy, size);
            }
            for (k, dx, dy) in [(Key::Left, STEP, 0), (Key::Right, -STEP, 0), (Key::Up, 0, STEP), (Key::Down, 0, -STEP)]
            {
                if ui.key(k) {
                    self.look.shift(dx, dy, size);
                }
            }
        }
        // Plus and minus stand on O and I, as in Maps.
        for (letter, sign, nearer) in [('o', '+', true), ('i', '-', false)] {
            if ui.key(Key::Char(letter)) || ui.key(Key::Char(sign)) {
                self.zoom(size, nearer);
            }
        }
        if ui.key(Key::Enter) {
            let to = if self.look.is_near() { Look::WHOLE.zoom } else { 2 * Look::WHOLE.zoom };
            self.look.zoom_to(to.into(), (PICTURE.0 / 2, PICTURE.1 / 2), size);
        }
        if ui.shortcut('r') {
            self.look.turn_right();
        }
    }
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
            ui.c.label_centre(AREA.w / 2, AREA.y + AREA.h / 2 - 8, 60, text, &UI, Ink::Black);
        } else if let Some(size) = cx.sys.picture_size(self.i) {
            self.handle(ui, size);
        }
        // What two fingers are about to change is not worth reading the file.
        let sharp = self.pinch.is_none() && cx.sys.look_at_picture(self.i, self.look);
        if shown == Some(true) && ui.drawing() {
            for y in 0..AREA.h {
                for (w, bits) in cx.sys.picture_row(self.i, self.look, y).into_iter().enumerate() {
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
        ui.c.label(8, AREA.bottom() + 10, 224, &line, &SMALL, Ink::Black);
        if self.look.is_near() {
            let (whole, tenth) = (self.look.zoom / 256, self.look.zoom % 256 * 10 / 256);
            let more = if sharp { "" } else { " …" };
            let near: Str<16> = text!("{whole}.{tenth} ×{more}");
            ui.c.label_right(232, AREA.bottom() + 10, 224, &near, &SMALL, Ink::Black);
        }
        let mut by = match ui.gesture(AREA) {
            Some(Gesture::Drop { swipe: Some(Dir::Left), .. }) if !self.look.is_near() => 1,
            Some(Gesture::Drop { swipe: Some(Dir::Right), .. }) if !self.look.is_near() => -1,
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
            return self.message(cx, Message::Command(DELETE));
        }
        if cx.planned() {
            _ = bar.right(Button::new(s.send).icon(&icons::SHARE));
        }
        let to = self.i.saturating_add_signed(by).min(count.saturating_sub(1));
        if to != self.i {
            (self.i, self.look) = (to, Look::WHOLE);
        }
        self.chosen.note(name(cx, self.i));
        Nav::Stay
    }

    fn grey_area(&self) -> Option<(Rect, usize)> {
        Some((AREA, self.i))
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        if cx.sys.picture(self.i).is_none() {
            return;
        }
        if cx.sys.picture_shown(self.i) == Some(true) {
            m.item(s.nearer, 'O', NEARER).item(s.farther, 'I', FARTHER).item(s.turn_picture, 'R', TURN).group();
            if cx.sys.look_at_picture(self.i, self.look) {
                m.item(s.to_lock_screen, 'L', TO_LOCK);
            }
            if receivers(cx).next().is_some() {
                m.item(s.send_to, 'S', SEND);
            }
        }
        m.group().item(s.delete, 'T', DELETE);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let (s, size) = (cx.s, cx.sys.picture_size(self.i));
        match (m, size) {
            // The next one takes its place; after the last one comes the list.
            (Message::Command(DELETE), _) => {
                delete(cx, self.i);
                self.look = Look::WHOLE;
                if cx.sys.pictures() == 0 {
                    return Nav::Back;
                }
            }
            (Message::Command(v @ (NEARER | FARTHER)), Some(size)) => self.zoom(size, v == NEARER),
            (Message::Command(TURN), _) => self.look.turn_right(),
            (Message::Command(SEND), _) => return Nav::Go(Id::SendPicture, to_send(self.i, self.look.turn)),
            (Message::Command(TO_LOCK), _) => cx.ask(Question {
                id: TO_LOCK.into(),
                head: s.lock_picture_head,
                body: s.lock_picture_ask.into(),
                icon: Some(&icons::ALERT),
                yes: s.lock_picture_yes,
            }),
            (Message::Confirmed(_), _) => {
                let done = cx.sys.set_lock_picture(self.i, self.look);
                cx.toast(if done { s.lock_picture_set } else { s.lock_picture_failed });
            }
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        let Look { zoom, turn, x, y } = self.look;
        Resume([self.i as u32, u32::from(zoom) << 8 | u32::from(turn), u32::from(x) << 16 | u32::from(y), 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.i = r.0[0] as usize;
        let zoom = ((r.0[1] >> 8) as u16).clamp(Look::WHOLE.zoom, Look::NEAREST);
        self.look = Look { zoom, turn: r.0[1] as u8 % 4, x: (r.0[2] >> 16) as u16, y: r.0[2] as u16 };
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.sys.picture(self.i).map_or(Str::new(), |p| p.name.as_str().into())
    }
}

/// Sends a picture as a message, in the size in which it is seen here. Argument: see [`to_send`].
#[derive(Default)]
pub struct SendPicture {
    i: usize,
    turn: u8,
    /// The conversation, once one was chosen.
    to: Option<u32>,
    chosen: Chosen<(Str<48>, Moment)>,
}

/// Those that a list has room for, the latest first.
const RECEIVERS: usize = 9;

impl Screen for SendPicture {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        (self.i, self.turn) = (arg as usize >> 2, arg as u8 % 4);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let Some(i) = self.chosen.find(self.i, cx.sys.pictures(), |i| name(cx, i)) else { return Nav::Back };
        self.i = i;
        self.chosen.note(name(cx, i));
        ui.title_back(s.send_picture);
        ui.c.label(8, 33, 40, s.to_whom, &SMALL_BOLD, Ink::Black);
        let to = receivers(cx).find(|c| self.to.is_none_or(|t| t == c.id));
        if ui.wide_popup(50, 33, 182, to.as_ref().map_or(s.none, |c| &c.name)) {
            let mut all = [Chat::default(); RECEIVERS];
            let n = all.iter_mut().zip(receivers(cx)).map(|(a, c)| *a = c).count();
            let on = all[..n].iter().position(|c| to.is_some_and(|t| t.id == c.id));
            choose(cx, 0, all[..n].iter().map(|c| c.name), on);
        }
        let size = cx.sys.mail_picture(self.i, self.turn);
        match size {
            Some((w, h)) if ui.drawing() => {
                let (x, top) = ((CONTENT.w - w) / 2, 56 + (192 - h) / 2);
                for y in 0..h {
                    for (k, bits) in cx.sys.mail_picture_row(y).into_iter().enumerate() {
                        ui.c.bits(x + k as i32 * 32, top + y, bits, u32::MAX);
                    }
                }
                ui.c.frame(Rect::new(x - 1, top - 1, w + 2, h + 2), 1, Ink::Black);
            }
            Some(_) => {}
            None => {
                ui.c.label_centre(CONTENT.w / 2, 144, 224, s.opening_picture, &UI, Ink::Black);
            }
        }
        ui.c.prose((8, 256), 224, 13, s.picture_goes, &SMALL, Ink::Black, BAR_TOP - 3);
        let mut bar = ui.bar();
        let send = Button::new(s.send).icon(&icons::SEND);
        let ready = size.is_some() && to.is_some();
        if bar.left(if ready { send.on(true) } else { send.disabled(s.opening_picture) })
            && let Some(to) = to
        {
            if !cx.sys.knows_time() {
                cx.toast(s.needs_clock);
            } else if cx.sys.send_picture(to.id, self.i, self.turn) {
                return Nav::Replace(Id::Conversation, to.id);
            } else {
                cx.toast(s.lock_picture_failed);
            }
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if let Message::Chosen(i) = m {
            self.to = receivers(cx).nth(i.into()).map(|c| c.id);
        }
        Nav::Stay
    }
}
