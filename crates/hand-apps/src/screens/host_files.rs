//! `54-host-files`: the files of a host, one folder at a time, and one on its
//! way to the card or from it.

use super::Id;
use super::launcher::LookUp;
use super::parts::{Chosen, over, restore_list, save_list};
use super::rename::{What, host_row};
use super::terminal::Watch;
use crate::screen::{Cx, Message, Nav, Notice, Question, Reply, Resume, Screen};
use crate::services::{Carried, FarKind, FarNews, Ferry, Link};
use crate::strings::size;
use hand_ui::font::{Font, SMALL, SMALL_BOLD};
use hand_ui::{
    Button, CONTENT, Ink, Key, ListEvent, ListState, Menu, Rect, Request, Row, Str, Ui, draw_row, icons, text,
};

const ROW: i32 = 30;
/// Of the line that says what is on its way.
const STRIP: i32 = 23;
/// A question that is about no row: their ids have 24 bits, and the shell has
/// some of its own at the end.
const REPLACE: u32 = 1 << 24;

mod command {
    pub const OPEN: u16 = 0;
    pub const PUT: u16 = 1;
    pub const LET_GO: u16 = 2;
    pub const STOP: u16 = 3;
    pub const UPLOAD: u16 = 4;
    pub const FOLDER: u16 = 5;
    pub const RENAME: u16 = 6;
    pub const DELETE: u16 = 7;
    pub const READ: u16 = 8;
    pub const HOSTS: u16 = 9;
    pub const CLOSE: u16 = 10;
    pub const AGAIN: u16 = 11;
}

#[derive(Default)]
pub struct HostFiles {
    list: ListState,
    /// The folder that the list belongs to.
    seen: u32,
    look_up: LookUp,
    chosen: Chosen<Str<64>>,
    watch: Watch,
}

/// The end of a path is what tells it from others.
fn tail<'p>(path: &'p str, font: &Font, room: i32) -> (&'static str, &'p str) {
    let mut rest = path;
    while font.width(rest) > room - font.width("…") {
        let Some(at) = rest.char_indices().skip(1).map(|c| c.0).find(|i| rest[*i..].starts_with('/')) else { break };
        rest = &rest[at..];
    }
    (if rest.len() < path.len() { "…" } else { "" }, rest)
}

/// What waits to be put into a folder of the host.
fn to_send(cx: &Cx<'_>) -> Option<Carried> {
    cx.sys.carried().filter(|c| c.copy && c.done.is_none())
}

fn draw_ferry(ui: &mut Ui<'_>, cx: &Cx<'_>, f: &Ferry) {
    let y = CONTENT.bottom() - STRIP;
    ui.c.hline(0, y, CONTENT.w);
    let far: Str<12> = match f.all {
        0 => size(f.done),
        all => text!("{} %", f.done.min(all).saturating_mul(100) / all),
    };
    if let Some(w) = f.done.min(f.all).saturating_mul(CONTENT.w as u64).checked_div(f.all) {
        ui.c.fill(Rect::new(0, y, w as i32, 3), Ink::Black);
    }
    let end = ui.c.text_right(232, y + 8, &far, &SMALL, Ink::Black) - 8;
    let x = ui.c.text(8, y + 8, if f.up { cx.s.far_sending } else { cx.s.far_getting }, &SMALL, Ink::Black) + 5;
    ui.c.text_fit(x, y + 8, end - x, &f.name, &SMALL_BOLD, Ink::Black);
}

fn put_here(cx: &mut Cx<'_>, replace: bool) {
    if !cx.sys.send_to_host(replace) {
        cx.toast(cx.s.far_busy);
    }
}

impl HostFiles {
    fn open_row(&mut self, cx: &mut Cx<'_>, i: usize) -> Nav {
        if matches!(cx.sys.link(), Link::Closed(_)) {
            return self.watch.connect_again(cx);
        }
        if let Some(f) = cx.sys.host_file(i) {
            if f.kind == FarKind::Other {
                cx.toast(cx.s.far_troubles[5]);
            } else if !cx.sys.open_host_file(f.id) {
                cx.toast(cx.s.far_busy);
            }
        }
        Nav::Stay
    }

    /// What was done, and how the connection goes.
    fn hear(&mut self, cx: &mut Cx<'_>) -> Nav {
        match cx.sys.host_news() {
            Some(FarNews::Said(t)) => cx.toast(&t),
            Some(FarNews::Exists(name)) => {
                let [a, b] = cx.s.replace_far_ask;
                let body = text!("{a}{name}{b}");
                cx.ask(Question { id: REPLACE, head: cx.s.replace_far_head, body, icon: None, yes: cx.s.replace });
            }
            None => {}
        }
        self.watch.follow(cx)
    }
}

impl Screen for HostFiles {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        self.watch = Watch::begin(cx);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(&cx.sys.name());
        let (folder, row) = cx.sys.host_folder_opened();
        if folder != self.seen {
            (self.seen, self.list, self.chosen) = (folder, ListState::at(row), Chosen::default());
        }
        let count = cx.sys.host_files();
        let name = |cx: &Cx<'_>, i| cx.sys.host_file(i).map(|f| f.name);
        if let Some(i) = self.chosen.find(self.list.sel(), count, |i| name(cx, i)) {
            self.list.follow(i);
        }
        let link = cx.sys.link();
        let (open, closed) = (link == Link::Open, matches!(link, Link::Closed(_)));
        let (path, ferry) = (cx.sys.host_folder(), cx.sys.ferry());
        let waits = !closed && ferry.is_none() && (!open || cx.sys.host_is_busy());
        let mut items: Str<40> = s.count(count, s.items).as_str().into();
        if waits {
            items = (if open { s.reading_folder } else { s.connecting }).into();
        } else if cx.sys.more_host_files() {
            items = text!("{} {items}", s.more_items);
        }
        let left = ui.c.text_right(232, CONTENT.y + 8, &items, &SMALL, Ink::Black);
        let (cut, rest) = tail(&path, &SMALL_BOLD, left - 16);
        ui.c.text_fit(8, CONTENT.y + 8, left - 16, &text!("{cut}{rest}") as &Str<100>, &SMALL_BOLD, Ink::Black);
        ui.c.hline(0, CONTENT.y + 23, CONTENT.w);
        // Back leads to the folder above first.
        let head = Rect::new(0, CONTENT.y, CONTENT.w, 23);
        let has_above = open && path.len() > 1;
        if (ui.touched(head).clicked || (has_above && ui.key(Key::Backspace))) && has_above {
            // While something is on its way one stays here.
            if !cx.sys.leave_host_folder() {
                cx.toast(s.far_busy);
            }
        }
        let carried = to_send(cx).filter(|_| open);
        let y = CONTENT.bottom() - STRIP;
        if let Some(f) = &ferry {
            draw_ferry(ui, cx, f);
        } else if let Some(c) = &carried {
            ui.c.hline(0, y, CONTENT.w);
            let x = ui.c.text(8, y + 8, s.to_copy, &SMALL, Ink::Black) + 5;
            ui.c.text_fit(x, y + 8, 232 - x, &c.name, &SMALL_BOLD, Ink::Black);
        }
        let strip = if ferry.is_some() || carried.is_some() { STRIP } else { 0 };
        let area = Rect::new(0, CONTENT.y + 24, CONTENT.w, CONTENT.h - 24 - strip);
        let event = ui.autofocus().list(area, ROW, count, &mut self.list, |c, r, i, on| {
            let Some(f) = cx.sys.host_file(i) else { return };
            let bytes = size(f.bytes);
            let row = Row::new(&f.name);
            let row = match f.kind {
                FarKind::Folder => row.icon(&icons::FOLDER).chevron(),
                FarKind::Link => row.icon(&icons::FORWARD),
                FarKind::File => row.icon(&icons::FILE).value(&bytes),
                FarKind::Other => row.icon(&icons::FILE),
            };
            draw_row(c, r, &row, on);
        });
        if let Some(c) = ui.typed()
            && let Some(i) = self.look_up.letter(c, ui.now, count, |i| name(cx, i).unwrap_or_default())
        {
            self.list.select(i);
        }
        let chosen = cx.sys.host_file(self.list.sel());
        self.chosen.note(chosen.map(|f| f.name));
        if count == 0 && open && !waits {
            ui.empty(&icons::APP_FILES, s.empty_folder, "", None);
        }
        let mut go = match event {
            Some(ListEvent::Open(i)) => Some(i),
            Some(ListEvent::Hold(_)) => {
                ui.request(Request::Menu);
                None
            }
            None => None,
        };
        let mut bar = ui.bar();
        if closed {
            if bar.left(s.connect_again) {
                return self.watch.connect_again(cx);
            }
        } else if !open {
            _ = bar.left(Button::new(s.connecting).disabled(s.connecting));
        } else if ferry.is_some() {
            if bar.left(s.stop) {
                cx.sys.stop_ferry();
            }
        } else if carried.is_some() {
            if bar.left(s.put_here) {
                put_here(cx, false);
            }
        } else {
            let is_file = chosen.is_some_and(|f| f.kind == FarKind::File);
            if bar.left(over(s, count, if is_file { s.download } else { s.open })) {
                go = Some(self.list.sel());
            }
        }
        if bar.left(Button::only(&icons::MENU, s.menu_word)) {
            ui.request(Request::Menu);
        }
        go.map_or(Nav::Stay, |i| self.open_row(cx, i))
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        if cx.sys.link() != Link::Open {
            m.item(s.connect_again, 'R', command::AGAIN).item(s.hosts, 'H', command::HOSTS);
            return;
        }
        let chosen = cx.sys.host_file(self.list.sel());
        if let Some(f) = chosen {
            m.item(if f.kind == FarKind::File { s.download } else { s.open }, 'O', command::OPEN);
        }
        if cx.sys.ferry().is_some() {
            m.item(s.stop, 'X', command::STOP);
        } else if to_send(cx).is_some() {
            m.item(s.put_here, 'V', command::PUT).item(s.cancel, 'X', command::LET_GO);
        } else {
            m.item(s.upload, 'V', command::UPLOAD);
        }
        m.item(s.new_folder, 'N', command::FOLDER);
        if chosen.is_some() {
            m.item(s.rename, 'E', command::RENAME).item(s.delete, 'T', command::DELETE);
        }
        m.item(s.read_again, 'R', command::READ);
        m.group().item(s.hosts, 'H', command::HOSTS).item(s.disconnect, 'D', command::CLOSE);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let chosen = cx.sys.host_file(self.list.sel());
        match m {
            Message::Command(command::OPEN) => return self.open_row(cx, self.list.sel()),
            Message::Command(command::PUT) => put_here(cx, false),
            Message::Command(command::LET_GO) => cx.sys.let_go(),
            Message::Command(command::STOP) => cx.sys.stop_ferry(),
            Message::Command(command::UPLOAD) => {
                cx.toast(cx.s.upload_how);
                return Nav::Go(Id::Files, 0);
            }
            Message::Command(command::FOLDER) => return What::HostFolder.ask(),
            Message::Command(command::RENAME) if let Some(f) = chosen => return What::HostFile(f.id).ask(),
            Message::Command(command::DELETE) if let Some(f) = chosen => {
                let [a, b] = cx.s.delete_far_ask;
                let (body, head) = (text!("{a}{}{b}", f.name), cx.s.delete_far_head);
                cx.ask(Question { id: f.id, head, body, icon: Some(&icons::ALERT), yes: cx.s.delete });
            }
            Message::Command(command::READ) => cx.sys.read_host_folder(),
            Message::Command(command::HOSTS) => return Nav::Replace(Id::Hosts, 0),
            Message::Command(command::CLOSE) => {
                self.watch.told = true;
                cx.sys.disconnect();
                return Nav::Replace(Id::Hosts, 0);
            }
            Message::Command(command::AGAIN) => return self.watch.connect_again(cx),
            Message::Confirmed(REPLACE) => put_here(cx, true),
            Message::Confirmed(id) => {
                if host_row(cx, id).is_none() || !cx.sys.delete_host_file(id) {
                    cx.toast(cx.s.far_busy);
                }
            }
            Message::Notice(Notice::Changed) | Message::Reply(Reply::Done) => return self.hear(cx),
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.list, self.seen, self.watch.again.into())
    }

    fn restore(&mut self, cx: &mut Cx<'_>, r: &Resume) {
        (self.list, self.seen) = (restore_list(r), r.0[2]);
        self.watch = Watch::begin(cx);
        self.watch.restore(cx, r.0[3] != 0);
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.sys.name()
    }
}
