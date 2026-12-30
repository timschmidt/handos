//! Categories of events, contacts, tasks and notes: the list behind each
//! pop-up trigger, and the page `26b` that makes, names and deletes them.

use super::Id;
use super::parts::{restore_list, save_list};
use super::rename::{NEW, What};
use crate::screen::{Cx, Gone, Message, Nav, Reply, Resume, Screen};
use crate::services::{CATEGORIES, Record};
use hand_ui::tokens::layout::ROW;
use hand_ui::{Button, CONTENT, ListEvent, ListState, Menu, Request, Row, Str, Ui, draw_row, icons};

/// The last line of the list, after the answers for the categories.
const EDIT: u16 = CATEGORIES as u16 + 1;
/// Categories in that list. The page has them all.
const SHOWN: usize = 6;
const KINDS: [Record; 4] = [Record::Event, Record::Contact, Record::Task, Record::Note];

fn all<'c>(cx: &'c Cx<'_>, what: Record) -> impl Iterator<Item = (usize, Str<24>)> + 'c {
    (0..CATEGORIES).filter_map(move |i| Some((i, cx.sys.category(what, i)?)))
}

/// Opens the list. `first` stands for all of them, or for none. [`chosen`]
/// reads the answers, which are the numbers from `base` to `base + 16`.
pub fn choose(cx: &mut Cx<'_>, what: Record, base: u16, first: &str, on: Option<u8>) {
    let mut m = Menu::new();
    m.choice(first, base, on.is_none());
    // The present one is always there.
    let on = on.map(usize::from);
    let place = all(cx, what).position(|c| Some(c.0) == on).unwrap_or(0);
    for (n, (i, name)) in all(cx, what).enumerate() {
        if n + 1 < SHOWN || n == place || (n + 1 == SHOWN && place < SHOWN) {
            m.choice(&name, base + 1 + i as u16, Some(i) == on);
        }
    }
    m.group().choice(cx.s.categories_dots, base + EDIT, false);
    cx.choose(m);
}

/// What was picked, or the page to go to. That one answers like the list.
pub fn chosen(what: Record, base: u16, c: u16) -> Result<Option<u8>, Nav> {
    match c.saturating_sub(base) {
        EDIT.. => Err(Nav::Go(Id::Categories, (what as u32) << 16 | u32::from(base))),
        i => Ok(i.checked_sub(1).map(|i| i as u8)),
    }
}

pub fn name(cx: &Cx<'_>, what: Record, i: Option<u8>, none: &str) -> Str<24> {
    i.and_then(|i| cx.sys.category(what, i.into())).unwrap_or(none.into())
}

mod command {
    pub const NEW: u16 = 0;
    pub const RENAME: u16 = 1;
    pub const DELETE: u16 = 2;
}

/// Argument: the kind of record, and the base of the answer.
#[derive(Default)]
pub struct Categories {
    what: Option<Record>,
    base: u16,
    list: ListState,
}

impl Categories {
    fn what(&self) -> Record {
        self.what.unwrap_or(Record::Event)
    }

    fn picked(&self, cx: &Cx<'_>) -> Option<(usize, Str<24>)> {
        all(cx, self.what()).nth(self.list.sel())
    }

    fn add(&self, cx: &mut Cx<'_>) -> Nav {
        if all(cx, self.what()).count() == CATEGORIES {
            cx.toast(cx.s.many_categories);
            return Nav::Stay;
        }
        What::Category(self.what(), NEW).ask()
    }
}

impl Screen for Categories {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        (self.what, self.base) = (KINDS.get(arg as usize >> 16).copied(), arg as u16);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, what) = (cx.s, self.what());
        ui.title_back(s.categories_head);
        let count = all(cx, what).count();
        if count == 0 {
            ui.empty(&icons::APP_FILES, s.no_categories, s.no_categories_why, None);
        }
        let event = ui.autofocus().list(CONTENT, ROW, count, &mut self.list, |c, r, i, on| {
            if let Some((_, name)) = all(cx, what).nth(i) {
                draw_row(c, r, &Row::new(&name), on);
            }
        });
        let mut nav = Nav::Stay;
        match event {
            Some(ListEvent::Open(i)) => {
                if let Some((i, _)) = all(cx, what).nth(i) {
                    nav = Nav::Reply(Reply::Chosen(self.base + 1 + i as u16));
                }
            }
            Some(ListEvent::Hold(_)) => ui.request(Request::Menu),
            None => {}
        }
        let mut bar = ui.bar();
        if bar.left(s.new) {
            nav = self.add(cx);
        }
        if count > 0 && bar.left(Button::only(&icons::MENU, s.menu_word)) {
            ui.request(Request::Menu);
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        m.item(s.new_category, 'N', command::NEW);
        if self.picked(cx).is_some() {
            m.item(s.rename, 'E', command::RENAME).item(s.delete_category, 'T', command::DELETE);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let what = self.what();
        match (m, self.picked(cx)) {
            (Message::Command(command::NEW), _) => return self.add(cx),
            (Message::Command(command::RENAME), Some((i, _))) => return What::Category(what, i as u8).ask(),
            // Its records keep the number, so that Undo is the name alone.
            (Message::Command(command::DELETE), Some((i, name))) => {
                if !cx.sys.name_category(what, i as u8, "") {
                    return Nav::Stay;
                }
                if cx.sys.shown_category(what) == Some(i as u8) {
                    cx.sys.show_category(what, None);
                }
                cx.toast_undo(cx.s.category_deleted, Gone::Category(what, i as u8, name));
            }
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.list, 0, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.list = restore_list(r);
    }
}
