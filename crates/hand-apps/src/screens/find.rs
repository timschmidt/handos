//! `07-find`: apps, every app's records and the map, as you type.

use crate::screen::{Cx, Nav, Resume, Screen};
use crate::screens::{Id, launcher};
use crate::services::{Hit, Kind};
use hand_ui::font::UI;
use hand_ui::{CONTENT, Dir, Edit, Gesture, Ink, Key, Rect, Row, Str, Ui, draw_row, icons};

const ROWS: usize = 6;
/// The most apps, so that there is room for the rest.
const APPS: usize = 2;

#[derive(Default)]
pub struct Find {
    text: Str<48>,
    edit: Edit,
    sel: usize,
}

impl Find {
    fn hits(&self, cx: &Cx<'_>) -> [Option<Hit>; ROWS] {
        let (mut out, mut n) = ([None; ROWS], 0);
        let mut hit = |h| {
            if let Some(slot) = out.get_mut(n) {
                *slot = Some(h);
                n += 1;
            }
        };
        let what = self.text.trim();
        launcher::find(cx, what, APPS, &mut |app, title, detail| {
            hit(Hit { kind: Kind::App, id: app as u32, title: (&*title).into(), detail: detail.into() });
        });
        cx.sys.find(what, &mut hit);
        out
    }
}

impl Screen for Find {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.find);
        let r = Rect::new(8, CONTENT.y + 7, 224, 26);
        if ui.autofocus().field(r, &mut self.edit, &mut self.text, s.find_hint) {
            self.sel = 0;
        }
        let hits = self.hits(cx);
        let count = hits.iter().flatten().count();
        // The field keeps the focus; arrows and Enter are for the results.
        if ui.key(Key::Down) {
            self.sel = (self.sel + 1).min(count.saturating_sub(1));
        } else if ui.key(Key::Up) {
            self.sel = self.sel.saturating_sub(1);
        }
        let mut open = count > 0 && ui.key(Key::Enter);
        let (mut y, mut group) = (CONTENT.y + 40, None);
        for (i, h) in hits.iter().flatten().enumerate() {
            let (head, icon) = match h.kind {
                Kind::App => (s.apps_word, &icons::PLAY),
                Kind::Contact => (s.contacts, &icons::PERSON),
                Kind::Message => (s.messages, &icons::SEND),
                Kind::Event => (s.calendar, &icons::FILE),
                Kind::Task => (s.tasks, &icons::CHECK),
                Kind::Note => (s.notes, &icons::FILE),
                Kind::Place => (s.maps, &icons::PIN),
            };
            if y + if group == Some(h.kind) { 36 } else { 56 } > CONTENT.bottom() {
                break;
            }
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
        if count == 0 && !self.text.is_empty() {
            ui.c.text_centre(120, 140, s.nothing_found, &UI, Ink::Black);
        }
        let mut bar = ui.bar();
        open |= bar.left(s.open) && count > 0;
        if bar.pop(s.all_apps) {
            cx.toast(s.not_yet);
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
                    None => {
                        cx.toast(cx.s.not_yet);
                        Nav::Stay
                    }
                },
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

    // The words are looked for again; only the choice is worth keeping. The
    // text itself fits as well, as long as it is short.
    fn save(&self) -> Resume {
        let mut r = Resume::default();
        r.0[0] = self.sel as u32;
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
        self.sel = r.0[0] as usize;
    }
}
