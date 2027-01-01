//! `17e-vpn` to `17n-vpn-no-files`: the tunnel, entering one, and one from the card.

use super::Id;
use crate::screen::{Cx, Message, Nav, Question, Screen};
use crate::services::{VpnFault, VpnFile, VpnForm, VpnSearch, VpnState, VpnWay};
use crate::strings::{Strings, size};
use hand_ui::font::{SMALL, SMALL_BOLD, UI};
use hand_ui::tokens::layout::ROW;
use hand_ui::{Button, CONTENT, Edit, Ink, ListEvent, ListState, Menu, Rect, Row, Str, Ui, draw_row, icons, text};

// Of the menu, and of the questions.
const CHANGE: u16 = 0;
const COPY: u16 = 1;
const FORGET: u16 = 2;
const CARD: u16 = 3;

/// Between two lines about it.
const LEAD: i32 = 15;

/// A name, and what there is to say, in one line.
fn line(ui: &mut Ui<'_>, y: &mut i32, name: &str, what: &str) {
    ui.c.label(8, *y, 102, name, &SMALL_BOLD, Ink::Black);
    ui.c.label(112, *y, 124, what, &SMALL, Ink::Black);
    *y += LEAD;
}

/// "vpn.example.org:51820"
fn server(v: &VpnState) -> Str<72> {
    text!("{}:{}", v.host, v.port)
}

/// The state, and how everything can be reached again.
#[derive(Default)]
pub struct Vpn;

impl Screen for Vpn {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.vpn);
        let Some(v) = cx.sys.vpn() else {
            ui.empty(&icons::APP_VAULT, s.vpn_none, s.vpn_none_how, None);
            let mut bar = ui.bar();
            let edit = bar.left(s.vpn_by_hand);
            return if bar.right(s.vpn_from_card) {
                Nav::Go(Id::VpnFiles, 0)
            } else if edit {
                Nav::Go(Id::VpnEdit, 0)
            } else {
                Nav::Stay
            };
        };
        let mut area = CONTENT;
        let row = Row::new(s.vpn).second(s.vpn_ways[v.way as usize]).bold().toggle(v.on);
        if ui.autofocus().row(area.take_top(ROW), &row).clicked {
            cx.sys.set_vpn(!v.on, v.all);
        }
        let alone = v.all || v.every;
        let row = Row::new(s.vpn_all.0).second(if v.every { s.vpn_every } else { s.vpn_all.1 }).toggle(alone).last();
        if ui.row(area.take_top(ROW), &row).clicked {
            if v.every {
                cx.toast(s.vpn_every);
            } else {
                cx.sys.set_vpn(v.on, !v.all);
            }
        }
        ui.c.fill(Rect::new(0, area.y - 1, area.w, 2), Ink::Black);
        let mut y = area.y + 11;
        if !v.host.is_empty() {
            line(ui, &mut y, s.vpn_endpoint, &server(&v));
            line(ui, &mut y, s.vpn_address, &v.address);
            let agreed: Str<24> = v.agreed.map_or(s.vpn_never.into(), |m| text!("{} {}", s.age(m), s.ago));
            line(ui, &mut y, s.vpn_agreed, &agreed);
            line(ui, &mut y, s.vpn_bytes[0], &size(v.came));
            line(ui, &mut y, s.vpn_bytes[1], &size(v.went));
            line(ui, &mut y, s.vpn_shared_key, s.vpn_shared[usize::from(v.shared)]);
            // A tap copies it, as an address of Reticulum.
            if ui.touched(Rect::new(0, y - 4, 240, 47)).clicked {
                ui.copy(&v.key);
            }
            y = draw_key(ui, y, s.vpn_key, &v.key);
        }
        // Why nothing works, and what helps.
        let why = match v.way {
            VpnWay::Broken => s.vpn_broken,
            VpnWay::Silent => s.vpn_silent,
            VpnWay::Off | VpnWay::Up => "",
            _ if alone => s.vpn_shut,
            _ => "",
        };
        if !why.is_empty() {
            ui.c.dots(8, y, 224, Ink::Black);
            ui.c.prose((8, y + 7), 224, 13, why, &SMALL, Ink::Black, hand_ui::BAR_TOP - 3);
        }
        let mut bar = ui.bar();
        let change = bar.left(s.vpn_change);
        if bar.right(s.vpn_from_card) {
            Nav::Go(Id::VpnFiles, 0)
        } else if change {
            Nav::Go(Id::VpnEdit, 0)
        } else {
            Nav::Stay
        }
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        let Some(v) = cx.sys.vpn() else { return };
        m.item(s.vpn_change, 'E', CHANGE).item(s.vpn_from_card, 'O', CARD);
        if !v.key.is_empty() {
            m.item(s.vpn_copy, 'A', COPY);
        }
        m.group().item(s.vpn_forget, 'T', FORGET);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let s = cx.s;
        match m {
            Message::Command(CHANGE) => return Nav::Go(Id::VpnEdit, 0),
            Message::Command(CARD) => return Nav::Go(Id::VpnFiles, 0),
            Message::Command(COPY) => {
                let key = cx.sys.vpn().unwrap_or_default().key;
                cx.copy(&key);
            }
            Message::Command(_) => {
                let (head, body) = (s.vpn_forget, s.vpn_forget_ask.into());
                cx.ask(Question { id: 0, head, body, icon: Some(&icons::ALERT), yes: s.forget });
            }
            Message::Confirmed(_) => cx.sys.forget_vpn(),
            _ => {}
        }
        Nav::Stay
    }
}

/// What the server's owner has told: of this side, and of the other.
#[derive(Default)]
pub struct VpnEdit {
    form: VpnForm,
    /// Of the fields on the open tab.
    edits: [Edit; 6],
    tab: usize,
}

/// The line of a field, below the tabs.
const fn field(i: i32) -> Rect {
    Rect::new(98, CONTENT.y + 32 + 31 * i, 134, 26)
}

impl VpnEdit {
    fn show(&mut self, tab: usize) {
        let f = &self.form;
        self.tab = tab;
        self.edits = match tab {
            0 => [&*f.own, &f.address, &f.dns, &f.mtu, "", ""],
            _ => [&*f.peer, &f.shared, &f.nets, &f.host, &f.port, &f.keep],
        }
        .map(Edit::at_end);
    }

    fn interface(&mut self, ui: &mut Ui<'_>, s: &Strings, old: &VpnState) {
        let f = &mut self.form;
        let [own, address, dns, mtu, ..] = &mut self.edits;
        names(ui, &[s.vpn_own, s.vpn_address, s.vpn_dns, s.vpn_mtu]);
        let hint = if old.key.is_empty() { s.vpn_optional } else { s.vpn_stays };
        ui.secret_field(field(0), own, &mut f.own, hint);
        ui.field(field(1), address, &mut f.address, "10.0.0.2/24");
        ui.field(field(2), dns, &mut f.dns, s.vpn_optional);
        ui.number_field(field(3), mtu, &mut f.mtu, "1420");
        let y = field(4).y + 4;
        ui.c.dots(8, y, 224, Ink::Black);
        if old.key.is_empty() {
            ui.c.prose((8, y + 8), 224, 14, s.vpn_own_why, &SMALL, Ink::Black, hand_ui::BAR_TOP - 3);
        } else {
            draw_key(ui, y + 10, s.vpn_key, &old.key);
        }
    }

    fn peer(&mut self, ui: &mut Ui<'_>, s: &Strings, old: &VpnState) {
        let f = &mut self.form;
        let [peer, shared, nets, host, port, keep] = &mut self.edits;
        names(ui, &[s.vpn_peer, s.vpn_shared_key, s.vpn_nets, s.vpn_host, s.vpn_port]);
        ui.field(field(0), peer, &mut f.peer, "");
        let hint = if old.shared { s.vpn_stays } else { s.vpn_optional };
        ui.secret_field(field(1), shared, &mut f.shared, hint);
        ui.field(field(2), nets, &mut f.nets, "0.0.0.0/0");
        ui.field(field(3), host, &mut f.host, s.post_server_hint);
        ui.number_field(field(4), port, &mut f.port, "51820");
        let r = field(5);
        ui.c.label(8, r.y + 9, 160, s.vpn_keep, &SMALL_BOLD, Ink::Black);
        ui.number_field(Rect::new(r.right() - 56, r.y, 56, r.h), keep, &mut f.keep, "0");
    }
}

fn names(ui: &mut Ui<'_>, names: &[&str]) {
    for (i, name) in (0..).zip(names) {
        ui.c.label(8, field(i).y + 9, 88, name, &SMALL_BOLD, Ink::Black);
    }
}

/// A key in two lines. Returns where the next thing can be.
fn draw_key(ui: &mut Ui<'_>, mut y: i32, name: &str, key: &str) -> i32 {
    ui.c.label(8, y, 224, name, &SMALL_BOLD, Ink::Black);
    let (one, two) = key.split_at_checked(22).unwrap_or((key, ""));
    let lead = if ui.c.is_large() { 17 } else { 15 };
    for part in [one, two] {
        y += lead;
        ui.c.label(8, y, 224, part, &UI, Ink::Black);
    }
    y + 18
}

impl Screen for VpnEdit {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        self.form = cx.sys.vpn_form();
        self.show(0);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.vpn);
        let old = cx.sys.vpn().unwrap_or_default();
        let mut tab = self.tab;
        if ui.tabs(CONTENT.y, &s.vpn_tabs, &mut tab, CONTENT) {
            self.show(tab);
        }
        if self.form.address.is_empty() || self.tab == 1 && self.form.peer.is_empty() {
            ui.autofocus();
        }
        match self.tab {
            0 => self.interface(ui, s, &old),
            _ => self.peer(ui, s, &old),
        }
        if ui.bar().left(s.save) {
            match cx.sys.save_vpn(&self.form) {
                Ok(()) => return Nav::Back,
                Err(why) => {
                    match why {
                        VpnFault::Own | VpnFault::Address | VpnFault::Dns | VpnFault::Mtu => self.show(0),
                        VpnFault::Locked | VpnFault::NotKept => {}
                        _ => self.show(1),
                    }
                    cx.toast(s.vpn_faults[why as usize]);
                }
            }
        }
        Nav::Stay
    }

    fn leave(&mut self, _: &mut Cx<'_>) {
        self.form.shared.clear();
        self.form.own.clear();
    }
}

/// The `.conf` files of the card.
#[derive(Default)]
pub struct VpnFiles(ListState);

impl Screen for VpnFiles {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        cx.sys.look_for_vpns();
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.vpn_files);
        let (state, count) = (cx.sys.vpn_search(), (0..).take_while(|i| cx.sys.vpn_found(*i).is_some()).count());
        if count == 0 {
            let (head, how) = match state {
                VpnSearch::Looking => {
                    ui.c.label(8, CONTENT.y + 12, 224, s.vpn_looking, &UI, Ink::Black);
                    return Nav::Stay;
                }
                VpnSearch::NoCard => (s.no_card, s.vpn_no_files_how[1]),
                _ => (s.vpn_no_files, s.vpn_no_files_how[0]),
            };
            ui.empty(&icons::APP_VAULT, head, how, None);
            return if ui.bar().left(s.vpn_by_hand) { Nav::Replace(Id::VpnEdit, 0) } else { Nav::Stay };
        }
        let area = Rect::new(0, CONTENT.y, CONTENT.w, count as i32 * ROW);
        let opened = ui.autofocus().list(area, ROW, count, &mut self.0, |c, r, i, on| {
            let Some(f) = cx.sys.vpn_found(i) else { return };
            draw_row(
                c,
                r,
                &Row::new(&f.name).second(if f.folder.is_empty() { s.card } else { &f.folder }).chevron(),
                on,
            );
        });
        let why = if state == VpnSearch::Full { s.vpn_more_files } else { s.vpn_files_why };
        ui.c.prose((8, area.bottom() + 10), 224, 13, why, &SMALL, Ink::Black, hand_ui::BAR_TOP - 3);
        match opened {
            Some(ListEvent::Open(i)) if cx.sys.open_vpn_found(i) => Nav::Replace(Id::VpnOpened, 1),
            _ => Nav::Stay,
        }
    }
}

/// What a file of the card says, before it is taken.
#[derive(Default)]
pub struct VpnOpened {
    /// It was taken. The file is still there.
    taken: bool,
    /// It was chosen in [`VpnFiles`], whose place this has taken.
    listed: bool,
}

impl VpnOpened {
    fn back(&self) -> Nav {
        if self.listed { Nav::Replace(Id::VpnFiles, 0) } else { Nav::Back }
    }
}

impl Screen for VpnOpened {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.listed = arg == 1;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.vpn_new);
        if self.taken {
            ui.empty(&icons::APP_VAULT, s.vpn_taken, s.vpn_delete_why, None);
            let mut bar = ui.bar();
            let delete = bar.left(Button::new(s.vpn_delete).enter());
            if delete {
                cx.sys.close_vpn_file(true);
            }
            return match bar.right(s.keep) || delete {
                true if self.listed => Nav::Back,
                true => Nav::Replace(Id::Vpn, 0),
                false => Nav::Stay,
            };
        }
        let v = match cx.sys.vpn_file() {
            VpnFile::Ready(v) => v,
            VpnFile::Reading => {
                ui.c.label(8, CONTENT.y + 12, 224, s.reading, &UI, Ink::Black);
                return Nav::Stay;
            }
            VpnFile::Nothing => return Nav::Back,
            VpnFile::Refused(why) => {
                ui.empty(&icons::APP_VAULT, s.vpn_refused_head, &why, None);
                let back = ui.bar().left(Button::new(s.back).enter());
                return if back { self.back() } else { Nav::Stay };
            }
        };
        let mut y = CONTENT.y + 12;
        line(ui, &mut y, s.vpn_endpoint, &server(&v));
        line(ui, &mut y, s.vpn_address, &v.address);
        line(ui, &mut y, s.vpn_nets, s.vpn_leads[usize::from(v.every)]);
        line(ui, &mut y, s.vpn_shared_key, s.vpn_shared[usize::from(v.shared)]);
        ui.c.dots(8, y + 2, 224, Ink::Black);
        let there = cx.sys.vpn().is_some();
        ui.c.prose((8, y + 12), 224, 15, s.vpn_take_why[usize::from(there)], &UI, Ink::Black, hand_ui::BAR_TOP - 3);
        let mut bar = ui.bar();
        if bar.left(Button::new(s.vpn_take).enter()) {
            match cx.sys.take_vpn_file() {
                Ok(()) => self.taken = true,
                Err(why) => cx.toast(s.vpn_faults[why as usize]),
            }
        }
        if bar.right(s.cancel) { self.back() } else { Nav::Stay }
    }

    fn leave(&mut self, cx: &mut Cx<'_>) {
        cx.sys.close_vpn_file(false);
    }
}
