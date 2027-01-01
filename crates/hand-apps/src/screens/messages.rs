//! `30-messages` and `31-conversation`: one inbox for every network.

use super::Id;
use super::contacts::hops_text;
use super::mesh_send::can_send;
use super::parts::{choose, restore_list, save_list};
use super::phone;
use crate::screen::{Cx, Gone, Message, Nav, Question, Resume, Screen};
use crate::services::{Chat, Delivery, Feature, Line, Moment, Net, PICTURE, Pref, SentTime};
use crate::strings::{Strings, size};
use hand_ui::font::{Font, LARGE, SMALL, SMALL_BOLD, UI, UI_BOLD};
use hand_ui::{
    BAR_TOP, Button, CONTENT, Canvas, Edit, Extent, Gesture, Ink, Key, ListEvent, ListState, Menu, Page, Press, Rect,
    Str, Told, Ui, icons, text,
};

const NETS: [Net; 3] = [Net::MeshCore, Net::Reticulum, Net::Sms];

/// The conversations in which something here can send, for a choice.
pub(super) fn writable<'a>(cx: &'a Cx<'_>) -> impl Iterator<Item = Chat> + 'a {
    (0..cx.sys.chats()).filter_map(|i| cx.sys.chat_row(i)).filter(|c| cx.sys.can_write(c.id))
}

// Of the menu.
const DELETE: u16 = 0;
const POST: u16 = 1;
/// Of the choice after New: the networks follow it.
const NEW: u16 = 8;

#[derive(Default)]
pub struct Messages {
    list: ListState,
    /// 0 for all, else one more than the place in [`NETS`].
    net: usize,
}

impl Messages {
    fn shown(&self, cx: &Cx<'_>, i: usize) -> Option<Chat> {
        let net = self.net.checked_sub(1).and_then(|n| NETS.get(n));
        match net {
            None => cx.sys.chat_row(i),
            Some(n) => (0..cx.sys.chats()).filter_map(|i| cx.sys.chat_row(i)).filter(|c| c.net == *n).nth(i),
        }
    }
}

/// Where something new can be written: the places in `Strings::nets`, the page for each, and how many there are.
fn ways(cx: &Cx<'_>) -> ([(usize, Id); 3], usize) {
    let all = [
        (can_send(cx), (0, Id::Nodes)),
        (cx.sys.built(Feature::App(Id::Post)), (1, Id::WriteTo)),
        (phone::is_there(cx.sys), (2, Id::Phone)),
    ];
    let (mut out, mut n) = ([(0, Id::Nodes); 3], 0);
    for (_, way) in all.into_iter().filter(|a| a.0) {
        (out[n], n) = (way, n + 1);
    }
    (out, n)
}

/// Deletes with a way back. A channel stays, without its messages.
fn delete(cx: &mut Cx<'_>, chat: &Chat) {
    cx.sys.delete_chat(chat.id);
    cx.toast_undo(if chat.channel.is_some() { cx.s.messages_deleted } else { cx.s.chat_deleted }, Gone::Chat);
}

fn delete_item(cx: &Cx<'_>, m: &mut Menu, chat: &Chat, id: u16) {
    // An empty channel has nothing to delete.
    if chat.channel.is_none() || chat.is_used() {
        let name = if chat.channel.is_some() { cx.s.delete_all_messages } else { cx.s.delete_chat };
        m.group().item(name, 'T', id);
    }
}

fn draw_chat(c: &mut Canvas<'_>, r: Rect, s: &Strings, chat: &Chat, when: &str, on: bool) {
    let (first, second) = c.two_lines(r, (8, 23));
    let ink = if on { Ink::White } else { Ink::Black };
    c.fill(r, if on { Ink::Black } else { Ink::White });
    let sms = chat.net == Net::Sms;
    c.image(8, first - 1, if sms { &icons::STATUS_MESSAGE } else { &icons::STATUS_MESH }, ink);
    let new = chat.unread > 0;
    c.label(26, first, 150, &chat.name, if new { &UI_BOLD } else { &UI }, ink);
    c.label_right(232, first + 1, 50, when, &SMALL, ink);
    let author = if chat.mine { s.you } else { &chat.author };
    let sep = if author.is_empty() { "" } else { ": " };
    // First, where no name or text can push it out of sight.
    let mark = if chat.stranger { text!("{} · ", s.stranger) } else { Str::<24>::new() };
    let text = if chat.picture && chat.text.is_empty() { s.a_picture } else { &chat.text };
    let line: Str<144> = text!("{mark}{author}{sep}{text}");
    c.label(26, second, if new { 184 } else { 206 }, &line, &SMALL, ink);
    if new {
        c.round(Rect::new(216, second - 2, 16, 13), 6, ink);
        let n: Str<4> = if chat.unread > 9 { "9+".into() } else { text!("{}", chat.unread) };
        c.label_centre(224, second + 1, 28, &n, &SMALL_BOLD, ink.flip());
    }
    if !on {
        c.dots(8, r.bottom() - 1, 224, Ink::Black);
    }
}

impl Screen for Messages {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, today) = (cx.s, cx.sys.now().moment().day);
        ui.title(s.messages);
        let count = if self.net == 0 { cx.sys.chats() } else { (0..).map_while(|i| self.shown(cx, i)).count() };
        let mut list = self.list;
        let event = ui.autofocus().list(CONTENT, 37, count, &mut list, |c, r, i, on| {
            if let Some(chat) = self.shown(cx, i) {
                draw_chat(c, r, s, &chat, &if chat.is_used() { cx.when(today, chat.at) } else { Str::new() }, on);
            }
        });
        self.list = list;
        let mut nav = Nav::Stay;
        if count == 0 {
            ui.empty(&icons::APP_MESSAGES, s.no_messages, "", None);
        }
        if let Some(ListEvent::Open(i)) = event {
            nav = self.shown(cx, i).map_or(Nav::Stay, |c| Nav::Go(Id::Conversation, c.id));
        }
        let mut bar = ui.bar();
        let post = cx.sys.built(Feature::App(Id::Post));
        if bar.left(s.new) {
            let (ways, n) = ways(cx);
            match n {
                0 | 1 => nav = Nav::Go(ways[0].1, 0),
                _ => choose(cx, NEW, ways[..n].iter().map(|w| s.nets[w.0]), None),
            }
        }
        if cx.sys.built(Feature::App(Id::Nodes)) || post {
            let nodes = bar.left(s.nodes);
            nav = if nodes { Nav::Go(Id::Nodes, 0) } else { nav };
        }
        let name = self.net.checked_sub(1).and_then(|n| s.nets.get(n)).copied().unwrap_or(s.all);
        if bar.pop(name) {
            choose(cx, 0, core::iter::once(s.all).chain(s.nets), Some(self.net));
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        if cx.sys.built(Feature::App(Id::Post)) {
            m.item(cx.s.nets[1], 'R', POST);
        }
        if let Some(chat) = self.shown(cx, self.list.sel()) {
            delete_item(cx, m, &chat, DELETE);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Chosen(i) if i >= NEW => {
                let to = ways(cx).0.get(usize::from(i - NEW)).map_or(Id::Nodes, |w| w.1);
                return Nav::Go(to, 0);
            }
            Message::Chosen(i) => (self.net, self.list) = (i.into(), ListState::new()),
            Message::Command(POST) => return Nav::Go(Id::Post, 0),
            Message::Command(_) => {
                if let Some(chat) = self.shown(cx, self.list.sel()) {
                    delete(cx, &chat);
                }
            }
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.list, self.net as u32, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.list, self.net) = (restore_list(r), r.0[2] as usize);
    }
}

/// The field for one line of text; it grows upwards.
const FIELD: Rect = Rect::new(6, 255, 192, 26);
const FIELD_LINES: i32 = 5;

/// How a message is drawn: its face, how far lines are apart, their width, and
/// the height of a line of notes below it.
struct Look {
    font: &'static Font,
    /// For what leads to the rest of a long message.
    more: &'static Font,
    lead: i32,
    text: i32,
    note: i32,
}

impl Look {
    fn of(large: bool) -> Self {
        if large {
            Self { font: &LARGE, more: &LARGE, lead: 20, text: 184, note: 16 }
        } else {
            Self { font: &UI, more: &UI_BOLD, lead: 15, text: 160, note: 13 }
        }
    }

    /// What the device says of itself is nobody's word: it has no bubble, and
    /// goes over the whole width.
    fn lines<'m>(&self, m: &'m Line) -> impl Iterator<Item = &'m str> {
        self.font.lines(&m.text, if m.aside { 224 } else { self.text })
    }

    /// The bubble alone.
    fn bubble(&self, m: &Line) -> i32 {
        let more = usize::from(m.whole.is_some() || m.picture.is_some());
        let rows = if m.text.is_empty() { 1 } else { self.lines(m).count().max(1) + more };
        self.lead * (rows as i32 - 1) + self.font.cap + 15
    }

    /// With its notes and the space to the next one.
    fn height(&self, m: &Line) -> i32 {
        self.bubble(m) + 6 + self.note * if m.sent.is_some() { 2 } else { 1 }
    }
}

/// "09:12", or with the day if it is not today.
fn day_and_time(cx: &Cx<'_>, today: i32, at: Moment) -> Str<32> {
    let clock = cx.clock(at.minute);
    if cx.today().is_some() && at.day == today {
        clock.as_str().into()
    } else {
        text!("{}, {clock}", cx.s.day_month(at.day))
    }
}

/// What the time by the sender's clock says: "Sent 3 Dec, 09:12".
fn sent(cx: &Cx<'_>, today: i32, m: &Line) -> Option<Str<64>> {
    let (what, at) = match m.sent? {
        SentTime::Earlier(at) => (cx.s.sent_earlier, at),
        SentTime::Ahead(at) => (cx.s.sent_ahead, at),
        SentTime::At(at) => (cx.s.sent_at, at),
    };
    Some(text!("{what} {}", day_and_time(cx, today, at)))
}

/// "10:02 · 2 hops · −97 dBm", "10:00 · Delivered"
fn note(cx: &Cx<'_>, today: i32, m: &Line) -> Str<96> {
    let s = cx.s;
    let mut n: Str<96> = Str::new();
    if !m.author.is_empty() {
        n.push_str(&m.author);
    }
    let sep = |n: &mut Str<96>| n.push_str(if n.is_empty() { "" } else { " · " });
    if m.unproven {
        sep(&mut n);
        n.push_str(s.unproven);
    }
    if m.at.is_known() {
        sep(&mut n);
        n.push_str(&day_and_time(cx, today, m.at));
    }
    if let Some(d) = m.delivery {
        sep(&mut n);
        match d {
            Delivery::Relayed(by) if !by.is_empty() => {
                n.push_str(s.heard_by);
                n.push_str(" ");
                n.push_str(&by);
            }
            Delivery::Waiting => n.push_str(s.deliveries[0]),
            Delivery::Sent => n.push_str(s.deliveries[1]),
            Delivery::Relayed(_) => n.push_str(s.deliveries[2]),
            Delivery::Delivered => n.push_str(s.deliveries[3]),
            Delivery::Failed => n.push_str(s.deliveries[4]),
            Delivery::Sending => n.push_str(s.deliveries[5]),
            Delivery::Perhaps => n.push_str(s.deliveries[6]),
            Delivery::Going(far) => n.push_str(&text!("{} {far} %", s.deliveries[5]) as &Str<32>),
            Delivery::Refused => n.push_str(s.deliveries[7]),
            Delivery::Demanding => n.push_str(s.deliveries[8]),
            Delivery::Unanswered => n.push_str(s.deliveries[9]),
        }
    }
    if let Some(h) = m.hops {
        sep(&mut n);
        n.push_str(&hops_text(s, h));
    }
    if let Some(d) = m.dbm {
        let sign = if d < 0 { "−" } else { "" };
        sep(&mut n);
        n.push_str(&text!("{sign}{} dBm", d.unsigned_abs()) as &Str<16>);
    }
    n
}

/// What leads to the rest of a message: its page, and its number there.
fn rest(m: &Line) -> Option<(Id, u32)> {
    m.picture.map(|p| (Id::LetterPicture, p.1)).or(m.whole.map(|w| (Id::Letter, w.1)))
}

/// What it says below the text: "Read all · 3 kB", "Picture · 3 kB".
fn more(s: &Strings, m: &Line) -> Option<Str<48>> {
    let (word, bytes) = m.picture.map(|p| (s.a_picture, p.0)).or(m.whole.map(|w| (s.read_all, w.0)))?;
    Some(text!("{word} · {}", size(bytes.into())))
}

fn draw_bubble(c: &mut Canvas<'_>, look: &Look, y: i32, m: &Line, notes: (&str, Option<&str>, Option<&str>)) {
    let (note, sent, more) = notes;
    let mine = m.delivery.is_some();
    let last = more.map_or(0, |t| look.more.width(t));
    let w = look.lines(m).map(|l| look.font.width(l)).max().unwrap_or(0).max(last) + 16;
    let h = look.bubble(m);
    let x = if mine { 232 - w } else { 8 };
    let (ink, paper) = if mine { (Ink::White, Ink::Black) } else { (Ink::Black, Ink::White) };
    if !m.aside {
        c.card(Rect::new(x, y, w, h), 6, 1, Ink::Black, paper);
    }
    for (i, l) in look.lines(m).enumerate() {
        c.text(if m.aside { 8 } else { x + 8 }, y + 8 + i as i32 * look.lead, l, look.font, ink);
    }
    if let Some(t) = more {
        c.text(x + 8, y + h - 7 - look.more.cap, t, look.more, ink);
    }
    if mine {
        c.label_right(232, y + h + 4, 224, note, &SMALL, Ink::Black);
    } else {
        c.label(8, y + h + 4, 224, note, &SMALL, Ink::Black);
    }
    if let Some(t) = sent {
        c.label(8, y + h + 4 + look.note, 224, t, &SMALL_BOLD, Ink::Black);
    }
}

/// Argument: the conversation.
#[derive(Default)]
pub struct Conversation {
    id: u32,
    edit: Edit,
    /// Pixels between the newest message and the bottom.
    up: i32,
    /// They belong to large text.
    large: bool,
    /// Where the last message in sight leads that has more than its bubble.
    long: Option<(Id, u32)>,
}

impl Conversation {
    /// The node that this is with, where it has a page.
    fn node(&self, cx: &Cx<'_>) -> Option<u32> {
        let all = (0..cx.sys.nodes()).filter(|_| can_send(cx)).filter_map(|i| cx.sys.node(i));
        all.into_iter().find(|n| n.net == Net::MeshCore && n.chat == Some(self.id)).map(|n| n.id)
    }

    /// `up` for the same message at the bottom when it is drawn otherwise.
    fn moved(&self, cx: &Cx<'_>, old: &Look, new: &Look) -> i32 {
        let (mut was, mut up) = (0, 0);
        for m in (0..).map_while(|i| cx.sys.message(self.id, i)) {
            let (a, b) = (old.height(&m), new.height(&m));
            if was + a > self.up {
                return up + (self.up - was) * b / a;
            }
            (was, up) = (was + a, up + b);
        }
        up
    }

    /// The messages, from the row `top` down to the row `end`. Gives the page
    /// of one that somebody wants to see whole.
    fn lines(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, top: i32, end: i32) -> Option<(Id, u32)> {
        let area = Rect::new(0, top, CONTENT.w, end - top);
        let room = end - 1 - top - 8;
        if let Some((_, dy)) = ui.pulled(area, Some((area.h - 40).max(40))) {
            self.up += dy;
        }
        for (k, by) in [(Key::Up, 40), (Key::Down, -40), (Key::PageUp, 180), (Key::PageDown, -180)] {
            if ui.key(k) {
                self.up += by;
            }
        }
        self.up = self.up.max(0);
        let look = Look::of(ui.c.is_large());
        if core::mem::replace(&mut self.large, ui.c.is_large()) != self.large {
            self.up = self.moved(cx, &Look::of(!self.large), &look);
        }
        // Only as many messages are asked for as the scroll position needs.
        let (mut all, mut count) = (0, 0);
        while all < room + self.up {
            let Some(m) = cx.sys.message(self.id, count) else { break };
            (all, count) = (all + look.height(&m), count + 1);
        }
        self.up = self.up.min((all - room).max(0));
        let mut y = if all <= room { top + 8 + all } else { end - 1 + self.up };
        // Their bubbles are where they were drawn last.
        let tapped = match ui.gesture(area) {
            Some(Gesture::Tap(p)) => Some(p),
            _ => None,
        };
        let (mut at, mut open) = (y, None);
        self.long = None;
        for back in 0..count {
            let Some(m) = cx.sys.message(self.id, back) else { break };
            at -= look.height(&m);
            if let Some(to) = rest(&m).filter(|_| at < end) {
                self.long = self.long.or(Some(to));
                let there = tapped.is_some_and(|p| (at..at + look.bubble(&m)).contains(&p.y));
                open = open.or(there.then_some(to));
            }
        }
        if open.is_some() {
            ui.take();
            return open;
        }
        if !ui.drawing() {
            return None;
        }
        let today = cx.sys.now().moment().day;
        // They are counted from the newest one up.
        let is_top = cx.sys.message(self.id, count).is_none() && self.up == (all - room).max(0);
        let part = Extent { group: 0, first: -self.up, row: 0, across: 1, is_top, is_end: self.up == 0 };
        ui.c.tell(area, |at| Told::View { at, part });
        ui.clipped(area, |ui| {
            for back in 0..count {
                let Some(m) = cx.sys.message(self.id, back) else { break };
                y -= look.height(&m);
                if y < end {
                    let (note, sent, more) = (note(cx, today, &m), sent(cx, today, &m), more(cx.s, &m));
                    draw_bubble(&mut ui.c, &look, y, &m, (&note, sent.as_deref(), more.as_deref()));
                }
            }
        });
        if count == 0 {
            let why = if cx.sys.can_write(self.id) { cx.s.no_messages_why } else { "" };
            ui.empty(&icons::APP_MESSAGES, cx.s.no_messages, why, None);
        }
        None
    }

    /// The text message that we wrote last, if it may not have gone out. It goes again only by the owner's word.
    fn unsent(&self, cx: &Cx<'_>) -> Option<Str<240>> {
        if !phone::is_there(cx.sys) {
            return None;
        }
        let last = (0..).map_while(|i| cx.sys.message(self.id, i)).find(|m| m.delivery.is_some())?;
        let again = matches!(last.delivery, Some(Delivery::Failed | Delivery::Perhaps));
        let is_sms = cx.sys.chat(self.id)?.net == Net::Sms;
        (again && is_sms && cx.sys.can_write(self.id)).then_some(last.text)
    }

    fn send(&mut self, cx: &mut Cx<'_>) {
        let len = cx.sys.draft(self.id).map_or(0, |d| d.text().len());
        if len > cx.sys.limit(self.id) {
            cx.toast(cx.s.too_long);
        } else if len > 0 {
            cx.sys.send(self.id);
            // It stays where a message must carry the time, and nobody knows it,
            // or if it could not be stored, which the shell tells.
            if cx.sys.draft(self.id).is_some_and(|d| !d.text().trim().is_empty()) {
                if !cx.sys.knows_time() {
                    cx.toast(cx.s.needs_clock);
                }
                return;
            }
            (self.up, self.edit) = (0, Edit::default());
        }
    }
}

impl Screen for Conversation {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.id = arg;
        cx.sys.mark_read(arg);
        self.edit = cx.sys.draft(arg).map_or(Edit::default(), |d| Edit::at_end(d.text()));
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        // Gone, with whoever it was: strangers make room for others.
        let Some(chat) = cx.sys.chat(self.id) else { return Nav::Back };
        ui.title_back(&chat.name);
        // What is sent cannot be taken back, so that Enter alone makes a new
        // line, unless its owner wants it the other way round.
        let mut send = matches!(ui.press(), Some(Press { key: Key::Enter, shift, .. })
            if shift != (cx.sys.pref(Pref::EnterSends) != 0));
        if send {
            ui.take();
        }
        let limit = cx.sys.limit(self.id);
        let mut left = limit as i32;
        let mut top = FIELD.y;
        if let Some(d) = cx.sys.draft(self.id) {
            top = ui.autofocus().tall_field(FIELD, FIELD_LINES, &mut self.edit, d, s.message_hint);
            left -= d.text().len() as i32;
        }
        let mut from = CONTENT.y;
        // The title may be too short for the end of the key.
        let key = chat.key_end();
        if chat.stranger || key.is_some() {
            let note = if chat.stranger { s.stranger_note } else { s.namesake_note };
            let key = key.unwrap_or("");
            // The larger key only where the note stays whole beside it.
            let x = ui.c.label_right(232, from + 5, 218 - SMALL_BOLD.width(note), key, &SMALL, Ink::Black);
            ui.c.label(8, from + 5, x - 14, note, &SMALL_BOLD, Ink::Black);
            from += 19;
            ui.c.hline(0, from - 1, CONTENT.w);
        }
        if !cx.sys.can_write(self.id) {
            // Nothing to write in, so that nobody waits for an answer to it.
            let read = self.lines(ui, cx, from, BAR_TOP - 36);
            ui.c.hline(0, BAR_TOP - 36, CONTENT.w);
            ui.c.label(8, BAR_TOP - 29, 224, s.mesh_listens, &SMALL_BOLD, Ink::Black);
            ui.c.label(8, BAR_TOP - 15, 224, s.mesh_listens_why, &SMALL, Ink::Black);
            _ = ui.bar();
            return read.map_or(Nav::Stay, |(id, n)| Nav::Go(id, n));
        }
        if let Some((id, n)) = self.lines(ui, cx, from, top - 7) {
            return Nav::Go(id, n);
        }
        ui.c.hline(0, top - 7, CONTENT.w);
        send |= ui.button(Rect::new(203, 255, 31, 26), Button::only(&icons::SEND, cx.s.send).on(true));
        if send {
            self.send(cx);
        }
        let mut bar = ui.bar();
        if bar.left(Button::new(s.position).icon(&icons::LOCATE)) {
            let (head, body) = (s.position_head, s.position_ask.into());
            cx.ask(Question { id: 0, head, body, icon: Some(&icons::LOCATE), yes: s.send });
        }
        if bar.left(s.quick) {
            choose(cx, 0, s.quick_texts, None);
        }
        // Only when it matters: nobody counts letters before.
        if left > (limit as i32 / 4).min(200) {
            return Nav::Stay;
        }
        let font = if left < 0 { &SMALL_BOLD } else { &SMALL };
        let sign = if left < 0 { "−" } else { "" };
        let room: Str<24> = text!("{sign}{} {}", left.unsigned_abs(), s.left);
        ui.c.text_right(232, BAR_TOP + 13, &room, font, Ink::Black);
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        if cx.sys.chat(self.id).is_some_and(|c| c.channel.is_some()) {
            m.item(s.channel_word, 'D', 0);
        } else if self.node(cx).is_some() {
            m.item(s.node_word, 'D', 0);
        }
        m.item(s.mesh_nodes, 'N', 1);
        if phone::is_there(cx.sys) {
            m.item(s.call, 'L', 2);
        }
        if let Some((to, _)) = self.long {
            m.item(if to == Id::Letter { s.read_all } else { s.open }, 'O', 5);
        }
        if self.unsent(cx).is_some() || cx.sys.has_unsent(self.id) {
            m.item(s.send_again, 'R', 4);
        }
        if let Some(chat) = cx.sys.chat(self.id) {
            delete_item(cx, m, &chat, 3);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(0) => {
                if let Some(c) = cx.sys.chat(self.id).and_then(|c| c.channel) {
                    return Nav::Go(Id::Channel, c);
                }
                return self.node(cx).map_or(Nav::Stay, |id| Nav::Go(Id::MeshNode, id));
            }
            Message::Command(1) => return Nav::Go(Id::Nodes, 0),
            Message::Command(2) => {
                let number = cx.sys.number_of(self.id);
                return if number.is_empty() { Nav::Go(Id::Phone, 0) } else { phone::dial(cx, &number) };
            }
            Message::Command(5) => return self.long.map_or(Nav::Stay, |(id, n)| Nav::Go(id, n)),
            Message::Command(4) if cx.sys.has_unsent(self.id) => {
                if !cx.sys.send_again(self.id) {
                    cx.toast(cx.s.needs_clock);
                }
            }
            Message::Command(4) => {
                if let Some(t) = self.unsent(cx)
                    && let Some(d) = cx.sys.draft(self.id).filter(|d| d.text().is_empty())
                {
                    self.edit.insert(d, &t);
                    self.send(cx);
                }
            }
            Message::Command(_) => {
                if let Some(chat) = cx.sys.chat(self.id) {
                    delete(cx, &chat);
                }
                return Nav::Back;
            }
            Message::Confirmed(_) => {
                if cx.sys.fix().is_some() {
                    cx.sys.send_position(self.id);
                } else {
                    cx.toast(cx.s.no_position_yet);
                }
            }
            // Put into the field, to be changed or sent.
            Message::Chosen(i) => {
                let t = cx.s.quick_texts.get(usize::from(i)).copied().unwrap_or("");
                if let Some(d) = cx.sys.draft(self.id) {
                    self.edit.insert(d, t);
                }
            }
            // Gone with whoever it was; nobody has touched anything.
            Message::Notice(_) if cx.sys.chat(self.id).is_none() => return Nav::Back,
            Message::Notice(crate::Notice::Message { chat, .. }) if chat == self.id => cx.sys.mark_read(chat),
            _ => {}
        }
        Nav::Stay
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.sys.chat(self.id).map_or(Str::new(), |c| c.name)
    }
}

/// A long message, to be read like a note. Nothing can be changed in it.
/// Argument: its number.
#[derive(Default)]
pub struct Letter {
    number: u32,
    edit: Edit,
}

static LOOK: Page = Page { font: &UI, title: &UI, lead: 21, ruled: true };

impl Screen for Letter {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        (self.number, self.edit) = (arg, Edit::at(0));
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        // Gone with its conversation.
        let Some(chat) = cx.sys.letter_chat(self.number).and_then(|c| cx.sys.chat(c)) else { return Nav::Back };
        ui.title_back(&chat.name);
        match ui.press().map(|p| p.key) {
            Some(Key::Backspace) => {
                ui.take();
                return Nav::Back;
            }
            Some(Key::Char(_) | Key::Accent | Key::Enter | Key::Command('X' | 'x' | 'V' | 'v' | 'Z' | 'z')) => {
                ui.take()
            }
            _ => {}
        }
        let Some(text) = cx.sys.letter(self.number) else { return Nav::Back };
        ui.autofocus().page(CONTENT, &mut self.edit, text, &LOOK);
        let mut bar = ui.bar();
        if bar.left(cx.s.done) { Nav::Back } else { Nav::Stay }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Notice(_) if cx.sys.letter_chat(self.number).is_none() => Nav::Back,
            _ => Nav::Stay,
        }
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.sys.letter_chat(self.number).and_then(|c| cx.sys.chat(c)).map_or(Str::new(), |c| c.name)
    }

    fn save(&self) -> Resume {
        Resume([self.edit.caret() as u32, 0, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.edit = Edit::at(r.0[0] as usize);
    }
}

const AREA: Rect = Rect::new(0, CONTENT.y, PICTURE.0, PICTURE.1);

/// The picture of a message. It is read from what came only here, when the owner wants to see it.
/// Argument: the message's number.
#[derive(Default)]
pub struct LetterPicture(u32);

impl Screen for LetterPicture {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.0 = arg;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        // Gone with its conversation.
        let Some(chat) = cx.sys.letter_chat(self.0).and_then(|c| cx.sys.chat(c)) else { return Nav::Back };
        ui.title_back(&chat.name);
        match cx.sys.letter_picture(self.0) {
            Some(true) if ui.drawing() => {
                for y in 0..AREA.h {
                    for (w, bits) in cx.sys.letter_picture_row(y).into_iter().enumerate() {
                        ui.c.bits(w as i32 * 32, AREA.y + y, bits, u32::MAX);
                    }
                }
            }
            Some(true) => {}
            shown => {
                let text = if shown.is_none() { s.opening_picture } else { s.bad_picture };
                ui.c.label_centre(AREA.w / 2, AREA.y + AREA.h / 2 - 8, 224, text, &UI, Ink::Black);
            }
        }
        // Of a long text the bubble has only the beginning.
        let long = cx.sys.letter(self.0).is_some_and(|t| t.text().len() > 240);
        let mut bar = ui.bar();
        if bar.left(s.done) {
            return Nav::Back;
        }
        if long && bar.left(s.read_all) { Nav::Go(Id::Letter, self.0) } else { Nav::Stay }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Notice(_) if cx.sys.letter_chat(self.0).is_none() => Nav::Back,
            _ => Nav::Stay,
        }
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.sys.letter_chat(self.0).and_then(|c| cx.sys.chat(c)).map_or(Str::new(), |c| c.name)
    }
}
