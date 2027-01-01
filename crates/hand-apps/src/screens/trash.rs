//! `88b-trash`: what was deleted in the last thirty days.

use super::parts::{restore_list, save_list};
use crate::screen::{Cx, Message, Nav, Question, Resume, Screen};
use crate::services::{Thrown, Waste};
use hand_ui::font::SMALL;
use hand_ui::tokens::layout::ROW;
use hand_ui::{BAR_TOP, Button, CONTENT, Ink, ListEvent, ListState, Menu, Rect, Row, Str, Ui, draw_row, icons, text};

/// What the open question is about.
#[derive(Clone, Copy, Default)]
enum Asked {
    #[default]
    Nothing,
    Restore(Waste, u32),
    Drop(Waste, u32),
    Empty,
}

/// Comes back with every answer; what was asked is in [`Trash::asked`].
const ASKED: u32 = 0;

mod command {
    pub const RESTORE: u16 = 0;
    pub const DROP: u16 = 1;
    pub const EMPTY: u16 = 2;
}

#[derive(Default)]
pub struct Trash {
    list: ListState,
    asked: Asked,
}

fn title(cx: &Cx<'_>, t: &Thrown) -> Str<48> {
    if !t.title.is_empty() {
        return t.title;
    }
    if t.private { cx.s.private.into() } else { cx.s.trash_kinds[t.what as usize].into() }
}

impl Trash {
    fn ask(&mut self, cx: &mut Cx<'_>, asked: Asked, head: &'static str, body: Str<192>, yes: &'static str) {
        self.asked = asked;
        let icon = (!matches!(asked, Asked::Restore(..))).then_some(&icons::ALERT);
        cx.ask(Question { id: ASKED, head, body, icon, yes });
    }

    fn act(&mut self, cx: &mut Cx<'_>, command: u16) {
        let s = cx.s;
        if command == command::EMPTY {
            let n = cx.sys.thrown();
            if n > 0 {
                let body = if n == 1 { s.empty_ask[0].into() } else { text!("{n} {}", s.empty_ask[1]) };
                self.ask(cx, Asked::Empty, s.empty_trash, body, s.empty_it);
            }
            return;
        }
        let Some(t) = cx.sys.thrown_at(self.list.sel()) else { return };
        let title = title(cx, &t);
        let [a, b] = if command == command::DROP { s.for_good_ask } else { s.trash_restore_ask };
        let body = text!("{a}{title}{b}");
        if command == command::DROP {
            self.ask(cx, Asked::Drop(t.what, t.id), s.for_good, body, s.delete);
        } else {
            self.ask(cx, Asked::Restore(t.what, t.id), s.trash_restore, body, s.trash_restore);
        }
    }
}

impl Screen for Trash {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, today) = (cx.s, cx.sys.now().moment().day);
        ui.title_back(s.trash);
        let count = cx.sys.thrown();
        let deleting = cx.sys.is_deleting();
        if count == 0 {
            let (head, why) = if deleting { (s.deleting, "") } else { (s.trash_empty, s.trash_empty_why) };
            ui.empty(&icons::APP_FILES, head, why, None);
            _ = ui.bar();
            return Nav::Stay;
        }
        let area = Rect::new(0, CONTENT.y, CONTENT.w, 7 * ROW);
        let event = ui.autofocus().list(area, ROW, count, &mut self.list, |c, r, i, on| {
            let Some(t) = cx.sys.thrown_at(i) else { return };
            let kind = s.trash_kinds[t.what as usize];
            let (second, left): (Str<48>, Str<16>) = match t.since {
                None => (kind.into(), Str::new()),
                Some((at, left)) => (
                    text!("{kind} · {} {}", s.thrown_on, cx.when(today, at)),
                    // Without a time nobody counts the days.
                    match cx.today() {
                        None => Str::new(),
                        Some(_) if left == 0 => s.goes_today.into(),
                        Some(_) => s.days(left.into()),
                    },
                ),
            };
            draw_row(c, r, &Row::new(&title(cx, &t)).second(&second).corner(&left).bold(), on);
        });
        ui.c.label(8, BAR_TOP - 16, 224, if deleting { s.deleting } else { s.trash_note }, &SMALL, Ink::Black);
        let mut bar = ui.bar();
        // The button names what it does; a row alone does not, so it asks.
        if bar.left(s.trash_restore)
            && let Some(t) = cx.sys.thrown_at(self.list.sel())
        {
            cx.bring_back(t.what, t.id);
        }
        if bar.left(Button::only(&icons::TRASH, s.delete)) {
            self.act(cx, command::DROP);
        }
        if bar.right(s.empty_dots) {
            self.act(cx, command::EMPTY);
        }
        if let Some(ListEvent::Open(_)) = event {
            self.act(cx, command::RESTORE);
        }
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        if cx.sys.thrown() > 0 {
            let s = cx.s;
            m.item(s.trash_restore, 'R', command::RESTORE).item(s.for_good, 'T', command::DROP).group().item(
                s.empty_trash,
                'E',
                command::EMPTY,
            );
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(c) => self.act(cx, c),
            Message::Confirmed(ASKED) => match core::mem::take(&mut self.asked) {
                Asked::Restore(what, id) => cx.bring_back(what, id),
                Asked::Drop(what, id) => cx.sys.drop_thrown(what, id),
                Asked::Empty => cx.sys.empty_trash(),
                Asked::Nothing => {}
            },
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
