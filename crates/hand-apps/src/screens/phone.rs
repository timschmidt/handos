//! `33-phone`, `33b-recent` and `34-call`. Only on devices with a modem.

use super::Id;
use super::contacts::initials;
use super::parts::{Face, pad_key, pad_place};
use crate::screen::{Cx, Message, Nav, Screen};
use crate::services::CallKind;
use hand_ui::font::{HEAD, NUM26, UI, UI_BOLD};
use hand_ui::{
    Button, CONTENT, Ink, Key, ListEvent, ListState, Mode, Rect, Row, Str, TextBuf, Ui, draw_row, icons, text,
};

#[derive(Default)]
pub struct Phone {
    tab: usize,
    number: Str<24>,
    list: ListState,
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
        ui.c.text_centre(120, 62, &self.number, &NUM26, Ink::Black);
        ui.c.text_centre(120, 92, &cx.sys.whose(&self.number), &UI_BOLD, Ink::Black);
        for (i, k) in ["1", "2", "3", "4", "5", "6", "7", "8", "9", "*", "0", "#"].iter().enumerate() {
            if pad_key(ui, pad_place(i, 108), &Face::Digit(k)) {
                self.number.push_str(k);
            }
        }
        let mut bar = ui.bar();
        let call = bar.left(Button::new(s.call).icon(&icons::CALL).on(true).width(90));
        if cx.planned() {
            _ = bar.left(s.sms);
        }
        let erase = bar.right(Button::only(&icons::ERASE, cx.s.erase));
        if (erase || (!self.number.is_empty() && ui.press().is_some_and(|p| p.key == Key::Backspace)))
            && !self.number.is_empty()
        {
            let end = self.number.len();
            self.number.splice(end - 1..end, "");
        }
        if (call || ui.key(Key::Enter)) && !self.number.is_empty() {
            cx.sys.dial(&self.number);
            return Nav::Go(Id::InCall, 0);
        }
        Nav::Stay
    }

    fn recent(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, area: Rect) -> Nav {
        let (s, today) = (cx.s, cx.sys.now().moment().day);
        let open = ui.autofocus().list(area, 34, cx.sys.past_calls(), &mut self.list, |c, r, i, on| {
            let Some(p) = cx.sys.past_call(i) else { return };
            let kind = s.call_kinds.get(p.kind as usize).copied().unwrap_or("");
            let missed = p.kind == CallKind::Missed;
            let sub: Str<32> = if missed { kind.into() } else { text!("{kind} · {}", s.duration(p.minutes.into())) };
            let when = cx.when(today, p.at);
            let row = Row::new(&p.who).second(&sub).corner(&when).icon(&icons::CALL);
            draw_row(c, r, &if missed { row.bold() } else { row }, on);
        });
        let mut bar = ui.bar();
        let call = bar.left(Button::new(s.call).icon(&icons::CALL)) || matches!(open, Some(ListEvent::Open(_)));
        if cx.planned() {
            _ = bar.left(s.sms);
        }
        match cx.sys.past_call(self.list.sel()) {
            Some(p) if call => {
                cx.sys.dial(&p.number);
                Nav::Go(Id::InCall, 0)
            }
            _ => Nav::Stay,
        }
    }
}

impl Screen for Phone {
    /// Argument: the tab.
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.tab = arg as usize;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        ui.title(cx.s.phone);
        let area = Rect::new(0, CONTENT.y + 26, CONTENT.w, CONTENT.h - 26);
        let was = self.tab;
        ui.tabs(CONTENT.y, &cx.s.phone_tabs, &mut self.tab, area);
        match self.tab {
            0 => self.keypad(ui, cx),
            1 => self.recent(ui, cx, area),
            _ => {
                self.tab = was;
                Nav::Go(Id::Contacts, 0)
            }
        }
    }
}

/// The largest target ends the call.
#[derive(Default)]
pub struct InCall {
    keypad: bool,
}

impl Screen for InCall {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.call);
        let Some(call) = cx.sys.call() else {
            ui.empty(&icons::APP_PHONE, s.call_ended, "", None);
            return if ui.drawing() { Nav::Stay } else { Nav::Back };
        };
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
            ui.c.round_frame(Rect::new(84, 40, 72, 72), 8, 2, Ink::Black);
            ui.c.text_centre(120, 62, &initials(&call.who), &NUM26, Ink::Black);
            ui.c.text_centre(120, 126, &call.who, &HEAD, Ink::Black);
            ui.c.text_centre(120, 148, &call.number, &UI, Ink::Black);
            let font = if call.seconds.is_some() { &NUM26 } else { &HEAD };
            ui.c.text_centre(120, 172, &time, font, Ink::Black);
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
}
