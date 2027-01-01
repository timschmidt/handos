//! `32-nodes`, `32b-channels` and `35-channel`.

use super::Id;
use super::contacts::hops_text;
use super::mesh_send::can_send;
use super::parts::{choose, restore_list, save_list};
use crate::screen::{Cx, Gone, Message, Nav, Question, Resume, Screen};
use crate::services::{Away, Feature, Net, Node, NodeKind, Pref, Radio, Traced};
use hand_ui::font::{HEAD, SMALL, SMALL_BOLD, UI};
use hand_ui::{
    Button, CONTENT, Ink, ListEvent, ListState, Menu, Rect, Row, Str, Ui, draw_row, icons, signal_bars, text,
};

/// "800 m", "4.2 km", "12 km"; miles where they are chosen.
pub(super) fn distance(cx: &Cx<'_>, metres: u32) -> Str<16> {
    let (one, unit) = if cx.sys.pref(Pref::Units) == 0 { (1000, "km") } else { (1609, "mi") };
    if metres < 1000 && one == 1000 {
        return text!("{metres} m");
    }
    let tenths = (u64::from(metres) * 10 + one / 2) / one;
    if tenths < 100 { text!("{}.{} {unit}", tenths / 10, tenths % 10) } else { text!("{} {unit}", (tenths + 5) / 10) }
}

/// The nearest of eight directions.
pub(super) fn compass(degrees: u16) -> usize {
    (usize::from(degrees % 360) * 2 + 45) / 90 % 8
}

const ROW: i32 = 34;

// Of the menu.
const KEEP: u16 = 0;
const DELETE: u16 = 1;
const DETAILS: u16 = 2;

#[derive(Default)]
pub struct Nodes {
    tab: usize,
    lists: [ListState; 2],
    /// 0 for all, else one more than the place in `Strings::nets`.
    net: usize,
}

const NETS: [Net; 2] = [Net::MeshCore, Net::Reticulum];

impl Nodes {
    /// The nodes of the network that is shown, with their places in the list
    /// of all.
    fn shown<'a>(&self, cx: &'a Cx<'_>) -> impl Iterator<Item = (usize, Node)> + 'a {
        let net = self.net.checked_sub(1).and_then(|n| NETS.get(n)).copied();
        let all = (0..cx.sys.nodes()).filter_map(|i| Some((i, cx.sys.node(i)?)));
        all.filter(move |(_, n)| net.is_none_or(|net| n.net == net))
    }

    fn chosen(&self, cx: &Cx<'_>) -> Option<(usize, Node)> {
        self.shown(cx).nth(self.lists[0].sel())
    }

    fn heard(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, area: Rect) -> Nav {
        let s = cx.s;
        let count = self.shown(cx).count();
        let mut list = self.lists[0];
        let open = ui.autofocus().list(area, ROW, count, &mut list, |c, r, i, on| {
            let Some((_, n)) = self.shown(cx).nth(i) else { return };
            let ink = if on { Ink::White } else { Ink::Black };
            c.fill(r, if on { Ink::Black } else { Ink::White });
            let by_radio = n.net == Net::MeshCore;
            c.image(9, r.y + (r.h - 12) / 2, if by_radio { signal_bars(n.bars) } else { &icons::STATUS_WIFI }, ink);
            let when = n.heard.map_or(Str::new(), |h| s.age(h));
            let (first, second) = c.two_lines(r, (6, 20));
            let end = c.label_right(232, first + 1, 50, &when, &SMALL, ink);
            c.label(28, first, end - 36, &n.name, &UI, ink);
            let kind = if by_radio { s.node_kinds.get(n.kind as usize) } else { s.nets.get(n.net as usize) };
            let kind = kind.copied().unwrap_or("");
            let sort: Str<48> = if n.stranger { text!("{kind}, {}", s.stranger) } else { kind.into() };
            let line: Str<96> = match n.away {
                _ if !by_radio => match n.hops {
                    Some(h) => text!("{sort} · {}", hops_text(s, h)),
                    None => sort.as_str().into(),
                },
                Away::At(m, deg) => text!("{sort} · {} {}", distance(cx, m), s.compass[compass(deg)]),
                Away::Somewhere => text!("{sort} · {}", s.unknown_distance),
                Away::Untold => text!("{sort} · {}", s.no_position),
            };
            c.label(28, second, 204, &line, &SMALL, ink);
            if !on {
                c.dots(8, r.bottom() - 1, 224, Ink::Black);
            }
        });
        self.lists[0] = list;
        if count == 0 {
            // Those of the mesh who were only heard are forgotten at a restart.
            let radio = cx.sys.radio(Radio::Mesh);
            let state: Str<64> = match (radio.on, cx.sys.listening()) {
                _ if self.net == 2 => Str::new(),
                (Some(false), _) => s.mesh_is_off.into(),
                (Some(true), Some(m)) if radio.detail != s.chip_silent => text!("{} {}.", s.mesh_since, s.age(m)),
                (Some(true), _) => radio.detail.as_str().into(),
                (None, _) => Str::new(),
            };
            let why: Str<96> = text!("{}\n{state}", s.since_start);
            ui.empty(&icons::APP_MESH, s.nobody_heard, &why, None);
        }
        let node = self.chosen(cx);
        let mut bar = ui.bar();
        // What the radio cannot send may still go to those on the other network.
        let sends = can_send(cx) && count > 0;
        let writes = sends || node.is_some_and(|n| n.1.chat.is_some_and(|c| cx.sys.can_write(c)));
        let opened = matches!(open, Some(ListEvent::Open(_)));
        // To one who reads no messages leads its own page, and so does the door of a room.
        let has_page = |n: &Node| can_send(cx) && n.net == Net::MeshCore && n.kind != NodeKind::Person;
        if let Some((_, n)) = node.filter(|n| opened && has_page(&n.1)) {
            return Nav::Go(Id::MeshNode, n.id);
        }
        let message = writes && (bar.left(s.message) || opened);
        let traced = node.filter(|n| n.1.net == Net::MeshCore);
        if sends
            && bar.left(if traced.is_some() { s.trace.into() } else { Button::new(s.trace).disabled(s.nets[0]) })
            && let Some((i, _)) = traced
        {
            let done = match cx.sys.trace(i) {
                Traced::Sent => s.trace_sent,
                Traced::TooFar => s.trace_too_far,
                Traced::No => s.not_now_sent,
            };
            cx.toast(done);
        }
        if count == 0 && self.net == 0 {
            // Nothing to choose from.
        } else if cx.sys.built(Feature::App(Id::Post)) {
            let name = self.net.checked_sub(1).and_then(|n| s.nets.get(n)).copied().unwrap_or(s.all);
            if bar.pop(name) {
                choose(cx, 0, [s.all, s.nets[0], s.nets[1]], Some(self.net));
            }
        } else {
            _ = bar.pop(s.nets[0]);
        }
        match node.map(|n| n.1).filter(|_| message) {
            Some(n) if n.chat.is_some() => return Nav::Go(Id::Conversation, n.chat.unwrap_or(0)),
            Some(n) if n.kind != NodeKind::Person => cx.toast(s.node_kinds[n.kind as usize]),
            Some(_) => cx.toast(s.not_on_mesh),
            None => {}
        }
        Nav::Stay
    }

    fn channels(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, area: Rect) -> Nav {
        let (s, today) = (cx.s, cx.sys.now().moment().day);
        let open = ui.autofocus().list(area, ROW, cx.sys.channels(), &mut self.lists[1], |c, r, i, on| {
            let Some(ch) = cx.sys.channel(i) else { return };
            let sub: Str<48> = if ch.public {
                s.everyone_reads.into()
            } else {
                match ch.people {
                    // Nobody counts to whom a key was given.
                    0 => s.private_channel.into(),
                    n => text!("{} · {}", s.private_channel, s.count(n.into(), s.people)),
                }
            };
            let sub = if ch.notify < 2 { sub } else { text!("{sub} · {}", s.muted) };
            let when = ch.heard.map_or(Str::new(), |h| cx.when(today, h));
            let lock = (!ch.public).then_some(&icons::STATUS_LOCK);
            draw_row(c, r, &Row::new(&ch.name).second(&sub).corner(&when).mark(lock), on);
        });
        if cx.sys.channels() == 0 {
            ui.empty(&icons::APP_MESH, s.no_channels, "", None);
        }
        let mut bar = ui.bar();
        if can_send(cx) {
            if bar.left(s.new) {
                return Nav::Go(Id::ChannelAdd, 0);
            }
            if bar.left(s.join_channel) {
                return Nav::Go(Id::ChannelAdd, 1);
            }
        }
        _ = bar.pop(s.nets[0]);
        match open {
            Some(ListEvent::Open(i)) => cx.sys.channel(i).map_or(Nav::Stay, |c| Nav::Go(Id::Channel, c.id)),
            _ => Nav::Stay,
        }
    }
}

impl Screen for Nodes {
    /// Argument: the tab.
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.tab = arg as usize;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        ui.title_back(cx.s.mesh_nodes);
        let area = Rect::new(0, CONTENT.y + 26, CONTENT.w, CONTENT.h - 26);
        let was = self.tab;
        ui.tabs(CONTENT.y, &cx.s.node_tabs, &mut self.tab, area);
        match self.tab {
            // The map shows the nodes; it is an app of its own.
            1 => {
                self.tab = was;
                Nav::Go(Id::Maps, 0)
            }
            0 => self.heard(ui, cx, area),
            _ => self.channels(ui, cx, area),
        }
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let Some((_, n)) = self.chosen(cx).filter(|_| self.tab == 0) else { return };
        if can_send(cx) && n.net == Net::MeshCore {
            m.item(cx.s.node_word, 'D', DETAILS);
        }
        if n.stranger {
            m.item(cx.s.keep_node, 'K', KEEP);
        }
        m.group().item(cx.s.delete_node, 'T', DELETE);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let s = cx.s;
        // The list may have moved while the menu was open, so the name is
        // said.
        let node = self.chosen(cx).map(|n| n.1);
        match (m, node) {
            (Message::Chosen(i), _) => (self.net, self.lists[0]) = (i.into(), ListState::new()),
            (Message::Command(KEEP), Some(n)) => {
                cx.sys.keep_node(n.id);
                cx.toast(&text!("{} {}", n.name, s.node_kept) as &Str<64>);
            }
            (Message::Command(DETAILS), Some(n)) => return Nav::Go(Id::MeshNode, n.id),
            (Message::Command(_), Some(n)) => {
                cx.sys.delete_node(n.id);
                cx.toast_undo(s.node_deleted, Gone::Chat);
            }
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.lists[0], self.tab as u32, self.net as u32)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.lists[0], self.tab, self.net) = (restore_list(r), r.0[2] as usize, r.0[3] as usize);
    }
}

// Questions, and the bases of the lists.
const NEW_KEY: u32 = 0;
const LEAVE: u32 = 1;
const NOTIFY: u16 = 0;

/// What protects a channel, in plain words. Argument: its id.
#[derive(Default)]
pub struct Channel {
    id: u32,
}

impl Screen for Channel {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.id = arg;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let Some(ch) = cx.sys.channel_by_id(self.id) else { return Nav::Back };
        ui.title_back(&ch.name);
        ui.c.image(8, 30, &icons::APP_MESH, Ink::Black);
        ui.c.text_fit(50, 33, 182, &ch.name, &HEAD, Ink::Black);
        let net = s.nets.get(ch.net as usize).copied().unwrap_or("");
        let kind = if ch.public { s.public_kind } else { s.private_kind };
        ui.c.label(50, 53, 182, &text!("{net} · {kind}") as &Str<48>, &SMALL, Ink::Black);
        ui.c.hline(0, 72, CONTENT.w);
        ui.c.label(8, 80, 224, s.who_reads, &SMALL_BOLD, Ink::Black);
        let who: Str<160> = if ch.public {
            s.reads_public.into()
        } else if ch.people == 0 {
            s.reads_all.into()
        } else {
            let [before, after] = s.reads_private;
            text!("{before}{}{after}", s.count(ch.people.into(), s.people))
        };
        ui.c.prose((8, 95), 224, 15, &who, &UI, Ink::Black, 143);

        let now = cx.sys.now().moment();
        let heard: Str<32> = match ch.heard {
            None => s.none.into(),
            Some(h) if !h.is_known() => s.no_date.into(),
            Some(h) if Some(h.day) == cx.today() => text!("{}, {}", s.today, cx.when(now.day, h)),
            Some(h) => s.day(h.day).as_str().into(),
        };
        let key: Str<32> = text!("{}{}", ch.key_bits, s.key_made[usize::from(ch.public)]);
        // How to tell of messages is for a radio that is used for them.
        let rows = if can_send(cx) { s.channel_rows.len() } else { 2 };
        for (i, name) in s.channel_rows[..rows].iter().enumerate() {
            let y = 146 + i as i32 * 28;
            ui.c.dots(8, y, 224, Ink::Black);
            ui.c.label(8, y + 11, 62, name, &SMALL_BOLD, Ink::Black);
            match i {
                0 => _ = ui.c.label(74, y + 11, 158, &key, &UI, Ink::Black),
                1 => _ = ui.c.label(74, y + 11, 158, &heard, &UI, Ink::Black),
                2 => {
                    let on = usize::from(ch.notify);
                    if ui.wide_popup(74, y + 11, 158, s.notify.get(on).copied().unwrap_or("")) {
                        choose(cx, NOTIFY, s.notify, Some(on));
                    }
                }
                _ => {}
            }
        }
        ui.c.dots(8, 146 + rows as i32 * 28, 224, Ink::Black);
        let mut bar = ui.bar();
        if !can_send(cx) {
            return Nav::Stay;
        }
        if bar.left(s.invite) {
            return Nav::Go(Id::MeshLink, self.id);
        }
        let key = Button::new(s.new_key);
        if bar.left(if ch.public { key.disabled(s.reads_public) } else { key }) {
            let (head, body) = (s.new_key_head, s.new_key_ask.into());
            cx.ask(Question { id: NEW_KEY, head, body, icon: Some(&icons::ALERT), yes: s.new_key_yes });
        }
        if bar.right(s.leave) {
            let (head, body) = (s.leave, s.leave_ask.into());
            cx.ask(Question { id: LEAVE, head, body, icon: Some(&icons::ALERT), yes: s.leave });
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let Some(ch) = cx.sys.channel_by_id(self.id) else { return Nav::Back };
        match m {
            Message::Confirmed(NEW_KEY) => cx.sys.new_key(self.id),
            Message::Confirmed(_) => {
                cx.sys.leave(self.id);
                return Nav::Back;
            }
            Message::Chosen(i) => cx.sys.set_channel(self.id, (i - NOTIFY) as u8, ch.share_position),
            _ => {}
        }
        Nav::Stay
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.sys.channel_by_id(self.id).map_or(Str::new(), |c| c.name)
    }
}

#[cfg(test)]
mod tests {
    use super::compass;

    #[test]
    fn directions_are_centred() {
        // 0 is north, two steps to a quarter.
        for (deg, want) in
            [(0, 0), (22, 0), (23, 1), (45, 1), (90, 2), (180, 4), (225, 5), (337, 7), (338, 0), (359, 0)]
        {
            assert_eq!(compass(deg), want, "{deg}");
        }
    }
}
