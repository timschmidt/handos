//! `10-radios` and `17-wifi`: every transmitter, and joining a network.

use super::Id;
use super::mesh_send::can_send;
use crate::Notice;
use crate::screen::{Cx, Message, Nav, Question, Screen};
use crate::services::{Feature, Flag, Network, Pref, Radio, System, VpnWay};
use hand_ui::tokens::layout::ROW;
use hand_ui::{
    Button, CONTENT, Dialog, Edit, Ink, Key, ListEvent, ListState, Menu, Rect, Row, Str, Ui, draw_row, icons,
    signal_bars, text,
};

/// Of a row, where its switch is.
const SWITCH_X: i32 = 190;

/// What a radio's row opens: its own page, if it has one.
pub(super) fn page_of(cx: &Cx<'_>, r: Radio) -> Option<Id> {
    match r {
        Radio::Wifi => Some(Id::Wifi),
        Radio::Gps => Some(Id::Gps),
        Radio::Mesh => cx.sys.built(Feature::App(Id::Nodes)).then_some(Id::Nodes),
        Radio::Cellular => cx.sys.built(Feature::App(Id::Phone)).then_some(Id::Phone),
        Radio::Bluetooth => Some(Id::Bluetooth),
    }
}

/// Switches a radio, or says what keeps it off. A receiver may stay on in an
/// aeroplane.
pub(super) fn set_radio(cx: &mut Cx<'_>, r: Radio, on: bool) {
    if on && r != Radio::Gps && cx.sys.flag(Flag::Aeroplane) {
        return cx.toast(cx.s.wifi_off_plane);
    }
    cx.sys.set_radio(r, on);
}

/// Why a radio is off, below the word that it is: `own` if its owner has
/// switched it off.
pub(super) fn why_off(cx: &Cx<'_>, r: Radio, own: &'static str) -> &'static str {
    let s = cx.s;
    match &*cx.sys.radio(r).detail {
        _ if cx.sys.flag(Flag::Aeroplane) => s.wifi_off_plane,
        d if d == s.off_to_save => s.off_saver_why,
        _ => own,
    }
}

/// The owner has chosen a region, and with it the first of its networks.
pub(super) fn set_region(cx: &mut Cx<'_>, region: i32) {
    cx.sys.set_pref(Pref::Region, region);
    cx.sys.set_pref(Pref::MeshPreset, 1);
}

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
            let page = page_of(cx, r).filter(|_| st.on.is_some());
            if let Some(on) = st.on {
                row = row.toggle(on);
            }
            if page.is_some() {
                row = row.chevron();
            }
            let at = area.take_top(ROW);
            // Only the switch switches, or the space bar; the rest of the row
            // opens the page.
            let space = matches!(ui.press(), Some(p) if p.key == Key::Char(' '));
            let switch = st.on.is_some() && ui.touched(Rect::new(SWITCH_X, at.y, at.w - SWITCH_X, at.h)).clicked;
            let hit = ui.row(at, &row);
            match (st.on, page) {
                // Switching this one on is sending.
                (Some(false), page)
                    if r == Radio::Cellular && !plane && (switch || (hit.clicked && (space || page.is_none()))) =>
                {
                    let (head, body) = (s.cellular, s.cellular_ask.into());
                    cx.ask(Question { id: 0, head, body, icon: Some(&icons::ALERT), yes: s.switch_on });
                }
                (Some(on), _) if switch || (hit.clicked && space) => set_radio(cx, r, !on),
                (_, Some(page)) if hit.clicked || hit.held => nav = Nav::Go(page, 0),
                (Some(on), None) if hit.clicked => set_radio(cx, r, !on),
                _ => {}
            }
        }
        ui.c.hline(0, area.y, area.w);
        area.take_top(1);
        if ui.row(area.take_top(ROW), &Row::new(s.in_use).second(s.in_use_note).chevron()).clicked {
            nav = Nav::Go(Id::PowerLoads, 0);
        }
        let mut bar = ui.bar();
        if can_send(cx) && bar.left(s.region) {
            nav = Nav::Go(Id::MeshRadio, 0);
        }
        if cx.sys.built(Feature::App(Id::Post)) && bar.right(s.nets[1]) {
            nav = Nav::Go(Id::Post, 0);
        }
        nav
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if let Message::Confirmed(_) = m {
            set_radio(cx, Radio::Cellular, true);
        }
        Nav::Stay
    }
}

#[derive(Default)]
pub struct Wifi {
    list: ListState,
    /// The one that the question is about.
    asked: Str<32>,
    /// The owner waits for what the test says.
    tests: bool,
}

/// The question's number when a network wants a sign-in. The others are rows,
/// and the last numbers are the shell's.
const SIGN_IN: u32 = 1000;

/// The network there, if it still has this name: the list changes while one
/// looks at it, and a password must not go to another network.
fn still(sys: &dyn System, i: usize, name: &str) -> Option<Network> {
    sys.network(i).filter(|n| n.name.as_str() == name)
}

impl Wifi {
    fn saved(&self, cx: &Cx<'_>) -> Option<Network> {
        let on = cx.sys.radio(Radio::Wifi).on == Some(true);
        cx.sys.network(self.list.sel()).filter(|n| on && n.saved)
    }

    fn joined(cx: &Cx<'_>) -> Option<Network> {
        (0..cx.sys.networks()).filter_map(|i| cx.sys.network(i)).find(|n| n.connected)
    }

    /// Once the test has found a sign-in: what helps without a browser.
    fn hear(&mut self, cx: &mut Cx<'_>) {
        let wants = Self::joined(cx).is_some_and(|n| n.wants_sign_in);
        if wants && core::mem::take(&mut self.tests) {
            let address = cx.sys.wifi_address();
            let who = if address.is_empty() { cx.s.sign_in_device } else { &address };
            let (head, body) = (cx.s.sign_in_head, text!("{}{who}.", cx.s.sign_in_ask));
            cx.ask(Question { id: SIGN_IN, head, body, icon: None, yes: cx.s.test_again });
        }
    }

    fn test(&mut self, cx: &mut Cx<'_>) {
        self.tests = true;
        cx.sys.test_network();
    }
}

impl Screen for Wifi {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        ui.title_back(cx.s.wifi);
        let mut area = CONTENT;
        let st = cx.sys.radio(Radio::Wifi);
        let on = st.on == Some(true);
        let row = Row::new(cx.s.wifi).bold();
        let row = if st.on.is_some() { row.toggle(on) } else { row.second(&st.detail) };
        if ui.row(area.take_top(ROW), &row).clicked && st.on.is_some() {
            set_radio(cx, Radio::Wifi, !on);
        }
        if cx.sys.built(Feature::App(Id::Vpn)) {
            let way = cx.sys.vpn().map_or(VpnWay::Off, |v| v.way);
            let row = Row::new(cx.s.vpn).second(cx.s.vpn_ways[way as usize]).chevron().last();
            if ui.row(area.take_top(ROW), &row).clicked {
                return Nav::Go(Id::Vpn, 0);
            }
        }
        // The rule takes the row's last line, so that whole rows fit below.
        ui.c.fill(Rect::new(0, area.y - 1, area.w, 2), Ink::Black);
        area.take_top(1);
        let count = if on { cx.sys.networks() } else { 0 };
        if count == 0 && st.on.is_some() {
            let s = cx.s;
            let (head, why) = match on {
                false => (s.wifi_off, why_off(cx, Radio::Wifi, s.wifi_off_why)),
                true if cx.sys.networks_known() => (s.no_networks, s.no_networks_why),
                true => (s.looking_for_networks, ""),
            };
            ui.empty(&icons::APP_SATELLITE, head, why, None);
        }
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
        {
            if n.connected {
                self.test(cx);
                return Nav::Stay;
            }
            if n.locked && !n.saved {
                return Nav::Go(Id::WifiJoin, i as u32);
            }
            cx.sys.join(i, "");
        }
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        if Self::joined(cx).is_some() {
            m.item(cx.s.test_network, 'N', 1);
        }
        if self.saved(cx).is_some() {
            m.item(cx.s.forget_network, 'T', 0);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(0) => {
                if let Some(n) = self.saved(cx) {
                    let [a, b] = cx.s.forget_ask;
                    let body = text!("{a}{}{b}", n.name);
                    self.asked = n.name;
                    let id = self.list.sel() as u32;
                    cx.ask(Question {
                        id,
                        head: cx.s.forget_network,
                        body,
                        icon: Some(&icons::ALERT),
                        yes: cx.s.forget,
                    });
                }
            }
            Message::Command(1) | Message::Confirmed(SIGN_IN) => self.test(cx),
            Message::Notice(Notice::Changed) => self.hear(cx),
            Message::Confirmed(i) => match still(cx.sys, i as usize, &self.asked) {
                Some(_) => cx.sys.forget(i as usize),
                None => cx.toast(cx.s.network_gone),
            },
            _ => {}
        }
        Nav::Stay
    }
}

/// The shortest password that WPA takes.
const SHORTEST: usize = 8;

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
        let join = Button::new(cx.s.join).enter();
        let join = if self.password.len() < SHORTEST { join.disabled(cx.s.password_short) } else { join };
        let buttons = [Button::new(cx.s.cancel), join];
        let used = ui.dialog(&d, &buttons, |ui, r| {
            let field = Rect::new(r.x + 12, r.y - 2, r.w - 24, 26);
            ui.autofocus().secret_field(field, &mut self.edit, &mut self.password, "");
        });
        match used {
            Some(1) => {
                match still(cx.sys, self.network, &self.name) {
                    Some(_) => cx.sys.join(self.network, &self.password),
                    None => cx.toast(cx.s.network_gone),
                }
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
