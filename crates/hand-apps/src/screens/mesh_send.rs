//! What only a LoRa radio needs that sends: its region and network, new channels and invitations, and the way to a
//! node. A build without the feature `mesh-sends` has none of it, and [`can_send`] hides it where no radio sends.

use super::Id;
use super::contacts::{draw_code, hops_text};
use super::parts::choose;
use super::radios::set_region;
use crate::screen::{Cx, Gone, Message, Nav, Question, Screen};
use crate::services::{Added, Feature, Login, MESH_SENDS, Net, Node, NodeKind, Pref, Quest, Traced};
use hand_ui::font::{SMALL, SMALL_BOLD, UI, UI_BOLD};
use hand_ui::{BAR_TOP, Button, CONTENT, Edit, Ink, Key, Menu, Rect, Str, Ui, icons, text};

/// Whether the radio of the mesh sends. One that only listens shows who is near, and offers nothing else. Its region is
/// asked for only if it does, while messages may also go by telephone.
pub(super) fn can_send(cx: &Cx<'_>) -> bool {
    MESH_SENDS && cx.sys.built(Feature::Pref(Pref::Region))
}

/// The region that the owner has chosen, as a place in `Strings::setup_regions`.
pub(super) fn region(cx: &Cx<'_>) -> Option<usize> {
    let chosen = cx.sys.pref(Pref::MeshPreset) > 0;
    usize::try_from(cx.sys.pref(Pref::Region)).ok().filter(|r| chosen && *r < cx.s.setup_regions.len())
}

// Of the lists, and of the question.
const PRESET: u16 = 16;
/// So many networks a region can have here.
const PRESETS: usize = 6;

/// `10b-mesh`: where the radio sends, and under which name.
#[derive(Default)]
pub struct MeshRadio {
    name: Str<32>,
    edit: Edit,
    typed: bool,
    asked: u16,
}

impl MeshRadio {
    fn store(&mut self, cx: &mut Cx<'_>) {
        if core::mem::take(&mut self.typed) && cx.sys.mesh_name() != self.name {
            cx.sys.set_mesh_name(self.name.trim());
        }
    }
}

impl Screen for MeshRadio {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        self.name = cx.sys.mesh_name();
        self.edit = Edit::at_end(&self.name);
    }

    fn leave(&mut self, cx: &mut Cx<'_>) {
        self.store(cx);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        if !can_send(cx) {
            return Nav::Back;
        }
        let s = cx.s;
        ui.title_back(s.lora_mesh);
        let at = region(cx);
        let [first, second, third] = s.air_rows;
        for (y, name) in [(42, first), (74, second), (106, third)] {
            ui.c.label(8, y, 62, name, &SMALL_BOLD, Ink::Black);
        }
        let word = at.and_then(|r| s.setup_regions.get(r)).map_or(s.not_set, |r| r.0);
        if at.is_none() {
            ui.autofocus();
        }
        if ui.wide_popup(74, 42, 158, word) {
            choose(cx, 0, s.setup_regions.map(|r| r.0), at);
        }
        let region = at.map_or(-1, |r| r as i32);
        let preset = (cx.sys.pref(Pref::MeshPreset) - 1).max(0) as usize;
        let air = cx.sys.air();
        if air.is_some() {
            let name = cx.sys.preset(region, preset).or_else(|| cx.sys.preset(region, 0)).unwrap_or("");
            if ui.wide_popup(74, 74, 158, name) {
                let all = core::array::from_fn::<_, PRESETS, _>(|i| cx.sys.preset(region, i).unwrap_or(""));
                let n = all.iter().take_while(|n| !n.is_empty()).count();
                choose(cx, PRESET, all.into_iter().take(n), Some(preset));
            }
        } else {
            ui.c.label(74, 74, 158, s.none, &UI, Ink::Black);
        }
        self.typed |= ui.field(Rect::new(74, 97, 158, 26), &mut self.edit, &mut self.name, s.post_name_hint);
        ui.c.hline(0, 136, CONTENT.w);
        match air {
            Some(a) => {
                let (mhz, rest) = (a.khz / 1000, a.khz % 1000);
                let sign = if a.dbm < 0 { "−" } else { "" };
                let line: Str<48> = text!("{mhz}.{rest:03} {} {sign}{} dBm", s.air_most, a.dbm.unsigned_abs());
                ui.c.label(8, 150, 224, &line, &UI, Ink::Black);
                let line: Str<48> = match a.share {
                    1000.. => s.air_free.into(),
                    share => text!("{} {} {}", s.air_share[0], u32::from(share) * 60 / 1000, s.air_share[1]),
                };
                ui.c.label(8, 168, 224, &line, &UI, Ink::Black);
                ui.c.prose((8, 190), 224, 13, s.air_note, &SMALL, Ink::Black, BAR_TOP - 3);
            }
            None => {
                let why = if at.is_some() { s.only_listens } else { s.no_region };
                ui.c.prose((8, 148), 224, 16, why, &UI, Ink::Black, BAR_TOP - 3);
            }
        }
        let mut bar = ui.bar();
        let b = Button::new(s.post_announce);
        if bar.left(if air.is_some() { b } else { b.disabled(s.no_region) }) {
            self.store(cx);
            let done = if cx.sys.introduce() { s.post_said[1] } else { s.not_now_sent };
            cx.toast(done);
        }
        if bar.right(s.my_code) {
            self.store(cx);
            return Nav::Go(Id::MeshLink, ME);
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let s = cx.s;
        match m {
            Message::Chosen(i) if i >= PRESET => cx.sys.set_pref(Pref::MeshPreset, i32::from(i - PRESET) + 1),
            // Transmitting under the wrong rules can be an offence.
            Message::Chosen(i) => {
                self.asked = i;
                let (head, body) = (s.region_head, s.region_ask.into());
                cx.ask(Question { id: 0, head, body, icon: Some(&icons::ALERT), yes: s.region_yes });
            }
            Message::Confirmed(_) => set_region(cx, self.asked.into()),
            _ => {}
        }
        Nav::Stay
    }
}

/// `32c-new-channel` and `32d-join`. Argument: 1 to join one.
#[derive(Default)]
pub struct ChannelAdd {
    join: bool,
    link: Str<224>,
    name: Str<32>,
    edits: [Edit; 2],
}

impl Drop for ChannelAdd {
    fn drop(&mut self) {
        self.link.wipe();
    }
}

impl Screen for ChannelAdd {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.join = arg == 1;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        if !can_send(cx) {
            return Nav::Back;
        }
        let s = cx.s;
        ui.title_back(if self.join { s.join_title } else { s.new_channel });
        let [link, name] = &mut self.edits;
        let mut y = 32;
        if self.join {
            ui.c.label(8, y, 224, s.link_or_key, &SMALL_BOLD, Ink::Black);
            ui.autofocus().field(Rect::new(8, y + 14, 224, 26), link, &mut self.link, "");
            y += 50;
        } else {
            ui.autofocus();
        }
        ui.c.label(8, y, 224, s.post_name, &SMALL_BOLD, Ink::Black);
        ui.field(Rect::new(8, y + 14, 224, 26), name, &mut self.name, if self.join { s.name_from_link } else { "" });
        let note = if self.join { s.join_note } else { s.new_channel_note };
        ui.c.prose((8, y + 50), 224, 13, note, &SMALL, Ink::Black, BAR_TOP - 3);
        let mut bar = ui.bar();
        let go = Button::new(if self.join { s.join } else { s.make_it }).enter();
        let empty = if self.join { self.link.trim().is_empty() } else { self.name.trim().is_empty() };
        let go = if !empty {
            go
        } else if self.join {
            go.disabled(s.bad_link)
        } else {
            go.disabled(s.needs_name)
        };
        if bar.left(go) {
            let added = if self.join {
                cx.sys.add_by_text(&self.link, &self.name)
            } else {
                cx.sys.make_channel(&self.name).map_or(Added::Full, Added::Channel)
            };
            match added {
                Added::Channel(id) => return Nav::Replace(Id::Channel, id),
                Added::Node(id) => return Nav::Replace(Id::MeshNode, id),
                Added::Bad => cx.toast(s.bad_link),
                Added::Full => cx.toast(s.no_room_for_it),
            }
        }
        if empty && ui.key(Key::Backspace) { Nav::Back } else { Nav::Stay }
    }
}

/// Our own code, not that of a channel.
const ME: u32 = u32::MAX;

/// `35b-invite`: a link, as a code to scan. Argument: the channel's id.
#[derive(Default)]
pub struct MeshLink {
    of: u32,
}

impl MeshLink {
    fn link(&self, cx: &Cx<'_>) -> Str<224> {
        if self.of == ME { cx.sys.my_link() } else { cx.sys.invitation(self.of) }
    }
}

impl Screen for MeshLink {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.of = arg;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        if !can_send(cx) {
            return Nav::Back;
        }
        let mut link = self.link(cx);
        ui.title_back(if self.of == ME { s.my_code } else { s.invite });
        if link.is_empty() {
            ui.empty(&icons::APP_MESH, s.locked_word, s.unlock_to_read, None);
            return Nav::Stay;
        }
        let name = match cx.sys.channel_by_id(self.of) {
            Some(c) => c.name,
            None => cx.sys.mesh_name(),
        };
        let mut y = 40;
        cx.sys.link_code(&link, &mut |code| y = draw_code(ui, code));
        ui.c.text_centre(120, y, &name, &UI_BOLD, Ink::Black);
        let words = if self.of == ME { s.my_code_note } else { s.invite_note };
        ui.c.paragraph(8, y + 16, 224, 13, words, &SMALL, Ink::Black);
        let mut bar = ui.bar();
        let done = bar.left(s.done);
        if bar.right(s.copy_link) {
            ui.copy(&link);
        }
        link.wipe();
        if done { Nav::Back } else { Nav::Stay }
    }
}

// Of the menu.
const FIND: u16 = 0;
const FORGET: u16 = 1;
const KEEP: u16 = 2;
const DELETE: u16 = 3;
/// Lines of a trace that there is room for.
const STEPS: usize = 6;

/// `32e-node`, `32f-room` and `32g-repeater`: the way to a node, and the door of a room. Argument: its id.
#[derive(Default)]
pub struct MeshNode {
    id: u32,
    password: Str<16>,
    edit: Edit,
}

impl Drop for MeshNode {
    fn drop(&mut self) {
        self.password.wipe();
    }
}

impl MeshNode {
    fn node(&self, cx: &Cx<'_>) -> Option<(usize, Node)> {
        (0..cx.sys.nodes()).filter_map(|i| Some((i, cx.sys.node(i)?))).find(|n| n.1.id == self.id)
    }

    /// The password, or what is behind the door. Gives the height that it ends at.
    fn door(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, y: i32, login: Login) -> i32 {
        let s = cx.s;
        ui.c.label(8, y, 62, s.login, &SMALL_BOLD, Ink::Black);
        ui.c.label(74, y, 158, s.logins[login as usize], &UI, Ink::Black);
        if matches!(login, Login::In | Login::Admin) {
            return y + 16;
        }
        let r = Rect::new(8, y + 16, 156, 26);
        ui.autofocus().secret_field(r, &mut self.edit, &mut self.password, s.password);
        let b = Button::new(s.log_in);
        let b = if login == Login::Asking { b.disabled(s.logins[login as usize]) } else { b };
        let go = login != Login::Asking && ui.key(Key::Enter);
        if ui.button(Rect::new(172, y + 16, 60, 26), b) || go {
            // Some let everybody in without a password.
            if cx.sys.log_in(self.id, &self.password) {
                self.password.wipe();
                self.edit = Edit::default();
            } else {
                cx.toast(s.not_now_sent);
            }
        }
        y + 50
    }
}

impl Screen for MeshNode {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.id = arg;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        if !can_send(cx) {
            return Nav::Back;
        }
        let Some(((i, n), way)) = self.node(cx).zip(cx.sys.way(self.id)) else { return Nav::Back };
        ui.title_back(&n.name);
        let kind = s.node_kinds.get(n.kind as usize).copied().unwrap_or("");
        let heard: Str<32> = n.heard.map_or(Str::new(), |h| text!(" · {} {}", s.age(h), s.ago));
        let line: Str<80> =
            text!("{kind}{heard}{}{}", if n.stranger { " · " } else { "" }, if n.stranger { s.stranger } else { "" });
        ui.c.label(8, 30, 224, &line, &SMALL, Ink::Black);
        ui.c.hline(0, 46, CONTENT.w);
        let mut y = 56;
        if matches!(n.kind, NodeKind::Room | NodeKind::Repeater) {
            y = self.door(ui, cx, y, way.login) + 6;
            if let Some(t) = way.status {
                let (v, up) = (t.millivolts / 10, s.age(t.up));
                let a: Str<64> = text!("{}.{:02} V · {} {up}", v / 100, v % 100, s.up_for);
                let b: Str<64> = text!("{} {} · {} {}", s.heard_packets, t.received, s.sent_packets, t.sent);
                ui.c.label(74, y - 4, 158, &a, &SMALL, Ink::Black);
                ui.c.label(74, y + 9, 158, &b, &SMALL, Ink::Black);
                y += 26;
            }
            ui.c.dots(8, y, 224, Ink::Black);
            y += 10;
        }
        ui.c.label(8, y, 62, s.way_word, &SMALL_BOLD, Ink::Black);
        let line: Str<160> = match (way.search, way.hops) {
            (Quest::Runs, _) => s.way_runs.into(),
            (_, None) => s.way_unknown.into(),
            (_, Some(0)) => hops_text(s, 0).as_str().into(),
            (_, Some(h)) => text!("{}: {}", hops_text(s, h), way.via),
        };
        y = ui.c.prose((74, y), 158, 14, &line, &UI, Ink::Black, y + 42) + 4;
        if way.search == Quest::NoAnswer && way.hops.is_none() {
            ui.c.label(74, y, 158, s.mesh_silent, &SMALL, Ink::Black);
            y += 14;
        }
        if way.trace != Quest::None {
            ui.c.dots(8, y, 224, Ink::Black);
            y += 10;
            ui.c.label(8, y, 62, s.trace, &SMALL_BOLD, Ink::Black);
            let word = match way.trace {
                Quest::Runs => s.trace_sent,
                Quest::NoAnswer => s.mesh_silent,
                _ => s.trace_done,
            };
            ui.c.label(74, y, 158, word, &SMALL, Ink::Black);
            y += 14;
            for (name, snr) in (0..STEPS).map_while(|i| cx.sys.trace_step(self.id, i)) {
                if y > BAR_TOP - 14 {
                    break;
                }
                let sign = if snr < 0 { "−" } else { "" };
                let (whole, rest) = (snr.unsigned_abs() / 4, snr.unsigned_abs() % 4 * 25);
                let db: Str<16> = text!("{sign}{whole}.{rest:02} dB");
                let end = ui.c.label_right(232, y, 70, &db, &SMALL, Ink::Black);
                let name = if name.is_empty() { s.trace_home } else { name.as_str() };
                ui.c.label(74, y, end - 80, name, &SMALL, Ink::Black);
                y += 13;
            }
        }
        let mut bar = ui.bar();
        let mut nav = Nav::Stay;
        if let Some(chat) = n.chat.filter(|_| n.kind != NodeKind::Repeater)
            && bar.left(s.message)
        {
            nav = Nav::Go(Id::Conversation, chat);
        }
        if matches!(way.login, Login::In | Login::Admin)
            && n.kind == NodeKind::Repeater
            && bar.left(s.status)
            && !cx.sys.ask_status(self.id)
        {
            cx.toast(s.not_now_sent);
        }
        let b = Button::new(s.trace);
        // A trace follows a way, and with nobody in between there is nothing to trace to a person.
        let none = way.hops.is_none() || way.hops == Some(0) && n.kind == NodeKind::Person;
        if bar.right(if none { b.disabled(s.way_unknown) } else { b }) {
            match cx.sys.trace(i) {
                Traced::Sent => {}
                Traced::TooFar => cx.toast(s.trace_too_far),
                Traced::No => cx.toast(s.not_now_sent),
            }
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        let Some((_, n)) = self.node(cx).filter(|n| n.1.net == Net::MeshCore) else { return };
        m.item(s.find_way, 'F', FIND);
        if cx.sys.way(self.id).is_some_and(|w| w.hops.is_some()) {
            m.item(s.forget_way, 'W', FORGET);
        }
        let m = m.group();
        if n.stranger {
            m.item(s.keep_node, 'K', KEEP);
        }
        m.item(s.delete_node, 'T', DELETE);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let s = cx.s;
        match m {
            Message::Command(FIND) => {
                if !cx.sys.find_way(self.id) {
                    cx.toast(s.not_now_sent);
                }
            }
            Message::Command(FORGET) => cx.sys.forget_way(self.id),
            Message::Command(KEEP) => cx.sys.keep_node(self.id),
            Message::Command(_) => {
                cx.sys.delete_node(self.id);
                cx.toast_undo(s.node_deleted, Gone::Chat);
                return Nav::Back;
            }
            _ => {}
        }
        Nav::Stay
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        self.node(cx).map_or(Str::new(), |n| n.1.name)
    }
}
