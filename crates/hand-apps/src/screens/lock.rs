//! `03-lock`: the image that stays while the device sleeps.

use super::Id;
use super::phone;
use super::pin::what;
use crate::screen::{Cx, Nav, Screen};
use crate::services::{self, unread};
use hand_ui::font::{NUM84, SMALL, UI_BOLD};
use hand_ui::{Ink, Key, Rect, Status, Str, Ui, draw_status, icons, text};

#[derive(Default)]
pub struct Lock;

fn charge(b: &services::Battery) -> Str<8> {
    if b.is_known() { text!("{} %", b.percent) } else { "–".into() }
}

impl Screen for Lock {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        for l in [services::Lock::Device, services::Lock::Vault, services::Lock::Notes] {
            cx.sys.close(l);
        }
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, now) = (cx.s, cx.sys.now());
        let today = now.moment().day;
        ui.system_line(false);
        let c = &mut ui.c;
        let known = cx.sys.knows_time();
        let time = if known { cx.figures(now.minutes() as u16) } else { s.no_time.into() };
        c.text_centre(120, 34, &time, &NUM84, Ink::Black);
        let date = if known { s.long_date(&now) } else { s.no_time_why.into() };
        c.text_centre(120, 112, &date, &UI_BOLD, Ink::Black);
        c.fill(Rect::new(16, 138, 208, 2), Ink::Black);

        let next = (0..).map_while(|i| cx.sys.event(today, i)).find(|e| i32::from(e.from) > now.minutes());
        let call = phone::call(cx.sys);
        if let Some(call) = &call {
            c.image(16, 152, &icons::APP_PHONE, Ink::Black);
            c.text_fit(58, 154, 166, s.call, &UI_BOLD, Ink::Black);
            c.text_fit(58, 172, 166, &call.who, &SMALL, Ink::Black);
        } else if let Some(e) = next.filter(|_| known) {
            let wait = s.duration((i32::from(e.from) - now.minutes()) as u32);
            c.image(16, 152, &icons::APP_CALENDAR, Ink::Black);
            let head: Str<64> = text!("{}  {}", cx.clock(e.from), e.title);
            c.text_fit(58, 154, 166, &head, &UI_BOLD, Ink::Black);
            let sep = if e.place.is_empty() { "" } else { " · " };
            let sub: Str<64> = text!("{}{sep}{} {wait}", e.place, s.within);
            c.text_fit(58, 172, 166, &sub, &SMALL, Ink::Black);
        }
        let n = unread(cx.sys);
        if n > 0 {
            c.image(16, 196, &icons::APP_MESSAGES, Ink::Black);
            let word = if n == 1 { s.new_message } else { s.new_messages };
            c.text_fit(58, 198, 166, &text!("{n} {word}") as &Str<32>, &UI_BOLD, Ink::Black);
            if cx.sys.pref(services::Pref::LockNews) != 0 {
                c.text_fit(58, 216, 166, &cx.sys.unread_from(), &SMALL, Ink::Black);
            }
        }
        c.dots(16, 244, 208, Ink::Black);
        let missed = if phone::is_there(cx.sys) { cx.sys.missed_calls() } else { 0 };
        if missed > 0 {
            c.image(120, 254, &icons::CALL, Ink::Black);
            let text: Str<24> = if missed == 1 { s.missed_call.into() } else { text!("{missed} {}", s.missed_calls) };
            c.text_fit(136, 256, 88, &text, &SMALL, Ink::Black);
        }
        if let Some(a) = cx.sys.alarm().filter(|_| known) {
            c.image(16, 254, &icons::STATUS_ALARM, Ink::Black);
            let at: Str<16> = text!("{} {}", s.weekday(a.at.weekday), cx.clock(a.at.minutes() as u16));
            c.text(34, 256, &at, &SMALL, Ink::Black);
        }
        // The status, with the charge as a number instead of the clock and
        // only what still works in standby.
        let mut st = Status { clock: charge(&cx.sys.battery()), sign: None, ..*ui.status };
        st.icons.iter_mut().for_each(|i| *i = i.take_if(|i| core::ptr::eq(*i, &icons::STATUS_MESH)));
        draw_status(c, 224, 255, &st, Ink::Black);
        c.image(112, 276, &icons::LOCK, Ink::Black);
        c.text_centre(120, 300, s.unlock, &SMALL, Ink::Black);

        // One that goes on, back to the page where it can be ended.
        if call.is_some() && ui.touched(Rect::new(0, 144, 240, 44)).clicked {
            return Nav::Go(Id::InCall, 0);
        }
        match ui.key(Key::Char(' ')) || ui.key(Key::Lock) {
            true if cx.sys.is_open(services::Lock::Device) => Nav::Back,
            // The PIN takes the place of this screen: behind it lies the app.
            true => Nav::Replace(Id::Pin, what::DEVICE),
            false => Nav::Stay,
        }
    }

    fn is_alone(&self) -> bool {
        true
    }
}
