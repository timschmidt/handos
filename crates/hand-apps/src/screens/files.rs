//! `62-files`: one folder at a time.

use super::Id;
use super::parts::{choose, restore_list, save_list};
use super::pictures::ASKED;
use super::rename::What;
use crate::screen::{Cx, Message, Nav, Resume, Screen};
use crate::services::{Carried, FolderState, Part};
use crate::strings::size;
use hand_ui::font::{SMALL, SMALL_BOLD};
use hand_ui::{Button, CONTENT, Ink, Key, ListEvent, ListState, Rect, Row, Str, Ui, draw_row, icons, text};

#[derive(Default)]
pub struct Files {
    list: ListState,
    /// The folder that the list belongs to.
    seen: u32,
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
            return Nav::Stay;
        }
        let kind = f.name.rsplit_once('.').map_or("", |n| n.1);
        let is = |any: &[&str]| any.iter().any(|k| kind.eq_ignore_ascii_case(k));
        match () {
            () if is(&["hmap", "gpx"]) => Nav::Go(Id::Maps, 0),
            () if is(&["epub", "fb2", "txt", "md"]) => {
                if cx.sys.open_book_file(i) {
                    return Nav::Go(Id::Page, ASKED);
                }
                cx.toast(cx.s.book_from_inside);
                Nav::Stay
            }
            () if is(&["jpg", "jpeg", "png", "bmp", "gif", "qoi"]) => {
                cx.sys.picture_of_file(i);
                Nav::Go(Id::Picture, ASKED)
            }
            () if is(&["mp3", "flac", "wav", "opus", "ogg", "m4a"]) => {
                if cx.sys.has(Part::Music) && cx.sys.play_file(i) {
                    return Nav::Go(Id::Music, 0);
                }
                cx.toast(match (cx.sys.has(Part::Audio), cx.sys.has(Part::Music) || !cx.sys.on_card()) {
                    (false, _) => cx.s.no_sound,
                    (_, true) => cx.s.not_from_inside,
                    (_, false) => cx.s.no_player,
                });
                Nav::Stay
            }
            () => {
                cx.toast(cx.s.no_app_for_it);
                Nav::Stay
            }
        }
    }
}

mod command {
    pub const OPEN: u16 = 0;
    pub const SEND: u16 = 1;
    pub const DELETE: u16 = 2;
    pub const COPY: u16 = 3;
    pub const MOVE: u16 = 4;
    pub const PUT: u16 = 5;
    pub const LET_GO: u16 = 6;
    pub const RENAME: u16 = 7;
    pub const FOLDER: u16 = 8;
}

/// Of the line that says what is carried.
const STRIP: i32 = 23;

fn put_down(cx: &mut Cx<'_>) {
    if !cx.sys.on_card() {
        cx.toast(cx.s.into_inside);
    } else if !cx.sys.fits_here() {
        cx.toast(cx.s.into_itself);
    } else if !cx.sys.put_down() {
        cx.toast(cx.s.card_busy);
    }
}

fn draw_carried(ui: &mut Ui<'_>, cx: &Cx<'_>, c: &Carried) {
    let (s, y) = (cx.s, CONTENT.bottom() - STRIP);
    let mut end = 232;
    let what = match (c.done, c.copy) {
        (Some(done), _) => {
            end = ui.c.text_right(end, y + 8, &size(done), &SMALL, Ink::Black) - 8;
            s.copying
        }
        (None, true) => s.to_copy,
        (None, false) => s.to_move,
    };
    ui.c.hline(0, y, CONTENT.w);
    let x = ui.c.text(8, y + 8, what, &SMALL, Ink::Black) + 5;
    ui.c.text_fit(x, y + 8, end - x, &c.name, &SMALL_BOLD, Ink::Black);
}

impl Screen for Files {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        cx.sys.look_in_folder();
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.files);
        let (folder, row) = cx.sys.folder_opened();
        if folder != self.seen {
            (self.seen, self.list) = (folder, ListState::at(row));
        }
        let count = cx.sys.files();
        let head = Rect::new(0, CONTENT.y, CONTENT.w, 23);
        let mut items: Str<40> = s.count(count, s.items).as_str().into();
        if cx.sys.more_files() {
            items = text!("{} {items}", s.more_items);
        }
        let left = ui.c.text_right(232, CONTENT.y + 8, &items, &SMALL, Ink::Black);
        ui.c.text_fit(8, CONTENT.y + 8, left - 16, &Self::path(cx), &SMALL_BOLD, Ink::Black);
        ui.c.hline(0, CONTENT.y + 23, CONTENT.w);
        // Back leads to the folder above first.
        let at_root = cx.sys.folder().is_empty();
        if ui.touched(head).clicked || (!at_root && ui.key(Key::Backspace)) {
            cx.sys.leave_folder();
        }
        let carried = cx.sys.carried();
        let strip = if let Some(c) = &carried {
            draw_carried(ui, cx, c);
            STRIP
        } else {
            0
        };
        let area = Rect::new(0, CONTENT.y + 24, CONTENT.w, CONTENT.h - 24 - strip);
        let event = ui.autofocus().list(area, 30, count, &mut self.list, |c, r, i, on| {
            let Some(f) = cx.sys.file(i) else { return };
            let bytes = size(f.bytes);
            let row = Row::new(&f.name).icon(if f.folder { &icons::FOLDER } else { &icons::FILE });
            draw_row(c, r, &if f.folder { row.chevron() } else { row.value(&bytes) }, on);
        });
        if count == 0 {
            let (icon, head, lines) = match cx.sys.folder_state() {
                FolderState::Ready => (&icons::APP_FILES, s.empty_folder, ""),
                FolderState::Reading => (&icons::APP_FILES, s.reading_folder, ""),
                FolderState::NoCard => (&icons::CARD_64, s.no_card, s.card_missing),
                FolderState::Failed => (&icons::CARD_64, s.card_bad, s.card_bad_why),
            };
            ui.empty(icon, head, lines, None);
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
        match carried {
            None if bar.left(s.open) => open = Some(self.list.sel()),
            Some(Carried { done: None, .. }) if bar.left(s.put_here) => put_down(cx),
            Some(Carried { done: Some(_), .. }) if bar.left(s.stop) => cx.sys.let_go(),
            _ => {}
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
        let any = cx.sys.file(self.list.sel()).is_some();
        if any {
            m.item(s.open, 'O', command::OPEN);
        }
        if cx.planned() {
            m.item(s.send_by_mesh, 'S', command::SEND);
        }
        if !cx.sys.on_card() {
            // Files of the system's own store stay as they are.
            m.item(s.delete, 'T', command::DELETE).off(s.system_file);
            return;
        }
        match cx.sys.carried() {
            None if any => _ = m.item(s.copy, 'C', command::COPY).item(s.move_it, 'X', command::MOVE),
            None => {}
            Some(Carried { done: Some(_), .. }) => _ = m.item(s.stop_copy, 'X', command::LET_GO),
            Some(_) => _ = m.item(s.put_here, 'V', command::PUT).item(s.cancel, 'X', command::LET_GO),
        }
        m.item(s.new_folder, 'N', command::FOLDER);
        if any {
            m.item(s.rename, 'E', command::RENAME).item(s.delete, 'T', command::DELETE);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let i = self.list.sel();
        match m {
            Message::Command(command::OPEN) => return self.open_file(cx, i),
            Message::Command(command::DELETE) if let Some(f) = cx.sys.file(i) => {
                let id = cx.sys.trash_file(i);
                cx.toast_file(if f.folder { cx.s.folder_deleted } else { cx.s.file_deleted }, id);
            }
            Message::Command(c @ (command::COPY | command::MOVE)) => {
                if !cx.sys.pick_up(i, c == command::COPY) {
                    cx.toast(cx.s.card_busy);
                }
            }
            Message::Command(command::PUT) => put_down(cx),
            Message::Command(command::LET_GO) => cx.sys.let_go(),
            Message::Command(command::RENAME) if cx.sys.file(i).is_some() => return What::File(i).ask(),
            Message::Command(command::FOLDER) => return What::Folder.ask(),
            Message::Chosen(i) => {
                cx.sys.use_card(i == 0);
            }
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.list, self.seen, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.list, self.seen) = (restore_list(r), r.0[2]);
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        text!("{}", Self::path(cx))
    }
}
