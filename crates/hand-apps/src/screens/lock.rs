//! `03-lock` and, with a picture of the owner's, `03b-lock-picture`: the image
//! that stays while the device sleeps.

use super::Id;
use super::phone;
use super::pin::what;
use crate::screen::{Cx, Nav, Screen};
use crate::services::{self, Call, Event, LOCK_PICTURE, unread};
use hand_ui::font::{NUM56, NUM84, SMALL, SMALL_BOLD, UI_BOLD};
use hand_ui::{Canvas, Ink, Key, Rect, Status, Str, Ui, draw_status, icons, text};

#[derive(Default)]
pub struct Lock;

fn charge(b: &services::Battery) -> Str<8> {
    if b.is_known() { text!("{} %", b.percent) } else { "–".into() }
}

/// The time and the date, or that nobody knows them.
fn clock(cx: &Cx<'_>) -> (Str<8>, Str<40>) {
    let now = cx.sys.now();
    match cx.sys.knows_time() {
        true => (cx.figures(now.minutes() as u16), cx.s.long_date(&now)),
        false => (cx.s.no_time.into(), cx.s.no_time_why.into()),
    }
}

/// "3 new messages"
fn news(cx: &Cx<'_>, n: u32) -> Str<32> {
    text!("{n} {}", if n == 1 { cx.s.new_message } else { cx.s.new_messages })
}

/// The next event of today: what it is, and where and how soon.
fn event(cx: &Cx<'_>, e: &Event) -> (Str<64>, Str<64>) {
    let wait = cx.s.duration((i32::from(e.from) - cx.sys.now().minutes()) as u32);
    let sep = if e.place.is_empty() { "" } else { " · " };
    (text!("{}  {}", cx.clock(e.from), e.title), text!("{}{sep}{} {wait}", e.place, cx.s.within))
}

fn shows_names(cx: &Cx<'_>) -> bool {
    cx.sys.pref(services::Pref::LockNews) != 0
}

fn all(c: &mut Canvas<'_>, cx: &Cx<'_>, next: Option<&Event>, call: Option<&Call>) {
    let s = cx.s;
    let (time, date) = clock(cx);
    c.text_centre(120, 34, &time, &NUM84, Ink::Black);
    c.label_centre(120, 112, 232, &date, &UI_BOLD, Ink::Black);
    c.fill(Rect::new(16, 138, 208, 2), Ink::Black);
    if let Some(call) = call {
        c.image(16, 152, &icons::APP_PHONE, Ink::Black);
        c.label(58, 154, 166, s.call, &UI_BOLD, Ink::Black);
        c.label(58, 172, 166, &call.who, &SMALL, Ink::Black);
    } else if let Some(e) = next {
        c.image(16, 152, &icons::APP_CALENDAR, Ink::Black);
        let (head, sub) = event(cx, e);
        c.label(58, 154, 166, &head, &UI_BOLD, Ink::Black);
        c.label(58, 172, 166, &sub, &SMALL, Ink::Black);
    }
    let n = unread(cx.sys);
    if n > 0 {
        c.image(16, 196, &icons::APP_MESSAGES, Ink::Black);
        c.label(58, 198, 166, &news(cx, n), &UI_BOLD, Ink::Black);
        if shows_names(cx) {
            c.label(58, 216, 166, &cx.sys.unread_from(), &SMALL, Ink::Black);
        }
    }
    c.dots(16, 244, 208, Ink::Black);
}

/// The same in less room. The owner's picture stands above it.
fn below_picture(c: &mut Canvas<'_>, cx: &Cx<'_>, next: Option<&Event>, call: Option<&Call>) {
    c.fill(Rect::new(0, 22 + LOCK_PICTURE.1, 240, 2), Ink::Black);
    let (time, date) = clock(cx);
    let w = NUM56.width(&time);
    c.text(16, 190, &time, &NUM56, Ink::Black);
    // The day of the week above the date.
    let (day, rest) = date.split_once(' ').unwrap_or((&date, ""));
    let day = day.trim_end_matches(',');
    let face = if UI_BOLD.width(day) > 204 - w { &SMALL_BOLD } else { &UI_BOLD };
    c.label(28 + w, 197, 204 - w, day, face, Ink::Black);
    c.label(28 + w, 213, 204 - w, rest, &SMALL, Ink::Black);
    let mut y = 238;
    if let Some(call) = call {
        c.label(16, y, 208, &text!("{} · {}", cx.s.call, call.who) as &Str<64>, &UI_BOLD, Ink::Black);
        y += 16;
    } else if let Some(e) = next {
        c.label(16, y, 208, &event(cx, e).0, &UI_BOLD, Ink::Black);
        y += 16;
    }
    let n = unread(cx.sys);
    if n > 0 {
        let (head, mut who) = (news(cx, n), Str::new());
        if shows_names(cx) {
            who = cx.sys.unread_from();
        }
        // Large only as far as the names have room behind it.
        let end = c.label(16, y, 208 - SMALL.width(&who), &head, &UI_BOLD, Ink::Black);
        c.label(end + 8, y + 1, 224 - end, &who, &SMALL, Ink::Black);
    }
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
        let pictured = cx.sys.has_lock_picture();
        if pictured && ui.drawing() {
            for y in 0..LOCK_PICTURE.1 {
                for (w, bits) in cx.sys.lock_picture_row(y).into_iter().enumerate() {
                    ui.c.bits(w as i32 * 32, 22 + y, bits, u32::MAX);
                }
            }
        }
        let c = &mut ui.c;
        let known = cx.sys.knows_time();
        let next = (0..).map_while(|i| cx.sys.event(today, i)).find(|e| i32::from(e.from) > now.minutes());
        let next = next.filter(|_| known);
        let call = phone::call(cx.sys);
        // The line of the alarm, and below it how to get in.
        let low = if pictured {
            below_picture(c, cx, next.as_ref(), call.as_ref());
            274
        } else {
            all(c, cx, next.as_ref(), call.as_ref());
            254
        };
        let missed = if phone::is_there(cx.sys) { cx.sys.missed_calls() } else { 0 };
        if missed > 0 {
            c.image(120, low, &icons::CALL, Ink::Black);
            let text: Str<24> = if missed == 1 { s.missed_call.into() } else { text!("{missed} {}", s.missed_calls) };
            c.label(136, low + 2, 88, &text, &SMALL, Ink::Black);
        }
        if let Some(a) = cx.sys.alarm().filter(|_| known) {
            c.image(16, low, &icons::STATUS_ALARM, Ink::Black);
            let at: Str<16> = text!("{} {}", s.weekday(a.at.weekday), cx.clock(a.at.minutes() as u16));
            c.label(34, low + 2, 198, &at, &SMALL, Ink::Black);
        }
        // The status, with the charge as a number instead of the clock and
        // only what still works in standby.
        let mut st = Status { clock: charge(&cx.sys.battery()), sign: None, ..*ui.status };
        st.icons.iter_mut().for_each(|i| *i = i.take_if(|i| core::ptr::eq(*i, &icons::STATUS_MESH)));
        draw_status(c, 224, low + 1, &st, Ink::Black);
        if !pictured {
            c.image(112, 276, &icons::LOCK, Ink::Black);
        }
        c.label_centre(120, 300, 232, s.unlock, &SMALL, Ink::Black);

        // One that goes on, back to the page where it can be ended.
        let place = if pictured { Rect::new(0, 184, 240, 70) } else { Rect::new(0, 144, 240, 44) };
        if call.is_some() && ui.touched(place).clicked {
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
