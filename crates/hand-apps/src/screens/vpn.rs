//! `17e-vpn` to `17h-vpn-file`: the tunnel, entering one, and one from the card.

use super::Id;
use crate::screen::{Cx, Message, Nav, Question, Screen};
use crate::services::{VpnFile, VpnForm, VpnState, VpnWay};
use crate::strings::size;
use hand_ui::font::{SMALL, SMALL_BOLD, UI};
use hand_ui::tokens::layout::ROW;
use hand_ui::{Button, CONTENT, Edit, Ink, Menu, Rect, Row, Str, Ui, icons, text};

// Of the menu, and of the questions.
const CHANGE: u16 = 0;
const COPY: u16 = 1;
const FORGET: u16 = 2;

/// Between two lines about it.
const LEAD: i32 = 17;

/// A name, and what there is to say, in one line.
fn line(ui: &mut Ui<'_>, y: &mut i32, name: &str, what: &str) {
    ui.c.label(8, *y, 72, name, &SMALL_BOLD, Ink::Black);
    ui.c.label(82, *y, 150, what, &SMALL, Ink::Black);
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
            return if bar.right(s.files) {
                Nav::Go(Id::Files, 0)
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
            line(ui, &mut y, s.post_server, &server(&v));
            line(ui, &mut y, s.vpn_address, &v.address);
            let agreed: Str<24> = v.agreed.map_or(s.vpn_never.into(), |m| text!("{} {}", s.age(m), s.ago));
            line(ui, &mut y, s.vpn_agreed, &agreed);
            line(ui, &mut y, s.vpn_bytes, &text!("{} / {}", size(v.came), size(v.went)) as &Str<32>);
            line(ui, &mut y, s.vpn_quantum, s.vpn_shared[usize::from(v.shared)]);
            ui.c.label(8, y, 224, s.vpn_key, &SMALL_BOLD, Ink::Black);
            // A tap copies it, as an address of Reticulum.
            if ui.touched(Rect::new(0, y - 4, 240, LEAD + 30)).clicked {
                ui.copy(&v.key);
            }
            let (one, two) = v.key.split_at_checked(22).unwrap_or((&v.key, ""));
            let lead = if ui.c.is_large() { 17 } else { 15 };
            for part in [one, two] {
                y += lead;
                ui.c.label(8, y, 224, part, &UI, Ink::Black);
            }
            y += 20;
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
            ui.c.paragraph(8, y + 7, 224, 13, why, &SMALL, Ink::Black);
        }
        if ui.bar().left(s.vpn_change) { Nav::Go(Id::VpnEdit, 0) } else { Nav::Stay }
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        let Some(v) = cx.sys.vpn() else { return };
        m.item(s.vpn_change, 'E', CHANGE);
        if !v.key.is_empty() {
            m.item(s.vpn_copy, 'A', COPY);
        }
        m.group().item(s.vpn_forget, 'T', FORGET);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let s = cx.s;
        match m {
            Message::Command(CHANGE) => return Nav::Go(Id::VpnEdit, 0),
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

/// All that a server's owner has told.
#[derive(Default)]
pub struct VpnEdit {
    form: VpnForm,
    edits: [Edit; 8],
    /// There is a shared key already.
    shared: bool,
}

impl Screen for VpnEdit {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        self.form = cx.sys.vpn_form();
        self.shared = cx.sys.vpn().is_some_and(|v| v.shared);
        let f = &self.form;
        self.edits = [&*f.host, &f.port, &f.peer, "", &f.address, &f.dns, &f.nets, &f.keep].map(Edit::at_end);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.vpn);
        let f = &mut self.form;
        let [host, port, peer, shared, address, dns, nets, keep] = &mut self.edits;
        let names = [s.post_server, s.vpn_peer, s.vpn_shared_key, s.vpn_address, s.vpn_dns, s.vpn_nets, s.vpn_port];
        for (i, name) in names.into_iter().enumerate() {
            ui.c.label(8, CONTENT.y + 14 + 31 * i as i32, 62, name, &SMALL_BOLD, Ink::Black);
        }
        let at = |i: i32| Rect::new(74, CONTENT.y + 5 + 31 * i, 158, 26);
        if f.host.is_empty() {
            ui.autofocus();
        }
        ui.field(at(0), host, &mut f.host, s.post_server_hint);
        ui.field(at(1), peer, &mut f.peer, s.vpn_peer_hint);
        ui.secret_field(at(2), shared, &mut f.shared, s.vpn_shared_hint[usize::from(self.shared)]);
        ui.field(at(3), address, &mut f.address, "10.0.0.2/24");
        ui.field(at(4), dns, &mut f.dns, s.vpn_dns_hint);
        ui.field(at(5), nets, &mut f.nets, s.vpn_nets_hint);
        let last = at(6).y;
        ui.number_field(Rect::new(74, last, 62, 26), port, &mut f.port, "51820");
        ui.c.label(144, last + 9, 46, s.vpn_keep, &SMALL_BOLD, Ink::Black);
        ui.number_field(Rect::new(192, last, 40, 26), keep, &mut f.keep, "0");
        if ui.bar().left(s.save) {
            match cx.sys.save_vpn(f) {
                Ok(()) => return Nav::Back,
                Err(why) => cx.toast(s.vpn_faults[why as usize]),
            }
        }
        Nav::Stay
    }

    fn leave(&mut self, _: &mut Cx<'_>) {
        self.form.shared.clear();
    }
}

/// What a file of the card says, before it is taken.
#[derive(Default)]
pub struct VpnOpened {
    /// It was taken. The file is still there.
    taken: bool,
}

impl Screen for VpnOpened {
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
            return if bar.right(s.keep) || delete { Nav::Replace(Id::Vpn, 0) } else { Nav::Stay };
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
                return if back { Nav::Back } else { Nav::Stay };
            }
        };
        let mut y = CONTENT.y + 12;
        line(ui, &mut y, s.post_server, &server(&v));
        line(ui, &mut y, s.vpn_address, &v.address);
        line(ui, &mut y, s.vpn_nets, s.vpn_leads[usize::from(v.every)]);
        line(ui, &mut y, s.vpn_quantum, s.vpn_shared[usize::from(v.shared)]);
        ui.c.dots(8, y + 2, 224, Ink::Black);
        let there = cx.sys.vpn().is_some();
        ui.c.paragraph(8, y + 12, 224, 15, s.vpn_take_why[usize::from(there)], &UI, Ink::Black);
        let mut bar = ui.bar();
        if bar.left(Button::new(s.vpn_take).enter()) {
            match cx.sys.take_vpn_file() {
                Ok(()) => self.taken = true,
                Err(why) => cx.toast(s.vpn_faults[why as usize]),
            }
        }
        if bar.right(s.cancel) { Nav::Back } else { Nav::Stay }
    }

    fn leave(&mut self, cx: &mut Cx<'_>) {
        cx.sys.close_vpn_file(false);
    }
}
