//! `50c-snippets`: lines that are typed often, to send to a host.

use super::Id;
use crate::screen::{Cx, Gone, Message, Nav, Reply, Resume, Screen};
use crate::services::{Link, Snippet};
use hand_ui::font::SMALL;
use hand_ui::tokens::layout::ROW;
use hand_ui::{Button, CONTENT, Dialog, Edit, Ink, Key, ListEvent, ListState, Menu, Rect, Row, Ui, draw_row, icons};

/// Goes back to the terminal once one was chosen.
#[derive(Default)]
pub struct Snippets {
    list: ListState,
}

impl Screen for Snippets {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.snippets);
        let count = (0..).take_while(|i| cx.sys.snippet(*i).is_some()).count();
        let mut go = false;
        if count == 0 {
            ui.empty(&icons::APP_TERMINAL, s.no_snippets, s.no_snippets_why, None);
        } else {
            let area = Rect { h: CONTENT.h - ROW / 2, ..CONTENT };
            let event = ui.autofocus().list(area, ROW, count, &mut self.list, |c, r, i, on| {
                if let Some(line) = cx.sys.snippet(i) {
                    draw_row(c, r, &Row::new(&line), on);
                }
            });
            go = matches!(event, Some(ListEvent::Open(_)));
            ui.c.label(8, area.bottom() + 5, 224, s.snippet_how, &SMALL, Ink::Black);
        }
        let mut bar = ui.bar();
        let insert = Button::new(s.insert);
        let insert = match () {
            () if count == 0 => insert.disabled(s.no_snippets),
            () if cx.sys.link() != Link::Open => insert.disabled(s.link_closed),
            () => insert,
        };
        go |= bar.left(insert);
        if bar.left(s.new) {
            return Nav::Go(Id::SnippetEdit, 0);
        }
        if bar.left(Button::only(&icons::MENU, s.menu_word)) {
            ui.request(hand_ui::Request::Menu);
        }
        if let Some(line) = cx.sys.snippet(self.list.sel()).filter(|_| go) {
            if cx.sys.link() != Link::Open {
                cx.toast(s.link_closed);
            } else if cx.sys.paste_console(&line) {
                return Nav::Back;
            } else {
                cx.toast(s.too_long);
            }
        }
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        m.item(s.new_snippet, 'N', 0);
        if cx.sys.snippet(self.list.sel()).is_some() {
            m.item(s.edit, 'E', 1).group().item(s.delete_snippet, 'T', 2);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let i = self.list.sel();
        match m {
            Message::Command(0) => return Nav::Go(Id::SnippetEdit, 0),
            Message::Command(1) => return Nav::Go(Id::SnippetEdit, i as u32 + 1),
            Message::Command(2) if cx.sys.snippet(i).is_some() => {
                cx.sys.trash_snippet(i);
                cx.toast_undo(cx.s.snippet_deleted, Gone::Snippet);
            }
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        super::parts::save_list(&self.list, 0, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.list = super::parts::restore_list(r);
    }
}

/// One line, old or new.
#[derive(Default)]
pub struct SnippetEdit {
    /// None for a new one.
    at: Option<usize>,
    line: Snippet,
    edit: Edit,
}

impl Screen for SnippetEdit {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.at = (arg as usize).checked_sub(1);
        self.line = self.at.and_then(|i| cx.sys.snippet(i)).unwrap_or_default();
        self.edit = Edit::at_end(&self.line);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let done = Button::new(s.done).enter();
        let done = if self.line.trim().is_empty() { done.disabled(s.no_snippets) } else { done };
        let head = if self.at.is_some() { s.edit_snippet } else { s.new_snippet };
        let d = Dialog { head, room: 30, ..Dialog::default() };
        let used = ui.dialog(&d, &[Button::new(s.cancel), done], |ui, r| {
            let field = Rect::new(r.x + 12, r.y - 2, r.w - 24, 26);
            ui.autofocus().field(field, &mut self.edit, &mut self.line, "");
        });
        match used {
            Some(1) => {
                let new = || (0..).take_while(|i| cx.sys.snippet(*i).is_some()).count();
                let at = self.at.unwrap_or_else(new);
                if cx.sys.set_snippet(at, &self.line) {
                    return Nav::Reply(Reply::Done);
                }
                cx.toast(s.snippets_full);
                Nav::Stay
            }
            Some(_) => Nav::Back,
            None if ui.key(Key::Backspace) => Nav::Back,
            None => Nav::Stay,
        }
    }

    fn is_sheet(&self) -> bool {
        true
    }
}
