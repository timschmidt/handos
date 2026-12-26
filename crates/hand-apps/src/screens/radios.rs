//! `10-radios` and `17-wifi`: every transmitter, and joining a network.

use super::Id;
use crate::screen::{Cx, Nav, Screen};
use crate::services::{Flag, Radio};
use hand_ui::font::{SMALL, SMALL_BOLD};
use hand_ui::tokens::layout::ROW;
use hand_ui::{
    Button, CONTENT, Dialog, Edit, Ink, Key, ListEvent, ListState, Rect, Row, Str, Ui, draw_progress, draw_row, icons,
    signal_bars, text,
};

#[derive(Default)]
pub struct Radios;

impl Screen for Radios {
    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.s.radios.into()
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let mut nav = Nav::Stay;
        ui.title_back(s.radios);
        let mut area = CONTENT;
        let plane = cx.sys.flag(Flag::Aeroplane);
        if ui.autofocus().row(area.take_top(ROW), &Row::new(s.aeroplane).toggle(plane).bold()).clicked {
            cx.sys.set_flag(Flag::Aeroplane, !plane);
        }
        ui.c.fill(area.take_top(2), Ink::Black);
        for r in Radio::ALL {
            let st = cx.sys.radio(r);
            let name = match r {
                Radio::Wifi => s.wifi,
                Radio::Bluetooth => s.bluetooth,
                Radio::Mesh => s.lora_mesh,
                Radio::Cellular => s.cellular,
                Radio::Gps => s.gps,
            };
            let mut row = Row::new(name).second(&st.detail);
            if let Some(on) = st.on {
                row = row.toggle(on);
            }
            let hit = ui.row(area.take_top(ROW), &row);
            // A hold opens the radio's own page; so does Details.
            if hit.held && r == Radio::Wifi {
                nav = Nav::Go(Id::Wifi, 0);
            } else if hit.clicked
                && let Some(on) = st.on
            {
                cx.sys.set_radio(r, !on);
            }
        }
        let y = area.y + 8;
        ui.c.text(8, y, s.radio_power, &SMALL_BOLD, Ink::Black);
        let measured = Radio::ALL.iter().any(|r| cx.sys.radio(*r).share != 0);
        if !measured {
            ui.c.text(8, y + 15, s.not_measured, &SMALL, Ink::Black);
        }
        for (i, (r, name)) in [(Radio::Mesh, s.lora), (Radio::Wifi, s.wifi), (Radio::Gps, s.gps)].iter().enumerate() {
            if !measured {
                break;
            }
            let y = y + 15 + 13 * i as i32;
            let share = cx.sys.radio(*r).share;
            ui.c.text(8, y, name, &SMALL, Ink::Black);
            draw_progress(&mut ui.c, Rect::new(60, y, 140, 8), share.into(), 100);
            ui.c.text_right(232, y, &text!("{share}%") as &Str<8>, &SMALL, Ink::Black);
        }
        let mut bar = ui.bar();
        if bar.left(s.region) {
            cx.toast(s.not_yet);
        }
        if bar.left(s.details) {
            nav = Nav::Go(Id::Wifi, 0);
        }
        nav
    }
}

#[derive(Default)]
pub struct Wifi {
    list: ListState,
}

impl Screen for Wifi {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        ui.title_back(cx.s.wifi);
        let mut area = CONTENT;
        let st = cx.sys.radio(Radio::Wifi);
        let on = st.on == Some(true);
        let row = Row::new(cx.s.wifi).bold().last();
        let row = if st.on.is_some() { row.toggle(on) } else { row.second(&st.detail) };
        if ui.row(area.take_top(ROW), &row).clicked && st.on.is_some() {
            cx.sys.set_radio(Radio::Wifi, !on);
        }
        // The rule takes the row's last line, so that whole rows fit below.
        ui.c.fill(Rect::new(0, area.y - 1, area.w, 2), Ink::Black);
        area.take_top(1);
        let count = if on { cx.sys.networks() } else { 0 };
        let opened = ui.autofocus().list(area, ROW, count, &mut self.list, |c, r, i, sel| {
            let Some(n) = cx.sys.network(i) else { return };
            let mut row = Row::new(&n.name).second(&n.state);
            if n.connected {
                row = row.bold();
            }
            draw_row(c, r, &row, sel);
            let ink = if sel { Ink::White } else { Ink::Black };
            c.image(220, r.y + 10, signal_bars(n.bars), ink);
            if n.locked {
                c.image(203, r.y + 10, &icons::STATUS_LOCK, ink);
            }
        });
        if let Some(ListEvent::Open(i)) = opened
            && let Some(n) = cx.sys.network(i)
            && !n.connected
        {
            if n.locked && !n.saved {
                return Nav::Go(Id::WifiJoin, i as u32);
            }
            cx.sys.join(i, "");
        }
        Nav::Stay
    }
}

/// The password is shown as it is typed: the keyboard is small and the
/// screen is private.
#[derive(Default)]
pub struct WifiJoin {
    network: usize,
    name: Str<32>,
    password: Str<64>,
    edit: Edit,
}

impl Screen for WifiJoin {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.network = arg as usize;
        self.name = cx.sys.network(self.network).map_or(Str::new(), |n| n.name);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let head: Str<48> = text!("{} {}", cx.s.join, self.name);
        let d = Dialog { head: &head, body: cx.s.password, room: 30, y: Some(150), ..Dialog::default() };
        let buttons = [Button::new(cx.s.cancel), Button::new(cx.s.join).enter()];
        let used = ui.dialog(&d, &buttons, |ui, r| {
            let field = Rect::new(r.x + 12, r.y - 2, r.w - 24, 26);
            ui.autofocus().secret_field(field, &mut self.edit, &mut self.password, "");
        });
        match used {
            Some(1) => {
                cx.sys.join(self.network, &self.password);
                Nav::Back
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
