//! `32-nodes`, `32b-channels` and `35-channel`.

use super::Id;
use super::parts::{choose, restore_list, save_list};
use crate::screen::{Cx, Gone, Message, Nav, Question, Resume, Screen};
use crate::services::{Away, Feature, NodeKind, Pref, Traced};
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

/// Whether the radio of the mesh sends. One that only listens shows who is near, and offers nothing else. Its region is
/// asked for only if it does, while messages may also go by telephone.
fn can_send(cx: &Cx<'_>) -> bool {
    cx.sys.built(Feature::Pref(Pref::Region))
}

/// The nearest of eight directions.
pub(super) fn compass(degrees: u16) -> usize {
    (usize::from(degrees % 360) * 2 + 45) / 90 % 8
}

const ROW: i32 = 34;

// Of the menu.
const KEEP: u16 = 0;
const DELETE: u16 = 1;

#[derive(Default)]
pub struct Nodes {
    tab: usize,
    lists: [ListState; 2],
}

impl Nodes {
    fn heard(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, area: Rect) -> Nav {
        let s = cx.s;
        let open = ui.autofocus().list(area, ROW, cx.sys.nodes(), &mut self.lists[0], |c, r, i, on| {
            let Some(n) = cx.sys.node(i) else { return };
            let ink = if on { Ink::White } else { Ink::Black };
            c.fill(r, if on { Ink::Black } else { Ink::White });
            c.image(9, r.y + 11, signal_bars(n.bars), ink);
            let when = s.age(n.heard);
            let end = c.text_right(232, r.y + 7, &when, &SMALL, ink);
            c.text_fit(28, r.y + 6, end - 36, &n.name, &UI, ink);
            let kind = s.node_kinds.get(n.kind as usize).copied().unwrap_or("");
            let sort: Str<48> = if n.stranger { text!("{kind}, {}", s.stranger) } else { kind.into() };
            let line: Str<96> = match n.away {
                Away::At(m, deg) => text!("{sort} · {} {}", distance(cx, m), s.compass[compass(deg)]),
                Away::Somewhere => text!("{sort} · {}", s.unknown_distance),
                Away::Untold => text!("{sort} · {}", s.no_position),
            };
            c.text_fit(28, r.y + 20, 204, &line, &SMALL, ink);
            if !on {
                c.dots(8, r.bottom() - 1, 224, Ink::Black);
            }
        });
        let sel = self.lists[0].sel();
        let node = cx.sys.node(sel);
        let mut bar = ui.bar();
        let sends = can_send(cx);
        let message = sends && (bar.left(s.message) || matches!(open, Some(ListEvent::Open(_))));
        if sends && bar.left(s.trace) && node.is_some() {
            let done = match cx.sys.trace(sel) {
                Traced::Sent => s.trace_sent,
                Traced::TooFar => s.trace_too_far,
                Traced::No => s.not_now_sent,
            };
            cx.toast(done);
        }
        _ = bar.pop(s.nets[0]);
        match node.filter(|_| message) {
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
                text!("{} · {}", s.private_channel, s.count(ch.people.into(), s.people))
            };
            let when = ch.heard.map_or(Str::new(), |h| cx.when(today, h));
            let lock = (!ch.public).then_some(&icons::STATUS_LOCK);
            draw_row(c, r, &Row::new(&ch.name).second(&sub).corner(&when).mark(lock), on);
        });
        let mut bar = ui.bar();
        if cx.planned() {
            _ = bar.left(s.new) | bar.left(s.join_channel);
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
        let Some(n) = cx.sys.node(self.lists[0].sel()).filter(|_| self.tab == 0) else { return };
        if n.stranger {
            m.item(cx.s.keep_node, 'K', KEEP);
        }
        m.group().item(cx.s.delete_node, 'T', DELETE);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let s = cx.s;
        // The list may have moved while the menu was open, so the name is
        // said.
        let node = cx.sys.node(self.lists[0].sel());
        match (m, node) {
            (Message::Command(KEEP), Some(n)) => {
                cx.sys.keep_node(n.id);
                cx.toast(&text!("{} {}", n.name, s.node_kept) as &Str<64>);
            }
            (Message::Command(_), Some(n)) => {
                cx.sys.delete_node(n.id);
                cx.toast_undo(s.node_deleted, Gone::Chat);
            }
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.lists[0], self.tab as u32, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.lists[0], self.tab) = (restore_list(r), r.0[2] as usize);
    }
}

// Questions, and the bases of the lists.
const NEW_KEY: u32 = 0;
const LEAVE: u32 = 1;
const NOTIFY: u16 = 0;
const POSITION: u16 = 16;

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
        ui.c.text(50, 53, &text!("{net} · {kind}") as &Str<48>, &SMALL, Ink::Black);
        ui.c.hline(0, 72, CONTENT.w);
        ui.c.text(8, 80, s.who_reads, &SMALL_BOLD, Ink::Black);
        let who: Str<160> = if ch.public {
            s.reads_public.into()
        } else {
            let [before, after] = s.reads_private;
            text!("{before}{}{after}", s.count(ch.people.into(), s.people))
        };
        ui.c.paragraph(8, 95, 224, 15, &who, &UI, Ink::Black);

        let now = cx.sys.now().moment();
        let heard: Str<32> = match ch.heard {
            None => s.none.into(),
            Some(h) if !h.is_known() => s.no_date.into(),
            Some(h) if Some(h.day) == cx.today() => text!("{}, {}", s.today, cx.when(now.day, h)),
            Some(h) => s.day(h.day).as_str().into(),
        };
        let key: Str<32> = text!("{}{}", ch.key_bits, s.key_made[usize::from(ch.public)]);
        let shared = if ch.share_position { s.shared } else { s.not_shared };
        // The other two are about writing to it.
        let rows = if can_send(cx) { s.channel_rows.len() } else { 2 };
        for (i, name) in s.channel_rows[..rows].iter().enumerate() {
            let y = 146 + i as i32 * 28;
            ui.c.dots(8, y, 224, Ink::Black);
            ui.c.text(8, y + 11, name, &SMALL_BOLD, Ink::Black);
            match i {
                0 => _ = ui.c.text(74, y + 11, &key, &UI, Ink::Black),
                1 => _ = ui.c.text(74, y + 11, &heard, &UI, Ink::Black),
                2 => {
                    let on = usize::from(ch.notify);
                    if ui.popup(74, y + 11, s.notify.get(on).copied().unwrap_or("")) {
                        choose(cx, NOTIFY, s.notify, Some(on));
                    }
                }
                _ => {
                    if ui.popup(74, y + 11, shared) {
                        choose(cx, POSITION, [s.not_shared, s.shared], Some(usize::from(ch.share_position)));
                    }
                }
            }
        }
        ui.c.dots(8, 258, 224, Ink::Black);
        let mut bar = ui.bar();
        if cx.planned() {
            _ = bar.left(s.invite);
        }
        if !can_send(cx) {
            return Nav::Stay;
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
            Message::Chosen(i) if i >= POSITION => cx.sys.set_channel(self.id, ch.notify, i > POSITION),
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
