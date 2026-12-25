//! `26-notes` and `27-note-edit`.

use super::Id;
use super::launcher::LookUp;
use super::pin::what;
use crate::screen::{Cx, Message, Nav, Question, Resume, Screen};
use crate::services::Lock;
use hand_ui::font::{UI, UI_BOLD};
use hand_ui::tokens::layout::ROW;
use hand_ui::{
    Button, CONTENT, Edit, ListEvent, ListState, Menu, Page, Row, Str, TEXT_ROOM, Ui, draw_row, icons, text,
};

/// Commands of both screens.
mod command {
    pub const NEW: u16 = 0;
    pub const DUPLICATE: u16 = 1;
    pub const DELETE: u16 = 2;
    pub const FIND: u16 = 3;
    pub const SEND: u16 = 4;
    pub const COPY: u16 = 5;
    pub const CATEGORY: u16 = 6;
    pub const PRIVATE: u16 = 7;
}

fn menu(cx: &Cx<'_>, m: &mut Menu) {
    let s = cx.s;
    m.item(s.new_note, 'N', command::NEW)
        .item(s.duplicate, 'D', command::DUPLICATE)
        .item(s.delete_note, 'T', command::DELETE)
        .group()
        .item(s.find_in_note, 'F', command::FIND)
        .item(s.send_by_mesh, 'S', command::SEND)
        .item(s.copy_all, 'C', command::COPY)
        .group()
        .item(s.category, 'K', command::CATEGORY)
        .item(s.private, 'P', command::PRIVATE);
}

/// Does what the commands say to the note `id`.
fn act(cx: &mut Cx<'_>, id: Option<u32>, title: &str, m: Message) -> Nav {
    let s = cx.s;
    match (m, id) {
        (Message::Command(command::NEW), _) => return Nav::Go(Id::NoteEdit, cx.sys.add_note()),
        (Message::Command(command::DUPLICATE), Some(id)) => {
            if let Some(copy) = cx.sys.copy_note(id) {
                return Nav::Go(Id::NoteEdit, copy);
            }
        }
        (Message::Command(command::DELETE), Some(id)) => {
            let [before, after] = s.delete_note_ask;
            let title: Str<40> = title.into();
            cx.ask(Question {
                id,
                head: s.delete_note_head,
                body: text!("{before}{title}{after}"),
                icon: Some(&icons::ALERT),
                yes: s.delete,
            });
        }
        (Message::Confirmed(q), Some(id)) if q == id => {
            cx.sys.trash_note(id);
            cx.toast_undo(s.note_deleted, q);
        }
        (Message::Undo(id), _) => cx.sys.restore_note(id),
        (Message::Command(command::COPY), Some(id)) => {
            let mut text: Str<TEXT_ROOM> = Str::new();
            if let Some(t) = cx.sys.note_text(id) {
                text.push_str(t.text());
            }
            cx.copy(&text);
        }
        (Message::Command(_), _) => cx.toast(s.not_yet),
        _ => {}
    }
    Nav::Stay
}

#[derive(Default)]
pub struct Notes {
    list: ListState,
    look_up: LookUp,
}

impl Screen for Notes {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, today) = (cx.s, cx.sys.now().moment().day);
        ui.title(s.notes);
        let mut nav = Nav::Stay;
        let count = cx.sys.notes();
        if count == 0 {
            ui.empty(&icons::APP_NOTES, s.no_notes, s.no_notes_why, None);
        }
        let event = ui.autofocus().list(CONTENT, ROW, count, &mut self.list, |c, r, i, sel| {
            let Some(n) = cx.sys.note(i) else { return };
            let (title, preview) = match () {
                () if n.title.is_empty() && n.private => (s.private_note, s.unlock_to_read),
                () if n.title.is_empty() => (s.empty_note, &*n.preview),
                () => (&*n.title, &*n.preview),
            };
            let mark = n.private.then_some(&icons::STATUS_LOCK);
            draw_row(c, r, &Row::new(title).second(preview).corner(&cx.when(today, n.changed)).mark(mark).bold(), sel);
        });
        match event {
            Some(ListEvent::Open(i)) => match cx.sys.note(i) {
                Some(n) if n.private && !cx.sys.is_open(Lock::Notes) => nav = Nav::Go(Id::Pin, what::NOTES),
                Some(n) => nav = Nav::Go(Id::NoteEdit, n.id),
                None => {}
            },
            // The row's own menu is the app's: it acts on the row in focus.
            Some(ListEvent::Hold(_)) => ui.request(hand_ui::Request::Menu),
            None => {}
        }
        if let Some(c) = ui.typed() {
            let title = |i| cx.sys.note(i).map_or(Str::<48>::new(), |n| n.title);
            if let Some(i) = self.look_up.letter(c, ui.now, count, title) {
                self.list.select(i);
            }
        }
        let mut bar = ui.bar();
        if bar.left(s.new) {
            nav = Nav::Go(Id::NoteEdit, cx.sys.add_note());
        }
        if bar.pop(s.all) {
            cx.toast(s.not_yet);
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        menu(cx, m);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let n = cx.sys.note(self.list.sel());
        act(cx, n.map(|n| n.id), n.as_ref().map_or("", |n| &n.title), m)
    }

    fn save(&self) -> Resume {
        let (sel, top) = self.list.save();
        Resume([sel, top, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.list = ListState::restore((r.0[0], r.0[1]));
    }
}

/// One note. What is typed is stored at once; there is nothing to save.
#[derive(Default)]
pub struct NoteEdit {
    id: u32,
    edit: Edit,
}

static LOOK: Page = Page { font: &UI, title: &UI_BOLD, lead: 21, ruled: true };

impl NoteEdit {
    fn title(&self, cx: &mut Cx<'_>) -> Str<48> {
        let t = cx.sys.note_text(self.id).map_or(Str::new(), |t| t.text().lines().next().unwrap_or("").into());
        if t.is_empty() { cx.s.empty_note.into() } else { t }
    }
}

impl Screen for NoteEdit {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.id = arg;
        self.edit = cx.sys.note_text(arg).map_or(Edit::default(), |t| Edit::at_end(t.text()));
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let title = self.title(cx);
        ui.title_back(&title);
        if let Some(t) = cx.sys.note_text(self.id) {
            ui.autofocus().page(CONTENT, &mut self.edit, t, &LOOK);
        }
        let category = (0..cx.sys.notes()).filter_map(|i| cx.sys.note(i)).find(|n| n.id == self.id);
        let category = category.map_or(Str::new(), |n| n.category);
        let mut bar = ui.bar();
        if bar.left(cx.s.done) {
            return Nav::Back;
        }
        let find = bar.left(Button::only(&icons::FIND));
        let choose = bar.pop(if category.is_empty() { cx.s.all } else { &category });
        if find || choose {
            cx.toast(cx.s.not_yet);
        }
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        menu(cx, m);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let title = self.title(cx);
        let nav = act(cx, Some(self.id), &title, m);
        // The list, not a deleted note, is what comes next; Undo works there.
        if matches!(m, Message::Confirmed(_)) { Nav::Back } else { nav }
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        self.title(cx).as_str().into()
    }

    fn save(&self) -> Resume {
        Resume([self.edit.caret() as u32, 0, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.edit = Edit::at(r.0[0] as usize);
    }
}
