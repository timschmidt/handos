//! `09-settings`: one flat list; each row shows its present value.

use super::Id;
use crate::screen::{Cx, Nav, Resume, Screen};
use hand_ui::tokens::layout;
use hand_ui::{Button, CONTENT, Image, ListEvent, ListState, Row, Ui, draw_row, icons};

/// Icon and page, in the order of `Strings::pages`.
static PAGES: [(&Image, Option<Id>); 12] = [
    (&icons::LAYERS, Some(Id::Radios)),
    (&icons::EDIT, None),
    (&icons::PLAY, None),
    (&icons::KEYBOARD, None),
    (&icons::ALERT, Some(Id::Power)),
    (&icons::LOCK, None),
    (&icons::FOLDER, None),
    (&icons::REPEAT, None),
    (&icons::SHARE, None),
    (&icons::PERSON, None),
    (&icons::DOWNLOAD, None),
    (&icons::FILE, None),
];

#[derive(Default)]
pub struct Settings {
    list: ListState,
}

impl Screen for Settings {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.settings);
        let opened = ui.autofocus().list(CONTENT, layout::ROW, PAGES.len(), &mut self.list, |c, r, i, sel| {
            let value = cx.sys.setting(i);
            let name = s.pages.get(i).copied().unwrap_or("");
            draw_row(c, r, &Row::new(name).second(&value).icon(PAGES[i].0).chevron(), sel);
        });
        let mut nav = Nav::Stay;
        if let Some(ListEvent::Open(i)) = opened {
            match PAGES[i].1 {
                Some(id) => nav = Nav::Go(id, 0),
                None => cx.toast(s.not_yet),
            }
        }
        let mut bar = ui.bar();
        if bar.left(Button::new(s.find).icon(&icons::FIND)) {
            nav = Nav::Go(Id::Find, 0);
        }
        if bar.pop(s.device) {
            cx.toast(s.not_yet);
        }
        nav
    }

    fn save(&self) -> Resume {
        let (sel, top) = self.list.save();
        Resume([sel, top, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.list = ListState::restore((r.0[0], r.0[1]));
    }
}
