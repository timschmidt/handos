//! `10b-bluetooth`: keyboards over Bluetooth, and pairing with one.

use super::Id;
use super::computers::Late;
use super::parts::choose;
use super::radios::set_radio;
use crate::screen::{Cx, Message, Nav, Notice, Question, Screen};
use crate::services::{Flag, Keyboard, KeyboardStep as Step, Pref, Radio, Search};
use hand_ui::font::{NUM56, SMALL};
use hand_ui::tokens::layout::ROW;
use hand_ui::{
    Button, CONTENT, Dialog, Ink, Key, ListEvent, ListState, Menu, Rect, Row, Str, Ui, draw_row, icons, signal_bars,
    text,
};

/// Three lines of [`SMALL`] above the command bar, and a rule.
const NOTE: i32 = 46;

#[derive(Default)]
pub struct Bluetooth {
    list: ListState,
    /// The one that the question is about.
    asked: u64,
}

impl Bluetooth {
    fn paired(&self, cx: &Cx<'_>) -> Option<Keyboard> {
        let on = cx.sys.radio(Radio::Bluetooth).on == Some(true);
        cx.sys.keyboard(self.list.sel()).filter(|k| on && k.paired)
    }
}

impl Screen for Bluetooth {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.bluetooth);
        let mut area = CONTENT;
        let st = cx.sys.radio(Radio::Bluetooth);
        let on = st.on == Some(true);
        let row = Row::new(s.bluetooth).bold().last();
        let row = if on || st.on.is_none() { row.second(&st.detail) } else { row };
        let row = if st.on.is_some() { row.toggle(on) } else { row };
        if ui.row(area.take_top(ROW), &row).clicked && st.on.is_some() {
            set_radio(cx, Radio::Bluetooth, !on);
        }
        ui.c.fill(Rect::new(0, area.y - 1, area.w, 2), Ink::Black);
        area.take_top(1);
        let search = cx.sys.keyboard_search();
        let count = if on { cx.sys.keyboards() } else { 0 };
        if count == 0 && st.on.is_some() {
            let (head, why) = match (on, search) {
                (false, _) if cx.sys.flag(Flag::Aeroplane) => (s.bluetooth_off, s.wifi_off_plane),
                (false, _) => (s.bluetooth_off, s.bluetooth_off_why),
                (_, Search::Looks) => (s.looking_for_keyboards, s.looking_why),
                (_, Search::Done) => (s.no_keyboards, s.no_keyboards_why),
                _ => (s.no_paired, s.no_paired_why),
            };
            ui.empty(&icons::APP_SATELLITE, head, why, None);
        }
        if on {
            area.h -= NOTE;
            ui.c.hline(0, area.bottom(), area.w);
            ui.c.prose((8, area.bottom() + 5), 224, 13, s.bluetooth_note, &SMALL, Ink::Black, hand_ui::BAR_TOP - 3);
        }
        let opened = ui.autofocus().list(area, ROW, count, &mut self.list, |c, r, i, sel| {
            let Some(k) = cx.sys.keyboard(i) else { return };
            let mut row = Row::new(&k.name).second(&k.state);
            if k.connected {
                row = row.bold();
            }
            draw_row(c, r, &row, sel);
            if !k.paired {
                c.image(220, r.y + 10, signal_bars(k.bars), if sel { Ink::White } else { Ink::Black });
            }
        });
        let mut bar = ui.bar();
        if on && matches!(search, Search::Never | Search::Done) && bar.left(s.look_for_keyboards) {
            cx.sys.look_for_keyboards();
        }
        let layout = usize::try_from(cx.sys.pref(Pref::KeyLayout)).unwrap_or(0);
        if on && bar.pop(s.key_layouts.get(layout).copied().unwrap_or("")) {
            choose(cx, 0, s.key_layouts, Some(layout));
        }
        if let Some(ListEvent::Open(i)) = opened
            && let Some(k) = cx.sys.keyboard(i)
            && (!k.paired || k.again)
        {
            cx.sys.pair_keyboard(k.id);
            return Nav::Go(Id::KeyboardPair, 0);
        }
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        if self.paired(cx).is_some() {
            m.item(cx.s.forget_keyboard, 'T', 0);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(0) => {
                if let Some(k) = self.paired(cx) {
                    self.asked = k.id;
                    let ([a, b], head) = (cx.s.forget_keyboard_ask, cx.s.forget_keyboard);
                    let body = text!("{a}{}{b}", k.name);
                    cx.ask(Question { id: 0, head, body, icon: Some(&icons::ALERT), yes: cx.s.forget });
                }
            }
            Message::Confirmed(_) => cx.sys.forget_keyboard(self.asked),
            Message::Chosen(i) => cx.sys.set_pref(Pref::KeyLayout, i.into()),
            _ => {}
        }
        Nav::Stay
    }
}

/// From the first call to the number, and what came of it.
#[derive(Default)]
pub struct KeyboardPair {
    /// No key and no tap that was meant for what was there before answers the
    /// question.
    late: Late,
    step: Option<core::mem::Discriminant<Step>>,
}

impl Screen for KeyboardPair {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let Some((name, step)) = cx.sys.keyboard_step() else { return Nav::Back };
        let kind = Some(core::mem::discriminant(&step));
        if kind != core::mem::replace(&mut self.step, kind) {
            // It would stay in its place: on "Pair", where "Cancel" was.
            ui.refocus();
            self.late = Late::new(cx.now);
        }
        let of = |[a, b]: [&str; 2]| -> Str<224> { text!("{a}{name}{b}") };
        let mut d = Dialog { head: s.pair_keyboard, ..Dialog::default() };
        let cancel = [Button::new(s.cancel).enter()];
        let used = match step {
            Step::Calls | Step::Done => ui.dialog(&Dialog { body: &of(s.calls_keyboard), ..d }, &cancel, |_, _| {}),
            Step::Passkey(n) => {
                // Enter belongs to the other keyboard now, and a slip here must not end it.
                let buttons = [Button::new(s.cancel)];
                d.room = 62;
                ui.dialog(&Dialog { body: &of(s.type_there), ..d }, &buttons, |ui, r| {
                    let digits: Str<8> = text!("{n:06}");
                    let (a, b) = digits.split_at(3);
                    let (mid, y) = (r.x + r.w / 2, r.y + 10);
                    // For the eyes only, as with a computer.
                    ui.c.quiet_text(mid - 6 - NUM56.width(a), y, a, &NUM56, Ink::Black);
                    ui.c.quiet_text(mid + 6, y, b, &NUM56, Ink::Black);
                    ui.c.tell_hidden(Rect::new(r.x + 8, y, r.w - 16, 40), &digits, true);
                })
            }
            Step::Unchecked => {
                self.late.hold_back(ui);
                let d = Dialog { head: s.not_checked, body: &of(s.not_checked_ask), icon: Some(&icons::ALERT), ..d };
                ui.dialog(&d, &[cancel[0], Button::new(s.pair_it)], |_, _| {})
            }
            Step::Failed(why) => {
                let d = Dialog { body: s.keyboard_troubles[why as usize][1], icon: Some(&icons::ALERT), ..d };
                ui.dialog(&d, &[Button::new(s.close).enter()], |_, _| {})
            }
        };
        match used {
            Some(1) => cx.sys.trust_keyboard(),
            None if !ui.key(Key::Backspace) => {}
            _ => {
                cx.sys.end_keyboard_step();
                return Nav::Back;
            }
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if m != Message::Notice(Notice::Changed) {
            return Nav::Stay;
        }
        match cx.sys.keyboard_step() {
            Some((name, Step::Done)) => {
                cx.sys.end_keyboard_step();
                let [a, b] = cx.s.now_connected;
                cx.toast(&text!("{a}{name}{b}") as &Str<96>);
                Nav::Back
            }
            Some(_) => Nav::Stay,
            None => Nav::Back,
        }
    }

    fn is_sheet(&self) -> bool {
        true
    }
}
