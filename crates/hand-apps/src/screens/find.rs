//! `07-find`: apps, every app's records and the map, as you type.

use crate::screen::{Cx, Message, Nav, Resume, Screen};
use crate::screens::{Id, launcher, settings};
use crate::services::{Feature, Hit, Kind};
use crate::strings::Strings;
use hand_ui::font::{SMALL, UI};
use hand_ui::{CONTENT, Dir, Edit, Gesture, Ink, Key, Menu, Rect, Row, Str, Ui, draw_row, icons};

const ROWS: usize = 6;
/// The most apps, and the most settings, so that there is room for the rest.
const FEW: usize = 2;

#[derive(Default)]
pub struct Find {
    text: Str<48>,
    edit: Edit,
    sel: usize,
    /// 0 for all apps, else one more than the place in [`KINDS`].
    only: usize,
    /// Back from a hit, and nothing typed since.
    came_back: bool,
}

const KINDS: [Kind; 8] =
    [Kind::App, Kind::Setting, Kind::Contact, Kind::Message, Kind::Event, Kind::Task, Kind::Note, Kind::Place];

/// Its place among the [`names`].
const MESSAGES: u16 = 4;

fn names(s: &Strings) -> [&'static str; 9] {
    [s.all_apps, s.apps_word, s.settings, s.contacts, s.messages, s.calendar, s.tasks, s.notes, s.maps]
}

/// Where the hits begin.
const TOP: i32 = CONTENT.y + 40;
/// The line that says that there are more.
const MORE: i32 = 14;

/// The height of a hit, with the head of its group if it is the first one.
fn height(group: Option<Kind>, h: &Hit) -> i32 {
    if group == Some(h.kind) { 36 } else { 56 }
}

/// How many are seen: all, or as many as leave room to say that there are more.
fn fitting(hits: &[Option<Hit>; ROWS]) -> usize {
    let count = hits.iter().flatten().count();
    let (mut y, mut group) = (TOP, None);
    for (i, h) in hits.iter().flatten().enumerate() {
        y += height(group, h);
        group = Some(h.kind);
        if y + if i + 1 < count { MORE } else { 0 } > CONTENT.bottom() {
            return i;
        }
    }
    count
}

impl Find {
    fn hits(&self, cx: &Cx<'_>) -> [Option<Hit>; ROWS] {
        let (mut out, mut n) = ([None; ROWS], 0);
        let only = self.only.checked_sub(1).and_then(|i| KINDS.get(i));
        let mut hit = |h: Hit| {
            if only.is_some_and(|k| *k != h.kind) {
                return;
            }
            if let Some(slot) = out.get_mut(n) {
                *slot = Some(h);
                n += 1;
            }
        };
        let what = self.text.trim();
        let most = if only.is_some() { ROWS } else { FEW };
        launcher::find(cx, what, most, &mut |app, title, detail| {
            hit(Hit { kind: Kind::App, id: app as u32, title: (&*title).into(), detail: detail.into() });
        });
        settings::find(cx, what, most, &mut |id, title, detail| {
            hit(Hit { kind: Kind::Setting, id, title: title.into(), detail: detail.into() });
        });
        cx.sys.find(what, &mut hit);
        out
    }
}

impl Screen for Find {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.find);
        // The words were read already: `⌫` does not take them letter by letter.
        if self.came_back && ui.key(Key::Backspace) {
            return Nav::Back;
        }
        let r = Rect::new(8, CONTENT.y + 7, 224, 26);
        if ui.autofocus().field(r, &mut self.edit, &mut self.text, s.find_hint) {
            (self.sel, self.came_back) = (0, false);
        }
        let hits = self.hits(cx);
        let count = hits.iter().flatten().count();
        let seen = fitting(&hits);
        // The field keeps the focus; arrows and Enter are for the results.
        if ui.key(Key::Down) {
            self.sel += 1;
        } else if ui.key(Key::Up) {
            self.sel = self.sel.saturating_sub(1);
        }
        self.sel = self.sel.min(seen.saturating_sub(1));
        let mut open = count > 0 && ui.key(Key::Enter);
        let (mut y, mut group) = (TOP, None);
        for (i, h) in hits.iter().flatten().take(seen).enumerate() {
            let (head, icon) = match h.kind {
                Kind::App => (s.apps_word, &icons::PLAY),
                Kind::Setting => (s.settings, settings::icon(h.id)),
                Kind::Contact => (s.contacts, &icons::PERSON),
                Kind::Message => (s.messages, &icons::SEND),
                Kind::Event => (s.calendar, &icons::FILE),
                Kind::Task => (s.tasks, &icons::CHECK),
                Kind::Note => (s.notes, &icons::FILE),
                Kind::Place => (s.maps, &icons::PIN),
            };
            if group != Some(h.kind) {
                y = ui.section(y, head);
                group = Some(h.kind);
            }
            let r = Rect::new(0, y - 1, CONTENT.w, 33);
            let hit = ui.touched(r);
            if hit.clicked {
                self.sel = i;
                open = true;
            }
            draw_row(&mut ui.c, r, &Row::new(&h.title).second(&h.detail).icon(icon).last(), i == self.sel);
            y += 36;
        }
        if seen < count {
            ui.c.label(8, y + 2, 224, s.more_hits, &SMALL, Ink::Black);
        }
        if count == 0 && !self.text.is_empty() {
            ui.c.label_centre(120, 140, 232, s.nothing_found, &UI, Ink::Black);
        }
        let mut bar = ui.bar();
        open |= bar.left(s.open) && count > 0;
        if bar.pop(names(s).get(self.only).copied().unwrap_or(s.all_apps)) {
            let mut m = Menu::new();
            for ((i, name), on) in (0..).zip(names(s)).zip(0..) {
                // The app may not be there at all.
                if i != MESSAGES || cx.sys.built(Feature::App(Id::Messages)) {
                    m.choice(name, i, on == self.only);
                }
            }
            cx.choose(m);
        }
        // A finger moving down puts the results back: nothing to scroll yet.
        if let Some(Gesture::Drop { swipe: Some(Dir::Right), .. }) = ui.gesture(CONTENT) {
            ui.take();
            return Nav::Back;
        }
        match hits.get(self.sel) {
            Some(Some(h)) if open => match h.kind {
                Kind::App => match launcher::screen(h.id as usize) {
                    Some((id, arg)) => Nav::Go(id, arg),
                    None => Nav::Stay,
                },
                Kind::Setting => settings::go(cx, h.id),
                Kind::Event => Nav::Go(Id::EventEdit, h.id),
                Kind::Task => Nav::Go(Id::TaskEdit, h.id),
                // A private note does not show up while it is locked.
                Kind::Note => Nav::Go(Id::NoteEdit, h.id),
                Kind::Place => Nav::Go(Id::Maps, h.id + 1),
                Kind::Contact => Nav::Go(Id::ContactCard, h.id),
                Kind::Message => Nav::Go(Id::Conversation, h.id),
            },
            _ => Nav::Stay,
        }
    }

    fn message(&mut self, _: &mut Cx<'_>, m: Message) -> Nav {
        if let Message::Chosen(i) = m {
            (self.only, self.sel) = (i.into(), 0);
        }
        Nav::Stay
    }

    // The words are looked for again; only the choice is worth keeping. The
    // text itself fits as well, as long as it is short.
    fn save(&self) -> Resume {
        let mut r = Resume::default();
        r.0[0] = (self.sel | self.only << 8) as u32;
        for (slot, b) in r.0[1..].iter_mut().zip(self.text.as_bytes().chunks(4)) {
            *slot = b.iter().rev().fold(0, |v, b| v << 8 | u32::from(*b));
        }
        r
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        let mut bytes = [0; 20];
        for (b, v) in bytes.chunks_mut(4).zip(&r.0[1..]) {
            b.copy_from_slice(&v.to_le_bytes());
        }
        let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
        let text = bytes[..end].utf8_chunks().next().map_or("", |c| c.valid());
        self.text = text.into();
        self.edit = Edit::at_end(&self.text);
        self.came_back = true;
        (self.sel, self.only) = (r.0[0] as usize & 0xff, r.0[0] as usize >> 8);
    }
}
