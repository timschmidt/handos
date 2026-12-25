//! `62-files`: one folder at a time.

use super::Id;
use super::parts::{choose, restore_list, save_list};
use crate::screen::{Cx, Message, Nav, Resume, Screen};
use crate::strings::size;
use hand_ui::font::{SMALL, SMALL_BOLD};
use hand_ui::{Button, CONTENT, Ink, Key, ListEvent, ListState, Rect, Row, Str, Ui, draw_row, icons, text};

#[derive(Default)]
pub struct Files {
    list: ListState,
}

impl Files {
    /// "Card / Maps"
    fn path(cx: &Cx<'_>) -> Str<64> {
        let store = if cx.sys.on_card() { cx.s.card } else { cx.s.inside };
        let mut path: Str<64> = store.into();
        for part in cx.sys.folder().split('/').filter(|p| !p.is_empty()) {
            path.push_str(" / ");
            path.push_str(part);
        }
        path
    }

    fn open_file(&mut self, cx: &mut Cx<'_>, i: usize) -> Nav {
        let Some(f) = cx.sys.file(i) else { return Nav::Stay };
        if f.folder {
            cx.sys.enter_folder(i);
            self.list = ListState::new();
            return Nav::Stay;
        }
        let kind = f.name.rsplit_once('.').map_or("", |n| n.1);
        let is = |any: &[&str]| any.iter().any(|k| kind.eq_ignore_ascii_case(k));
        match () {
            () if is(&["hmap", "gpx"]) => Nav::Go(Id::Maps, 0),
            () if is(&["epub", "fb2", "txt", "md"]) => Nav::Go(Id::Books, 0),
            () if is(&["jpg", "jpeg", "png", "bmp", "gif", "qoi"]) => Nav::Go(Id::Pictures, 0),
            () if is(&["mp3", "flac", "wav", "opus", "ogg", "m4a"]) => Nav::Go(Id::Music, 0),
            () => {
                cx.toast(cx.s.no_app_for_it);
                Nav::Stay
            }
        }
    }

    fn up(&mut self, cx: &mut Cx<'_>) -> bool {
        let below = cx.sys.leave_folder();
        if below {
            self.list = ListState::new();
        }
        below
    }
}

impl Screen for Files {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.files);
        let count = cx.sys.files();
        let head = Rect::new(0, CONTENT.y, CONTENT.w, 23);
        ui.c.text_fit(8, CONTENT.y + 8, 170, &Self::path(cx), &SMALL_BOLD, Ink::Black);
        ui.c.text_right(232, CONTENT.y + 8, &s.count(count, s.items), &SMALL, Ink::Black);
        ui.c.hline(0, CONTENT.y + 23, CONTENT.w);
        // Back leads to the folder above first.
        let at_root = cx.sys.folder().is_empty();
        if ui.touched(head).clicked || (!at_root && ui.key(Key::Backspace)) {
            self.up(cx);
        }
        let area = Rect::new(0, CONTENT.y + 24, CONTENT.w, CONTENT.h - 24);
        let event = ui.autofocus().list(area, 30, count, &mut self.list, |c, r, i, on| {
            let Some(f) = cx.sys.file(i) else { return };
            let bytes = size(f.bytes);
            let row = Row::new(&f.name).icon(if f.folder { &icons::FOLDER } else { &icons::FILE });
            draw_row(c, r, &if f.folder { row.chevron() } else { row.value(&bytes) }, on);
        });
        if count == 0 {
            ui.empty(&icons::APP_FILES, s.empty_folder, "", None);
        }
        let mut open = match event {
            Some(ListEvent::Open(i)) => Some(i),
            Some(ListEvent::Hold(_)) => {
                ui.request(hand_ui::Request::Menu);
                None
            }
            None => None,
        };
        let mut bar = ui.bar();
        if bar.left(s.open) {
            open = Some(self.list.sel());
        }
        let menu = bar.left(Button::only(&icons::MENU));
        if bar.pop(if cx.sys.on_card() { s.card } else { s.inside }) {
            choose(cx, 0, [s.card, s.inside], Some(usize::from(!cx.sys.on_card())));
        }
        if menu {
            ui.request(hand_ui::Request::Menu);
        }
        open.map_or(Nav::Stay, |i| self.open_file(cx, i))
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut hand_ui::Menu) {
        let s = cx.s;
        m.item(s.open, 'O', 0).item(s.send_by_mesh, 'S', 1);
        // Files outside the system's own store only.
        m.item(s.delete, 'T', 2);
        if !cx.sys.on_card() {
            m.off(s.system_file);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let i = self.list.sel();
        match m {
            Message::Command(0) => return self.open_file(cx, i),
            Message::Command(2) if cx.sys.file(i).is_some_and(|f| !f.folder) => {
                cx.sys.trash_file(i);
                cx.toast_undo(cx.s.file_deleted, 0);
            }
            Message::Command(_) => cx.toast(cx.s.not_yet),
            Message::Undo(_) => cx.sys.restore_file(),
            Message::Chosen(i) => {
                cx.sys.use_card(i == 0);
                self.list = ListState::new();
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

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        text!("{}", Self::path(cx))
    }
}
