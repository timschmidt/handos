//! `61-clock`: world time, alarms, timer and stopwatch behind four tabs.

use super::Id;
use super::pick::one_time;
use crate::screen::{Cx, Message, Nav, Reply, Resume, Screen};
use crate::services::{Moment, Pref, Wake};
use crate::strings::{Strings, clock};
use hand_ui::font::{NUM26, NUM84, SMALL, SMALL_BOLD, UI, UI_BOLD};
use hand_ui::tokens::layout::{ROW, ROW_COMPACT};
use hand_ui::{
    BAR_TOP, Button, CONTENT, Gesture, Ink, Key, ListEvent, ListState, Rect, Str, Ui, draw_progress, draw_switch,
    icons, text,
};

const TOP: i32 = CONTENT.y + 26;

#[derive(Default)]
pub struct Clock {
    tab: usize,
    alarms: ListState,
    /// The alarm whose time is being chosen.
    editing: usize,
}

/// "Sat 26 Dec", "Mon to Fri", "Sun, Tue"
fn days(s: &Strings, w: &Wake) -> Str<40> {
    match w.days & 0x7F {
        0 if Moment { day: w.day, minute: w.minute }.is_known() => s.day(w.day).as_str().into(),
        // Made without a clock: the day comes with the time.
        0 => s.no_date.into(),
        0x7F => s.every_day.into(),
        0x1F => s.mon_to_fri.into(),
        days => {
            let mut out: Str<40> = Str::new();
            for d in (0..7).filter(|d| days >> d & 1 != 0) {
                out.push_str(if out.is_empty() { "" } else { ", " });
                out.push_str(s.weekday(d));
            }
            out
        }
    }
}

/// "3:27.4"
fn tenths(t: u32) -> Str<16> {
    text!("{}:{:02}.{}", t / 600, t / 10 % 60, t % 10)
}

fn minutes(seconds: u32) -> Str<8> {
    // The figures have room for 99 minutes.
    if seconds < 6000 { text!("{:02}:{:02}", seconds / 60, seconds % 60) } else { clock((seconds / 60) as u16) }
}

impl Clock {
    fn world(ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let (s, now) = (cx.s, cx.sys.now());
        let known = cx.sys.knows_time();
        let time = if known { cx.figures(now.minutes() as u16) } else { s.no_time.into() };
        ui.c.text_centre(120, 62, &time, &NUM84, Ink::Black);
        let from = s.from_clock.get(cx.sys.pref(Pref::TimeFrom) as usize).copied().unwrap_or("");
        let from: Str<64> = if known { text!("{} · {from}", s.long_date(&now)) } else { s.no_time_why.into() };
        ui.c.text_centre(120, 134, &from, &SMALL, Ink::Black);
        for i in 0..4 {
            let Some(city) = cx.sys.city(i) else { break };
            let y = 152 + i as i32 * ROW;
            ui.c.dots(8, y, 224, Ink::Black);
            ui.c.text_fit(8, y + 13, 80, &city.name, &UI, Ink::Black);
            let (sign, ahead) = (if city.ahead < 0 { "−" } else { "+" }, city.ahead.unsigned_abs());
            let ahead: Str<16> = match ahead % 60 {
                0 => text!("{sign}{} {}", ahead / 60, s.hours),
                m => text!("{sign}{}:{m:02} {}", ahead / 60, s.hours),
            };
            ui.c.text_centre(110, y + 14, &ahead, &SMALL, Ink::Black);
            let there = (now.minutes() + i32::from(city.ahead)).rem_euclid(1440);
            let there = if known { cx.clock(there as u16) } else { s.no_time.into() };
            ui.c.text_right(232, y + 8, &there, &NUM26, Ink::Black);
        }
        let mut bar = ui.bar();
        if bar.left(s.add) {
            cx.toast(s.not_yet);
        }
        let long = usize::from(cx.sys.pref(Pref::Hours24) != 0);
        if bar.pop(s.hour_forms[long]) {
            cx.sys.set_pref(Pref::Hours24, 1 - long as i32);
        }
    }

    fn wakes(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        const H: i32 = 44;
        let s = cx.s;
        let area = Rect::new(0, TOP, CONTENT.w, BAR_TOP - TOP);
        let count = (0..).take_while(|i| cx.sys.wake(*i).is_some()).count();
        // The switch is a target of its own, and Space works it.
        let (_, top) = self.alarms.save();
        let mut turn = match ui.gesture(Rect::new(192, TOP, 48, area.h)) {
            Some(Gesture::Tap(p)) => usize::try_from((p.y - TOP + top as i32) / H).ok(),
            _ => None,
        };
        if turn.is_some() {
            ui.take();
        } else if ui.key(Key::Char(' ')) {
            turn = Some(self.alarms.sel());
        }
        if let Some((i, w)) = turn.and_then(|i| Some((i, cx.sys.wake(i)?))) {
            cx.sys.set_wake(i, &Wake { on: !w.on, ..w });
        }
        let open = ui.autofocus().list(area, H, count, &mut self.alarms, |c, r, i, on| {
            let Some(w) = cx.sys.wake(i) else { return };
            let ink = if on { Ink::White } else { Ink::Black };
            c.fill(r, if on { Ink::Black } else { Ink::White });
            c.text(8, r.y + 12, &cx.clock(w.minute), &NUM26, ink);
            let name = if w.name.is_empty() { s.alarm_word } else { &w.name };
            c.text_fit(84, r.y + 11, 112, name, if w.on { &UI_BOLD } else { &UI }, ink);
            c.text_fit(84, r.y + 26, 112, &days(s, &w), &SMALL, ink);
            draw_switch(c, 204, r.y + 15, w.on, ink);
            if !on {
                c.dots(8, r.bottom() - 1, 224, Ink::Black);
            }
        });
        if ui.bar().left(s.add) {
            self.editing = count;
            return Nav::Go(Id::PickTime, one_time(420));
        }
        match open {
            Some(ListEvent::Open(i)) => {
                self.editing = i;
                Nav::Go(Id::PickTime, one_time(cx.sys.wake(i).map_or(0, |w| w.minute)))
            }
            _ => Nav::Stay,
        }
    }

    fn timer(ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let (s, t) = (cx.s, cx.sys.timer());
        if t.running {
            ui.wake_at(ui.now + 1000);
        }
        ui.c.text_centre(120, 70, &minutes(t.left), &NUM84, Ink::Black);
        let gone = t.all.saturating_sub(t.left);
        draw_progress(&mut ui.c, Rect::new(8, 146, 224, 8), gone as i32, t.all as i32);
        if t.all > 0 {
            let all: Str<32> = text!("{} {}", s.of, s.duration(t.all.div_ceil(60)));
            ui.c.text(8, 160, &all, &SMALL, Ink::Black);
        }
        if t.running && cx.sys.knows_time() {
            let end = (cx.sys.now().minutes() as u32 + t.left / 60) % 1440;
            let end: Str<24> = text!("{} {}", s.rings, cx.clock(end as u16));
            ui.c.text_right(232, 160, &end, &SMALL, Ink::Black);
        }
        for (i, n) in [1, 3, 5, 10, 20, 60].into_iter().enumerate() {
            let k = i as i32;
            let r = Rect::new(8 + k % 3 * 76, 188 + k / 3 * 42, 72, 34);
            if ui.button(r, Button::new(&text!("{n} {}", s.minutes) as &Str<12>)) {
                cx.sys.start_timer(n * 60);
            }
        }
        let mut bar = ui.bar();
        let (word, icon) = if t.running { (s.pause, &icons::PAUSE) } else { (s.go_on, &icons::PLAY) };
        if bar.left(Button::new(word).icon(icon)) && t.left > 0 {
            cx.sys.pause_timer(t.running);
        }
        if bar.left(s.reset) {
            cx.sys.start_timer(0);
        }
    }

    fn watch(ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let (s, w) = (cx.s, cx.sys.stopwatch());
        ui.c.text_centre(120, 70, &minutes(w.tenths / 10), &NUM84, Ink::Black);
        if w.running {
            ui.wake_at(ui.now + 1000 - u64::from(w.tenths % 10) * 100);
        } else {
            let line: Str<24> = text!("{} {}", w.tenths % 10, s.tenths);
            ui.c.text_centre(120, 142, &line, &SMALL, Ink::Black);
        }
        // The last laps, the newest on top.
        for (row, i) in (0..w.laps).rev().take(5).enumerate() {
            let (long, end) = cx.sys.lap(i);
            let y = 164 + row as i32 * ROW_COMPACT;
            ui.c.dots(8, y, 224, Ink::Black);
            ui.c.text(8, y + 9, &text!("{}", i + 1) as &Str<8>, &SMALL_BOLD, Ink::Black);
            ui.c.text_right(120, y + 8, &tenths(long), &UI, Ink::Black);
            ui.c.text_right(232, y + 9, &tenths(end), &SMALL, Ink::Black);
        }
        let mut bar = ui.bar();
        let word = match (w.running, w.tenths) {
            (true, _) => s.stop,
            (false, 0) => s.start,
            _ => s.go_on,
        };
        if bar.left(Button::new(word).enter()) {
            cx.sys.run_stopwatch(!w.running);
        }
        if bar.left(if w.running { s.lap } else { s.reset }) {
            if w.running {
                cx.sys.add_lap();
            } else {
                cx.sys.reset_stopwatch();
            }
        }
    }
}

impl Screen for Clock {
    /// Argument: the tab.
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.tab = arg as usize;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        ui.title(cx.s.clock);
        if self.tab != 1 {
            ui.autofocus();
        }
        ui.tabs(CONTENT.y, &cx.s.clock_tabs, &mut self.tab, CONTENT);
        match self.tab {
            0 => Self::world(ui, cx),
            1 => return self.wakes(ui, cx),
            2 => Self::timer(ui, cx),
            _ => Self::watch(ui, cx),
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if let Message::Reply(Reply::Time { from, .. }) = m {
            let now = cx.sys.now().moment();
            let old = cx.sys.wake(self.editing).unwrap_or_default();
            // One that rings once rings the next time it is that late.
            let day = if cx.sys.knows_time() { now.day + i32::from(from <= now.minute) } else { 0 };
            let days = old.days;
            cx.sys.set_wake(self.editing, &Wake { minute: from, day, days, on: true, ..old });
            self.alarms.select(self.editing);
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        super::parts::save_list(&self.alarms, self.tab as u32, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.alarms, self.tab) = (super::parts::restore_list(r), r.0[2] as usize);
    }
}
