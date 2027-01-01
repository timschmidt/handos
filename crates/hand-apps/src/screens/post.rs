//! `36-reticulum` and `36c-write-to`: messages by Reticulum, over the Wi-Fi.

use super::Id;
use crate::screen::{Cx, Message, Nav, Question, Screen};
use crate::services::{PostSaid, PostState, PostWay};
use hand_ui::font::{Font, SMALL, SMALL_BOLD, UI, UI_BOLD};
use hand_ui::tokens::layout::ROW;
use hand_ui::{Button, CONTENT, Canvas, Edit, Ink, Key, Menu, Rect, Row, Str, Ui, icons, text};

/// Digits of an address.
const DIGITS: usize = 32;
const USUAL_PORT: u16 = 4242;

// Of the menu.
const WRITE: u16 = 0;
const COPY: u16 = 1;
const FORGET: u16 = 2;

/// "9f3a 21c4 d001 0203", for reading out.
fn in_fours(digits: &str) -> Str<24> {
    let mut s = Str::new();
    for (i, c) in digits.chars().enumerate() {
        s.push_str(if i > 0 && i % 4 == 0 { " " } else { "" });
        s.push(c);
    }
    s
}

/// Digits below each other, half an address in a line.
fn draw_digits(c: &mut Canvas<'_>, y: i32, digits: &str, font: &'static Font) {
    let lead = if c.is_large() { 17 } else { 15 };
    for (i, half) in digits.as_bytes().chunks(DIGITS / 2).take(3).enumerate() {
        let half = core::str::from_utf8(half).unwrap_or("");
        c.label(8, y + lead * i as i32, 224, &in_fours(half), font, Ink::Black);
    }
}

/// What the connection is doing, or what it lacks.
fn state(cx: &Cx<'_>, p: &PostState) -> &'static str {
    let s = cx.s;
    match p.way {
        _ if p.server.is_empty() => s.post_needs[0],
        _ if p.address.is_empty() => s.post_needs[1],
        PostWay::Off => s.post_ways[0],
        PostWay::Offline => s.post_ways[1],
        PostWay::Blocked => s.vpn_waits,
        PostWay::Connecting => s.post_ways[2],
        PostWay::Failed => s.post_ways[3],
        PostWay::Open => s.post_ways[4],
    }
}

/// Who we are there, and the server that carries our messages. Nothing
/// connects to it before the owner has entered it and switched it on.
#[derive(Default)]
pub struct Post {
    server: Str<64>,
    port: Str<5>,
    name: Str<32>,
    edits: [Edit; 3],
    /// Something was typed that is not stored yet.
    typed: bool,
}

impl Post {
    /// Not with each letter: half a name of a server would be looked up, and
    /// that of somebody else found.
    fn store(&mut self, cx: &mut Cx<'_>) {
        if core::mem::take(&mut self.typed) {
            let port = self.port.parse().ok().filter(|p| *p != 0).unwrap_or(USUAL_PORT);
            cx.sys.set_server(&self.server, port);
            if cx.sys.mesh_name() != self.name {
                cx.sys.set_mesh_name(&self.name);
            }
        }
    }

    fn address(ui: &mut Ui<'_>, cx: &mut Cx<'_>, y: i32, p: &PostState) {
        let s = cx.s;
        ui.c.label(8, y, 100, s.post_address, &SMALL_BOLD, Ink::Black);
        if p.address.is_empty() {
            ui.c.prose((8, y + 14), 130, 12, s.post_no_address, &SMALL, Ink::Black, y + 14 + 36);
            if ui.button(Rect::new(146, y + 14, 86, 26), s.make_address) {
                cx.sys.make_identity();
            }
            return;
        }
        let said: Str<32> = match p.said {
            PostSaid::Nothing => s.post_said[0].into(),
            PostSaid::Soon => s.post_said[1].into(),
            PostSaid::Ago(m) => text!("{} {} {}", s.post_said[2], s.age(m), s.ago),
        };
        ui.c.label_right(232, y, 110, &said, &SMALL, Ink::Black);
        draw_digits(&mut ui.c, y + 15, &p.address, &UI_BOLD);
        // A tap copies it, as in a contact.
        if ui.touched(Rect::new(0, y, 240, 44)).clicked {
            ui.copy(&p.address);
        }
    }
}

impl Screen for Post {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        let p = cx.sys.post();
        (self.server, self.name) = (p.server, cx.sys.mesh_name());
        if p.port != USUAL_PORT {
            self.port = text!("{}", p.port);
        }
        self.edits = [&self.server, self.port.as_str(), &self.name].map(Edit::at_end);
    }

    fn leave(&mut self, cx: &mut Cx<'_>) {
        self.store(cx);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let p = cx.sys.post();
        ui.title_back(s.nets[1]);
        if !p.open {
            ui.empty(&icons::APP_MESSAGES, s.locked_word, s.unlock_to_read, None);
            return Nav::Stay;
        }
        let mut area = CONTENT;
        // A press on the switch while a server is being typed means that one.
        let ready = !self.server.trim().is_empty() && !p.address.is_empty();
        let row = Row::new(s.post_connect).second(state(cx, &p)).bold().toggle(p.on);
        if ui.row(area.take_top(ROW), &row).clicked {
            self.store(cx);
            if p.on || ready {
                cx.sys.set_post(!p.on, p.by_itself, p.strangers);
            } else {
                cx.toast(state(cx, &cx.sys.post()));
            }
        }
        let [server, port, name] = &mut self.edits;
        let y = area.y + 5;
        ui.c.label(8, y + 9, 42, s.post_server, &SMALL_BOLD, Ink::Black);
        if self.server.is_empty() {
            ui.autofocus();
        }
        let mut typed = ui.field(Rect::new(56, y, 112, 26), server, &mut self.server, s.post_server_hint);
        typed |= ui.number_field(Rect::new(172, y, 60, 26), port, &mut self.port, "4242");
        ui.c.label(8, y + 40, 42, s.post_name, &SMALL_BOLD, Ink::Black);
        typed |= ui.field(Rect::new(56, y + 31, 176, 26), name, &mut self.name, s.post_name_hint);
        self.typed |= typed;
        ui.c.dots(8, y + 64, 224, Ink::Black);
        Self::address(ui, cx, y + 72, &p);
        let mut area = Rect::new(0, y + 124, 240, 2 * ROW);
        ui.c.dots(8, area.y - 1, 224, Ink::Black);
        let row = Row::new(s.post_by_itself.0).second(s.post_by_itself.1).toggle(p.by_itself);
        if ui.row(area.take_top(ROW), &row).clicked {
            cx.sys.set_post(p.on, !p.by_itself, p.strangers);
        }
        let row = Row::new(s.post_strangers.0).second(s.post_strangers.1).toggle(p.strangers).last();
        if ui.row(area.take_top(ROW), &row).clicked {
            cx.sys.set_post(p.on, p.by_itself, !p.strangers);
        }
        let mut bar = ui.bar();
        let b = Button::new(s.post_announce);
        // Without the connection it would wait for ever, and nobody would say so.
        let lacks = if p.address.is_empty() { Some(s.post_needs[1]) } else { (!p.on).then_some(s.post_needs[2]) };
        if bar.left(lacks.map_or(b, |why| b.disabled(why))) {
            self.store(cx);
            cx.sys.announce();
        }
        if bar.right(s.post_write) {
            return Nav::Go(Id::WriteTo, 0);
        }
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        m.item(s.post_write, 'N', WRITE);
        if !cx.sys.post().address.is_empty() {
            m.item(s.post_copy, 'A', COPY).group().item(s.post_forget, 'T', FORGET);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let s = cx.s;
        match m {
            Message::Command(WRITE) => return Nav::Go(Id::WriteTo, 0),
            Message::Command(COPY) => {
                let address = cx.sys.post().address;
                cx.copy(&address);
            }
            Message::Command(_) => {
                let (head, body) = (s.post_forget, s.post_forget_ask.into());
                cx.ask(Question { id: 0, head, body, icon: Some(&icons::ALERT), yes: s.delete });
            }
            Message::Confirmed(_) => cx.sys.forget_identity(),
            _ => {}
        }
        Nav::Stay
    }
}

/// Begins a conversation with somebody whose address the owner has.
#[derive(Default)]
pub struct WriteTo {
    address: Str<48>,
    name: Str<32>,
    edits: [Edit; 2],
}

impl Screen for WriteTo {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.post_write);
        let [address, name] = &mut self.edits;
        ui.c.label(8, 32, 224, s.post_their_address, &SMALL_BOLD, Ink::Black);
        ui.autofocus().field(Rect::new(8, 46, 224, 26), address, &mut self.address, "");
        // The digits again in fours, to compare them with what was read out.
        let digits = self.address.chars().filter(char::is_ascii_hexdigit).count();
        let count: Str<24> = text!("{digits} {} {DIGITS}", s.of);
        ui.c.label_right(232, 78, 60, &count, &SMALL, Ink::Black);
        let mut plain: Str<48> = Str::new();
        self.address.chars().filter(char::is_ascii_hexdigit).for_each(|c| plain.push(c));
        draw_digits(&mut ui.c, 78, &plain, &UI);
        ui.c.label(8, 130, 224, s.post_their_name, &SMALL_BOLD, Ink::Black);
        ui.field(Rect::new(8, 144, 224, 26), name, &mut self.name, "");
        ui.c.prose((8, 180), 224, 13, s.post_write_note, &SMALL, Ink::Black, hand_ui::BAR_TOP - 3);
        let write = Button::new(s.post_begin).enter();
        let mut bar = ui.bar();
        if bar.left(if digits == DIGITS { write } else { write.disabled(s.post_bad_address) }) {
            match cx.sys.write_to(&self.address, &self.name) {
                Some(chat) => return Nav::Replace(Id::Conversation, chat),
                None => cx.toast(s.post_bad_address),
            }
        }
        if self.address.is_empty() && ui.key(Key::Backspace) { Nav::Back } else { Nav::Stay }
    }
}
