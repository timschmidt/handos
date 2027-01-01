//! `33-phone`, `33b-recent` and `34-call`. Only on devices with a modem.

use super::Id;
use super::contacts::initials;
use super::parts::{Face, pad_key, pad_place};
use crate::screen::{Cx, Message, Nav, Screen};
use crate::services::{Call, CallKind, Lock, Modem, Part, System};
use crate::strings::Strings;
use hand_ui::font::{Font, HEAD, NUM26, SMALL, SMALL_BOLD, UI, UI_BOLD};
use hand_ui::{
    Button, CONTENT, Canvas, Dialog, Edit, Ink, Key, ListEvent, ListState, Mode, Rect, Row, Str, TextBuf, Ui, draw_row,
    icons, text,
};

/// Without it the pages are empty, and what they would need is not in the firmware.
const BUILT: bool = cfg!(feature = "cellular");

/// Whether the device has a modem that something works.
pub(crate) fn is_there(sys: &dyn System) -> bool {
    BUILT && sys.has(Part::Modem)
}

/// The call that rings or runs.
pub(crate) fn call(sys: &dyn System) -> Option<Call> {
    if BUILT { sys.call() } else { None }
}

#[derive(Default)]
pub struct Phone {
    tab: usize,
    number: Str<24>,
    list: ListState,
}

/// Opens the conversation with a number.
pub(super) fn write_text(cx: &mut Cx<'_>, number: &str) -> Nav {
    if !BUILT {
        return Nav::Stay;
    }
    match cx.sys.text_to(number) {
        Some(chat) => Nav::Go(Id::Conversation, chat),
        None => {
            cx.toast(cx.s.not_now_sent);
            Nav::Stay
        }
    }
}

/// Calls it, or says why not.
pub(super) fn dial(cx: &mut Cx<'_>, number: &str) -> Nav {
    if !BUILT {
        return Nav::Stay;
    }
    if let Some(i) = cx.sys.modem().place() {
        cx.toast(cx.s.modem_says[i]);
        return Nav::Stay;
    }
    cx.sys.dial(number);
    Nav::Go(Id::InCall, 0)
}

/// The buttons for a call and a text. Where the SIM card is closed, that comes first.
fn reach(bar: &mut hand_ui::Bar<'_, '_>, cx: &mut Cx<'_>, number: &str, main: bool) -> Option<Nav> {
    let s = cx.s;
    if matches!(cx.sys.modem(), Modem::Pin(_) | Modem::Puk(_)) {
        return bar.left(Button::new(s.sim_pin).on(true)).then_some(Nav::Go(Id::SimPin, 0));
    }
    let call = Button::new(s.call).icon(&icons::CALL);
    let call = bar.left(if main { call.on(true).width(90) } else { call });
    let sms = bar.left(s.sms);
    match number {
        "" => None,
        n if call => Some(dial(cx, n)),
        n if sms => Some(write_text(cx, n)),
        _ => None,
    }
}

impl Phone {
    fn keypad(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.set_mode(Mode::Number);
        if let Some(Key::Char(c)) = ui.press().map(|p| p.key)
            && (c.is_ascii_digit() || "+*# ".contains(c))
        {
            ui.take();
            self.number.push(c);
        }
        if self.number.is_empty() {
            let state = cx.sys.modem().place().map_or("", |i| s.modem_says[i]);
            ui.c.label_centre(120, 66, 232, state, &UI_BOLD, Ink::Black);
            ui.c.label_centre(120, 90, 232, s.no_emergency, &SMALL, Ink::Black);
        } else {
            ui.c.text_centre(120, 62, &self.number, &NUM26, Ink::Black);
            ui.c.label_centre(120, 92, 232, &cx.sys.whose(&self.number), &UI_BOLD, Ink::Black);
        }
        for (i, k) in ["1", "2", "3", "4", "5", "6", "7", "8", "9", "*", "0", "#"].iter().enumerate() {
            if pad_key(ui, pad_place(i, 108), &Face::Digit(k)) {
                self.number.push_str(k);
            }
        }
        let mut bar = ui.bar();
        let nav = reach(&mut bar, cx, &self.number, true);
        let erase = bar.right(Button::only(&icons::ERASE, cx.s.erase));
        if (erase || (!self.number.is_empty() && ui.press().is_some_and(|p| p.key == Key::Backspace)))
            && !self.number.is_empty()
        {
            let end = self.number.len();
            self.number.splice(end - 1..end, "");
        }
        if ui.key(Key::Enter) && !self.number.is_empty() {
            return dial(cx, &self.number);
        }
        nav.unwrap_or(Nav::Stay)
    }

    fn recent(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, area: Rect) -> Nav {
        let (s, today) = (cx.s, cx.sys.now().moment().day);
        let open = ui.autofocus().list(area, 34, cx.sys.past_calls(), &mut self.list, |c, r, i, on| {
            let Some(p) = cx.sys.past_call(i) else { return };
            let kind = s.call_kinds.get(p.kind as usize).copied().unwrap_or("");
            let missed = p.kind == CallKind::Missed;
            let sub: Str<32> = if missed { kind.into() } else { text!("{kind} · {}", s.duration(p.minutes.into())) };
            let when = cx.when(today, p.at);
            let who = if p.who.is_empty() { s.no_number } else { &p.who };
            let row = Row::new(who).second(&sub).corner(&when).icon(&icons::CALL);
            draw_row(c, r, &if missed { row.bold() } else { row }, on);
        });
        if cx.sys.past_calls() == 0 {
            ui.empty(&icons::APP_PHONE, s.no_calls, "", None);
        }
        let number = cx.sys.past_call(self.list.sel()).map_or(Str::new(), |p| p.number);
        let nav = reach(&mut ui.bar(), cx, &number, false);
        if matches!(open, Some(ListEvent::Open(_))) && !number.is_empty() {
            return dial(cx, &number);
        }
        nav.unwrap_or(Nav::Stay)
    }
}

impl Screen for Phone {
    /// Argument: the tab.
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.tab = arg as usize;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        if !BUILT {
            return Nav::Stay;
        }
        ui.title(cx.s.phone);
        let area = Rect::new(0, CONTENT.y + 26, CONTENT.w, CONTENT.h - 26);
        let was = self.tab;
        ui.tabs(CONTENT.y, &cx.s.phone_tabs, &mut self.tab, area);
        match self.tab {
            0 => self.keypad(ui, cx),
            1 => {
                cx.sys.see_missed();
                self.recent(ui, cx, area)
            }
            _ => {
                self.tab = was;
                Nav::Go(Id::Contacts, 0)
            }
        }
    }
}

/// Whoever was typing or touching when somebody called has not seen it yet: what comes so soon does nothing.
const UNSEEN_MS: u64 = 1000;

/// The largest target ends the call. A locked device shows this page as well: then nothing on it leads to anything
/// else.
#[derive(Default)]
pub struct InCall {
    keypad: bool,
    locked: bool,
}

/// The initials, the name, the number, and how it goes.
fn draw_call(c: &mut Canvas<'_>, call: &Call, how: &str, font: &'static Font, s: &Strings) {
    let who = if call.who.is_empty() { s.no_number } else { &call.who };
    c.round_frame(Rect::new(84, 40, 72, 72), 8, 2, Ink::Black);
    // Not the first and the last digit of a number.
    if who.starts_with(|c: char| c.is_alphabetic()) && !call.who.is_empty() {
        c.text_centre(120, 62, &initials(who), &NUM26, Ink::Black);
    } else {
        c.image(112, 68, &icons::CALL, Ink::Black);
    }
    if HEAD.width(who) > 224 {
        c.text_fit(8, 126, 224, who, &HEAD, Ink::Black);
    } else {
        c.text_centre(120, 126, who, &HEAD, Ink::Black);
    }
    if *who != *call.number {
        c.label_centre(120, 148, 232, &call.number, &UI, Ink::Black);
    }
    c.text_centre(120, 172, how, font, Ink::Black);
}

impl InCall {
    fn rings(ui: &mut Ui<'_>, cx: &mut Cx<'_>, call: &Call) -> Nav {
        let s = cx.s;
        draw_call(&mut ui.c, call, s.calls_you, &HEAD, s);
        // Far apart, and neither has the focus: no key does it by chance.
        let decline = ui.button(Rect::new(8, 232, 108, 50), Button::new(s.decline).icon(&icons::CLOSE));
        let answer = ui.button(Rect::new(124, 232, 108, 50), Button::new(s.answer).icon(&icons::CALL).on(true));
        if ui.now < cx.opened + UNSEEN_MS {
            return Nav::Stay;
        }
        if answer {
            cx.sys.answer();
        } else if decline {
            cx.sys.hang_up();
            return Nav::Back;
        }
        Nav::Stay
    }
}

impl Screen for InCall {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        self.locked = !cx.sys.is_open(Lock::Device);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        if !BUILT {
            return Nav::Stay;
        }
        let s = cx.s;
        ui.title(s.call);
        let Some(call) = cx.sys.call() else {
            ui.empty(&icons::APP_PHONE, s.call_ended, "", None);
            return if ui.drawing() { Nav::Stay } else { Nav::Back };
        };
        if call.incoming && call.seconds.is_none() {
            return Self::rings(ui, cx, &call);
        }
        let time: Str<16> = match call.seconds {
            Some(t) => text!("{:02}:{:02}", t / 60, t % 60),
            None => s.ringing.into(),
        };
        if call.seconds.is_some() {
            ui.wake_at(ui.now + 1000);
        }
        if self.keypad {
            for (i, k) in "123456789*0#".chars().enumerate() {
                let label = &mut [0; 4];
                if pad_key(ui, pad_place(i, 30), &Face::Digit(k.encode_utf8(label))) {
                    cx.sys.tone(k);
                }
            }
        } else {
            draw_call(&mut ui.c, &call, &time, if call.seconds.is_some() { &NUM26 } else { &HEAD }, s);
        }
        let place = |i: i32| Rect::new(8 + i * 76, 206, 72, 34);
        if ui.button(place(0), Button::new(s.mute).on(call.muted)) {
            cx.sys.set_call(!call.muted, call.speaker);
        }
        if ui.button(place(1), Button::new(s.speaker).on(call.speaker)) {
            cx.sys.set_call(call.muted, !call.speaker);
        }
        if ui.button(place(2), Button::new(s.keypad).on(self.keypad)) {
            self.keypad = !self.keypad;
        }
        if ui.button(Rect::new(8, 248, 224, 34), Button::new(s.end_call).icon(&icons::CLOSE).on(true)) {
            cx.sys.hang_up();
            return Nav::Back;
        }
        if self.locked {
            return Nav::Stay;
        }
        let mut bar = ui.bar();
        if bar.left(s.note_word) {
            return Nav::Go(Id::NoteEdit, cx.sys.add_note());
        }
        if bar.left(s.home_word) {
            return Nav::Home;
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, _: Message) -> Nav {
        // The other side hung up.
        if cx.sys.call().is_none() { Nav::Back } else { Nav::Stay }
    }

    fn is_alone(&self) -> bool {
        self.locked
    }
}

/// Digits of a PIN and of a PUK.
const PIN: core::ops::RangeInclusive<usize> = 4..=8;
const PUK: usize = 8;

/// Each try counts, and is made only when the owner says so.
#[derive(Default)]
pub struct SimPin {
    puk: Str<8>,
    pin: Str<8>,
    edits: [Edit; 2],
}

impl Screen for SimPin {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        if !BUILT {
            return Nav::Stay;
        }
        let s = cx.s;
        let (blocked, tries) = match cx.sys.modem() {
            Modem::Pin(n) => (false, n),
            Modem::Puk(n) => (true, n),
            _ => return if ui.drawing() { Nav::Stay } else { Nav::Back },
        };
        let tries: Str<48> = match tries {
            Some(1) => s.tries_left[0].into(),
            Some(n) => text!("{n} {}", s.tries_left[1]),
            None => s.sim_tries.into(),
        };
        let y = if blocked { 118 } else { 150 };
        let head = s.modem_says[if blocked { 4 } else { 3 }];
        let d = Dialog { head, body: &tries, room: if blocked { 92 } else { 46 }, y: Some(y), ..Dialog::default() };
        let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
        let good = PIN.contains(&self.pin.len()) && digits(&self.pin);
        let good = good && (!blocked || self.puk.len() == PUK && digits(&self.puk));
        let unlock = Button::new(s.unlock_word).enter();
        let why = if blocked { s.sim_puk } else { s.sim_new_pin };
        let buttons = [Button::new(s.cancel), if good { unlock } else { unlock.disabled(why) }];
        let used = ui.dialog(&d, &buttons, |ui, r| {
            let [puk, pin] = &mut self.edits;
            let mut y = r.y - 2;
            let mut field = |ui: &mut Ui<'_>, name: &str, edit: &mut Edit, to: &mut Str<8>, first: bool| {
                ui.c.label(r.x + 12, y, r.w - 24, name, &SMALL_BOLD, Ink::Black);
                if first {
                    ui.autofocus();
                }
                ui.secret_number_field(Rect::new(r.x + 12, y + 14, r.w - 24, 26), edit, to, "");
                y += 46;
            };
            if blocked {
                field(ui, s.sim_puk, puk, &mut self.puk, true);
            }
            field(ui, if blocked { s.sim_new_pin } else { s.sim_pin }, pin, &mut self.pin, !blocked);
        });
        if used == Some(1) {
            cx.sys.open_sim(if blocked { &self.puk } else { "" }, &self.pin);
        }
        if used.is_none() && !ui.key(Key::Backspace) {
            return Nav::Stay;
        }
        self.puk.wipe();
        self.pin.wipe();
        Nav::Back
    }

    fn is_sheet(&self) -> bool {
        true
    }
}
