//! `50-terminal` to `53-host-key`: a shell somewhere else, in 40 columns by
//! 21 rows, or on its side; and the hosts to reach it on.

use super::Id;
use crate::screen::{Cx, Message, Nav, Notice, Reply, Resume, Screen};
use crate::services::{HostState, Link};
use hand_ui::font::{SMALL, SMALL_BOLD, TERM6};
use hand_ui::{
    Button, CONTENT, Dialog, Dir, Edit, Gesture, Ink, Input, Key, ListEvent, ListState, Menu, Mode, Rect, Row, SCREEN,
    Str, StripKey, Ui, draw_row, icons, text,
};

/// The title strip when the device lies on its side.
const STRIP: i32 = 14;
/// Pixels of a drag for each row of the scrollback.
const DRAG: i32 = 12;

#[derive(Default)]
pub struct Terminal {
    wide: bool,
    /// Pixels dragged that were not enough for a row.
    rest: i32,
    /// The end of the connection was told.
    told: bool,
}

impl Terminal {
    fn turn(&mut self, cx: &mut Cx<'_>, wide: bool) {
        self.wide = wide;
        cx.sys.set_wide(wide);
    }

    fn draw_wide(ui: &mut Ui<'_>, cx: &Cx<'_>) {
        let now = cx.clock(cx.sys.now().moment().minute);
        ui.c.sideways(|c| {
            c.fill(Rect::new(0, 0, SCREEN.h, STRIP), Ink::Black);
            c.text_fit(4, 3, 220, &cx.sys.name(), &SMALL_BOLD, Ink::White);
            let (columns, rows) = cx.sys.console_size();
            let right: Str<32> = text!("{columns} x {rows}   {now}");
            c.text_right(SCREEN.h - 4, 3, &right, &SMALL, Ink::White);
            cx.sys.draw_console(c, STRIP + 2);
        });
    }

    fn scroll(&mut self, cx: &mut Cx<'_>, pixels: i32) {
        let all = self.rest + pixels;
        self.rest = all % DRAG;
        if all / DRAG != 0 {
            cx.sys.scroll_console(all / DRAG);
        }
    }

    fn notice_end(&mut self, cx: &mut Cx<'_>) {
        if matches!(cx.sys.link(), Link::Closed(_)) && !self.told {
            self.told = true;
            cx.toast(cx.s.link_closed);
        }
    }
}

impl Screen for Terminal {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        self.turn(cx, false);
        self.told = matches!(cx.sys.link(), Link::Closed(_));
    }

    fn save(&self) -> Resume {
        Resume([self.wide.into(), 0, 0, 0, 0, 0])
    }

    fn restore(&mut self, cx: &mut Cx<'_>, r: &Resume) {
        self.turn(cx, r.0[0] != 0);
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.sys.name()
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let closed = matches!(cx.sys.link(), Link::Closed(_));
        if !self.wide {
            ui.title(&cx.sys.name());
        }
        ui.set_mode(Mode::Terminal);
        // Keys that belong to the shell are left alone.
        if let Some(Input::Key(p)) = ui.input()
            && !matches!(
                p.key,
                Key::Menu | Key::Command(_) | Key::Symbols | Key::QuickPanel | Key::Volume | Key::PowerMenu
            )
        {
            ui.take();
            // What is left can be read; then any key leaves.
            if closed {
                return Nav::Back;
            }
            cx.sys.type_key(p.key);
        }
        if self.wide {
            Self::draw_wide(ui, cx);
        } else {
            cx.sys.draw_console(&mut ui.c, CONTENT.y + 3);
            match ui.key_strip(cx.ctrl) {
                Some(StripKey::Ctrl) => cx.tap_ctrl(),
                Some(StripKey::Press(k)) => cx.sys.type_key(k),
                None => {}
            }
        }
        // On its side, the device's left edge is at the top.
        let (area, right) =
            if self.wide { (Rect::new(0, 0, SCREEN.w, SCREEN.h), Dir::Up) } else { (CONTENT, Dir::Right) };
        match ui.gesture(area) {
            // There is no arrow back in the title, so a movement to the
            // right is.
            Some(Gesture::Drop { swipe: Some(d), .. }) if d == right => {
                ui.take();
                return Nav::Back;
            }
            Some(Gesture::Drag { dx, dy, held: false, .. }) => {
                ui.take();
                self.scroll(cx, if self.wide { dx } else { dy });
            }
            Some(Gesture::Drop { .. }) => self.rest = 0,
            _ => {}
        }
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        let open = matches!(cx.sys.link(), Link::Open);
        m.item(if self.wide { s.upright } else { s.on_its_side }, 'W', 0).item(s.paste, 'V', 1);
        if !open {
            m.off(s.link_closed);
        }
        m.group().item(s.disconnect, 'D', 2);
        if !open {
            m.off(s.link_closed);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(0) => self.turn(cx, !self.wide),
            Message::Command(1) => {
                if let Some(t) = cx.tools.as_deref()
                    && !cx.sys.paste_console(&t.clip)
                {
                    cx.toast(cx.s.too_long);
                }
            }
            Message::Command(2) => {
                self.told = true;
                cx.sys.disconnect();
                return Nav::Back;
            }
            Message::Notice(Notice::Changed) => self.notice_end(cx),
            _ => {}
        }
        Nav::Stay
    }
}

/// `52-ssh-hosts`.
#[derive(Default)]
pub struct Hosts {
    list: ListState,
    /// The connection was asked for here, and goes on to the terminal.
    waiting: bool,
}

impl Hosts {
    fn connect(&mut self, cx: &mut Cx<'_>) -> Nav {
        let i = self.list.sel();
        match cx.sys.host(i) {
            None => return Nav::Stay,
            // One goes back to where one was.
            Some(h) if h.state == HostState::Connected => return Nav::Go(Id::Terminal, 0),
            Some(_) => {}
        }
        cx.sys.connect(i);
        self.waiting = true;
        self.follow(cx)
    }

    /// What the connection has come to.
    fn follow(&mut self, cx: &mut Cx<'_>) -> Nav {
        if !self.waiting {
            return Nav::Stay;
        }
        match cx.sys.link() {
            Link::Open => {
                self.waiting = false;
                return Nav::Go(Id::Terminal, 0);
            }
            Link::Closed(why) => {
                self.waiting = false;
                cx.toast(if why.is_empty() { cx.s.link_closed } else { &why });
            }
            // The row says it.
            Link::Connecting => {}
            _ => return Nav::Go(Id::HostAsks, 0),
        }
        Nav::Stay
    }
}

impl Screen for Hosts {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.hosts);
        let count = (0..).take_while(|i| cx.sys.host(*i).is_some()).count();
        let connecting = self.waiting && cx.sys.link() == Link::Connecting;
        let mut go = false;
        if count == 0 {
            ui.empty(&icons::APP_TERMINAL, s.no_hosts, s.no_hosts_why, None);
        } else {
            let event = ui.autofocus().list(CONTENT, 33, count, &mut self.list, |c, r, i, on| {
                let Some(h) = cx.sys.host(i) else { return };
                let mark = match h.state {
                    HostState::Plain => None,
                    HostState::Known => Some(&icons::CHECK),
                    HostState::New => Some(&icons::ALERT),
                    HostState::Connected => Some(&icons::FORWARD),
                };
                let detail = if on && connecting { s.connecting } else { &h.detail };
                draw_row(c, r, &Row::new(&h.name).second(detail).bold().mark(mark), on);
            });
            go = matches!(event, Some(ListEvent::Open(_)));
        }
        let mut bar = ui.bar();
        go |= bar.left(s.connect);
        if bar.left(s.new) {
            cx.toast(s.not_yet);
        }
        if bar.right(s.host_keys) {
            // The third tab holds the keys to log in with.
            return Nav::Go(Id::Vault, 2);
        }
        if go { self.connect(cx) } else { Nav::Stay }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Notice(Notice::Changed) | Message::Reply(Reply::Done) => self.follow(cx),
            _ => Nav::Stay,
        }
    }

    fn save(&self) -> Resume {
        super::parts::save_list(&self.list, 0, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.list = super::parts::restore_list(r);
    }
}

/// `53-host-key`, a sheet: what the host's key is, or what it wants to know.
#[derive(Default)]
pub struct HostAsks {
    /// The question that the answer is for.
    asked: Option<Link>,
    answer: Str<64>,
    edit: Edit,
}

impl HostAsks {
    fn draw_key(ui: &mut Ui<'_>, r: Rect, kind: &str, print: &str) {
        let (x, y) = (r.x + 14, r.y + 6);
        ui.c.text(x, y, &text!("{kind} SHA256:") as &Str<40>, &TERM6, Ink::Black);
        let mut rest = print;
        for i in 1..4 {
            let (line, more) = rest.split_at_checked(20).unwrap_or((rest, ""));
            ui.c.text(x, y + 13 * i, line, &TERM6, Ink::Black);
            rest = more;
        }
    }
}

fn asks(l: &Link) -> bool {
    !matches!(l, Link::Open | Link::Connecting | Link::Closed(_))
}

impl Screen for HostAsks {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let link = cx.sys.link();
        if self.asked != Some(link) {
            // What was typed for one question must not answer the next.
            *self = Self { asked: Some(link), ..Self::default() };
            ui.refocus();
        }
        let name = cx.sys.name();
        let field = |ui: &mut Ui<'_>, me: &mut Self, r: Rect, y: i32| {
            let field = Rect::new(r.x + 12, r.y + y, r.w - 24, 26);
            ui.autofocus().field(field, &mut me.edit, &mut me.answer, "");
        };
        let cancel = Button::new(s.cancel);
        let used = match &link {
            Link::NewKey { kind, print } => {
                let body: Str<160> = text!("{}{name}{}", s.new_host_ask[0], s.new_host_ask[1]);
                let d = Dialog { head: s.new_host, body: &body, room: 62, ..Dialog::default() };
                let used = ui.dialog(&d, &[cancel.enter(), Button::new(s.trust)], |ui, r| {
                    Self::draw_key(ui, r, kind, print);
                });
                if used == Some(1) {
                    cx.sys.trust_key();
                }
                used
            }
            // Nothing here goes on by one tap or by Enter: the new key must
            // be read and typed.
            Link::ChangedKey { kind, print } => {
                let body: Str<160> = text!("{name}{}", s.changed_host_why);
                let icon = Some(&icons::ALERT);
                let d = Dialog { head: s.changed_host, body: &body, icon, room: 112, y: Some(24) };
                let used = ui.dialog(&d, &[cancel, Button::new(s.replace)], |ui, r| {
                    Self::draw_key(ui, r, kind, print);
                    ui.c.text(r.x + 14, r.y + 66, s.type_key_end, &SMALL, Ink::Black);
                    field(ui, self, r, 80);
                });
                if used == Some(1) && !cx.sys.replace_key(&self.answer) {
                    cx.toast(s.other_key);
                    return Nav::Stay;
                }
                used
            }
            Link::Password => {
                let body: Str<64> = text!("{} {name}", s.password_for);
                let d = Dialog { head: s.connect, body: &body, room: 30, y: Some(120), ..Dialog::default() };
                let used = ui.dialog(&d, &[cancel, Button::new(s.connect).enter()], |ui, r| field(ui, self, r, -2));
                if used == Some(1) {
                    cx.sys.answer_host(&self.answer);
                }
                used
            }
            // In the face of the terminal and in a frame: these are the
            // host's words, not the device's.
            Link::Question { text, shown } => {
                let head: Str<48> = text!("{name} {}", s.host_asks);
                let note = if *shown { s.answer_shown } else { s.answer_hidden };
                let d = Dialog { head: &head, body: s.host_words, room: 100, y: Some(60), ..Dialog::default() };
                let used = ui.dialog(&d, &[cancel, Button::new(s.answer).enter()], |ui, r| {
                    let frame = Rect::new(r.x + 12, r.y, r.w - 24, 48);
                    ui.c.frame(frame, 1, Ink::Black);
                    for (i, line) in TERM6.lines(text, frame.w - 12).take(3).enumerate() {
                        ui.c.text(frame.x + 6, frame.y + 6 + 13 * i as i32, line, &TERM6, Ink::Black);
                    }
                    field(ui, self, r, 54);
                    ui.c.text(r.x + 14, r.y + 86, note, &SMALL, Ink::Black);
                });
                if used == Some(1) {
                    cx.sys.answer_host(&self.answer);
                }
                used
            }
            _ => return Nav::Reply(Reply::Done),
        };
        if used == Some(0) || (used.is_none() && ui.key(Key::Backspace)) {
            cx.sys.disconnect();
        } else if used.is_none() {
            return Nav::Stay;
        }
        Nav::Reply(Reply::Done)
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let gone = m == Message::Notice(Notice::Changed) && !asks(&cx.sys.link());
        if gone { Nav::Reply(Reply::Done) } else { Nav::Stay }
    }

    fn is_sheet(&self) -> bool {
        true
    }
}
