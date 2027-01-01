//! `61-clock`: world time, alarms, timer and stopwatch behind four tabs, and
//! `61e-alarm-edit`, the page of one alarm.

use super::Id;
use super::parts::{choose, pop_row, restore_list, save_list};
use super::pick::{a_length, one_time, week_letters};
use super::zone::CITY;
use crate::screen::{Cx, Gone, Message, Nav, Reply, Resume, Screen};
use crate::services::{Day, Info, Moment, Pref, Wake, Wakes};
use crate::strings::{Strings, clock};
use hand_ui::font::{NUM26, NUM84, SMALL, SMALL_BOLD, UI, UI_BOLD};
use hand_ui::tokens::layout::{ROW, ROW_COMPACT};
use hand_ui::{
    BAR_TOP, Button, CONTENT, Edit, Gesture, Ink, Key, ListEvent, ListState, Menu, Rect, Row, Str, Ui, draw_progress,
    draw_switch, icons, text,
};

const TOP: i32 = CONTENT.y + 26;

#[derive(Default)]
pub struct Clock {
    tab: usize,
    cities: ListState,
    alarms: ListState,
    laps: ListState,
}

// The commands of the menus.
const NEW_WAKE: u16 = 0;
const DROP_WAKE: u16 = 1;
const ADD_CITY: u16 = 2;
const CITY_UP: u16 = 3;
const CITY_DOWN: u16 = 4;
const DROP_CITY: u16 = 5;
const OTHER: u16 = 6;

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

fn count(cx: &Cx<'_>) -> usize {
    (0..).take_while(|i| cx.sys.wake(*i).is_some()).count()
}

/// Asks for the time of a new alarm; without an answer there is none.
fn new_wake(cx: &mut Cx<'_>) -> Nav {
    if count(cx) >= Wakes::MOST {
        cx.toast(cx.s.too_many_alarms);
        return Nav::Stay;
    }
    Nav::Go(Id::PickTime, one_time(420))
}

/// Makes the alarm and gives its id.
fn add_wake(cx: &mut Cx<'_>, minute: u16) -> Option<u32> {
    let mut w = Wake { on: true, ..Wake::default() };
    set_minute(cx, &mut w, minute);
    let id = cx.sys.add_wake(&w);
    if id.is_some() {
        cx.alarm_is_set();
    }
    id
}

fn start_timer(cx: &mut Cx<'_>, seconds: u32) {
    cx.sys.start_timer(seconds);
    if seconds > 0 {
        cx.alarm_is_set();
    }
}

fn drop_wake(cx: &mut Cx<'_>, i: usize) {
    if cx.sys.wake(i).is_some() {
        cx.sys.trash_wake(i);
        cx.toast_undo(cx.s.alarm_deleted, Gone::Wake);
    }
}

/// The day on which one without weekdays rings next.
fn next_day(cx: &Cx<'_>, minute: u16) -> Day {
    let once = Wake { minute, ..Wake::default() };
    if cx.sys.knows_time() { once.next(cx.sys.now().moment()).day } else { 0 }
}

/// A day that somebody has chosen stays; one that was only the next, or is
/// over, becomes the next again.
fn set_minute(cx: &Cx<'_>, w: &mut Wake, minute: u16) {
    // "24" is a time that can be typed.
    let minute = minute % 1440;
    if w.day <= next_day(cx, w.minute) {
        w.day = next_day(cx, minute);
    }
    w.minute = minute;
}

/// "Again at 10:50" after a snooze.
fn again(cx: &Cx<'_>, w: &Wake) -> Option<Str<40>> {
    w.again.map(|m| text!("{} {}", cx.s.again_at, cx.clock(m)))
}

impl Clock {
    fn world(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, now) = (cx.s, cx.sys.now());
        let known = cx.sys.knows_time();
        let time = if known { cx.figures(now.minutes() as u16) } else { s.no_time.into() };
        ui.c.text_centre(120, 62, &time, &NUM84, Ink::Black);
        let from = cx.sys.info(Info::ClockFrom);
        let from: Str<64> = if known { text!("{} · {from}", s.long_date(&now)) } else { s.no_time_why.into() };
        ui.c.label_centre(120, 134, 232, &from, &SMALL, Ink::Black);
        let count = (0..).take_while(|i| cx.sys.city(*i).is_some()).count();
        let area = Rect::new(0, 152, CONTENT.w, 4 * ROW);
        let event = ui.list(area, ROW, count, &mut self.cities, |c, r, i, on| {
            let Some(city) = cx.sys.city(i) else { return };
            let ink = if on { Ink::White } else { Ink::Black };
            c.fill(r, if on { Ink::Black } else { Ink::White });
            if !on {
                c.dots(8, r.y, 224, Ink::Black);
            }
            let mid = r.y + (r.h - ROW) / 2;
            c.label(8, mid + 13, 80, &city.name, &UI, ink);
            let (sign, ahead) = (if city.ahead < 0 { "−" } else { "+" }, city.ahead.unsigned_abs());
            let ahead: Str<16> = match ahead % 60 {
                0 => text!("{sign}{} {}", ahead / 60, s.hours),
                m => text!("{sign}{}:{m:02} {}", ahead / 60, s.hours),
            };
            let there = now.minutes() + i32::from(city.ahead);
            let day = match there.div_euclid(1440) {
                _ if !known => "",
                0 => "",
                1.. => s.next_day,
                _ => s.yesterday,
            };
            c.label_centre(110, mid + if day.is_empty() { 14 } else { 7 }, 56, &ahead, &SMALL, ink);
            c.label_centre(110, mid + 20, 56, day, &SMALL, ink);
            let there = if known { cx.clock(there.rem_euclid(1440) as u16) } else { s.no_time.into() };
            c.text_right(232, mid + 8, &there, &NUM26, ink);
        });
        if count == 0 {
            ui.c.dots(8, 152, 224, Ink::Black);
            ui.c.label(8, 165, 224, s.no_cities, &UI, Ink::Black);
        }
        if event.is_some() {
            // Of a city there is nothing to open but what can be done to it.
            ui.request(hand_ui::Request::Menu);
        }
        let mut bar = ui.bar();
        if bar.left(s.add) {
            return Nav::Go(Id::Zone, CITY);
        }
        let long = usize::from(cx.sys.pref(Pref::Hours24) != 0);
        if bar.pop(s.hour_forms[long]) {
            cx.sys.set_pref(Pref::Hours24, 1 - long as i32);
        }
        Nav::Stay
    }

    fn wakes(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        const H: i32 = 44;
        let s = cx.s;
        let area = Rect::new(0, TOP, CONTENT.w, BAR_TOP - TOP);
        let count = count(cx);
        // The switch is a target of its own, and Space works it.
        let mut turn = match ui.gesture(Rect::new(192, TOP, 48, area.h)) {
            Some(Gesture::Tap(p)) => self.alarms.under(p.y - TOP),
            _ => None,
        };
        if turn.is_some() {
            ui.take();
        } else if ui.key(Key::Char(' ')) {
            turn = Some(self.alarms.sel());
        }
        if let Some((i, w)) = turn.and_then(|i| Some((i, cx.sys.wake(i)?))) {
            cx.sys.set_wake(i, &Wake { on: !w.waits(), again: None, ..w });
            if !w.waits() {
                cx.alarm_is_set();
            }
        }
        let event = ui.autofocus().list(area, H, count, &mut self.alarms, |c, r, i, on| {
            let Some(w) = cx.sys.wake(i) else { return };
            let ink = if on { Ink::White } else { Ink::Black };
            c.fill(r, if on { Ink::Black } else { Ink::White });
            c.text(8, r.y + 12, &cx.clock(w.minute), &NUM26, ink);
            let name = if w.name.trim().is_empty() { s.alarm_word } else { &w.name };
            let (first, second) = c.two_lines(r, (11, 26));
            c.label(84, first, 112, name, if w.waits() { &UI_BOLD } else { &UI }, ink);
            c.label(84, second, 112, &again(cx, &w).unwrap_or_else(|| days(s, &w)), &SMALL, ink);
            draw_switch(c, 204, r.y + 15, w.waits(), ink);
            if !on {
                c.dots(8, r.bottom() - 1, 224, Ink::Black);
            }
        });
        if count == 0 {
            ui.empty(&icons::APP_CLOCK, s.no_alarms, s.no_alarms_why, None);
        }
        if ui.bar().left(s.add) {
            return new_wake(cx);
        }
        match event {
            Some(ListEvent::Open(i)) => cx.sys.wake(i).map_or(Nav::Stay, |w| Nav::Go(Id::WakeEdit, w.id)),
            Some(ListEvent::Hold(_)) | None => Nav::Stay,
        }
    }

    fn timer(ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, t) = (cx.s, cx.sys.timer());
        if t.running {
            ui.wake_at(ui.now + 1000);
        }
        ui.c.text_centre(120, 70, &minutes(t.left), &NUM84, Ink::Black);
        let gone = t.all.saturating_sub(t.left);
        draw_progress(&mut ui.c, Rect::new(8, 146, 224, 8), gone as i32, t.all as i32);
        if t.all > 0 {
            let all: Str<32> = text!("{} {}", s.of, s.duration(t.all.div_ceil(60)));
            ui.c.label(8, 160, 224, &all, &SMALL, Ink::Black);
        }
        if t.running && cx.sys.knows_time() {
            let end = (cx.sys.now().minutes() as u32 + t.left / 60) % 1440;
            let end: Str<24> = text!("{} {}", s.rings, cx.clock(end as u16));
            ui.c.label_right(232, 160, 224, &end, &SMALL, Ink::Black);
        }
        for (i, n) in [1, 3, 5, 10, 20, 60].into_iter().enumerate() {
            let k = i as i32;
            let r = Rect::new(8 + k % 3 * 76, 188 + k / 3 * 42, 72, 34);
            if ui.button(r, Button::new(&text!("{n} {}", s.minutes) as &Str<12>)) {
                start_timer(cx, n * 60);
            }
        }
        let mut bar = ui.bar();
        // One that is over can only begin anew.
        let over = t.left == 0;
        let (word, icon) = match (t.running, over && t.all > 0) {
            (true, _) => (s.pause, &icons::PAUSE),
            (_, true) => (s.again, &icons::PLAY),
            _ => (s.go_on, &icons::PLAY),
        };
        let go = Button::new(word).icon(icon);
        if bar.left(if t.all == 0 { go.disabled(s.choose_length) } else { go }) {
            if over {
                start_timer(cx, t.all);
            } else {
                cx.sys.pause_timer(t.running);
                if !t.running {
                    cx.alarm_is_set();
                }
            }
        }
        if bar.left(s.reset) {
            cx.sys.start_timer(0);
        }
        if bar.right(s.other_length) {
            return other_length(cx);
        }
        Nav::Stay
    }

    fn watch(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let (s, w) = (cx.s, cx.sys.stopwatch());
        ui.c.text_centre(120, 70, &minutes(w.tenths / 10), &NUM84, Ink::Black);
        if w.running {
            ui.wake_at(ui.now + 1000 - u64::from(w.tenths % 10) * 100);
        } else {
            let line: Str<24> = text!("{} {}", w.tenths % 10, s.tenths);
            ui.c.label_centre(120, 142, 232, &line, &SMALL, Ink::Black);
        }
        // The newest on top.
        let area = Rect::new(0, 164, CONTENT.w, 5 * ROW_COMPACT);
        ui.list(area, ROW_COMPACT, w.laps, &mut self.laps, |c, r, row, on| {
            let i = w.laps - 1 - row;
            let (long, end) = cx.sys.lap(i);
            let ink = if on { Ink::White } else { Ink::Black };
            c.fill(r, if on { Ink::Black } else { Ink::White });
            if !on {
                c.dots(8, r.y, 224, Ink::Black);
            }
            c.label(8, r.y + 9, 224, &text!("{}", i + 1) as &Str<8>, &SMALL_BOLD, ink);
            c.label_right(120, r.y + 8, 112, &tenths(long), &UI, ink);
            c.label_right(232, r.y + 9, 224, &tenths(end), &SMALL, ink);
        });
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
                if cx.sys.stopwatch().laps == w.laps {
                    cx.toast(s.many_laps);
                }
            } else {
                cx.sys.reset_stopwatch();
            }
        }
    }
}

/// The length that the timer had last is where it begins.
fn other_length(cx: &Cx<'_>) -> Nav {
    let last = cx.sys.timer().all.div_ceil(60);
    Nav::Go(Id::PickTime, a_length(if last == 0 { 15 } else { last.min(1440) as u16 }))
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
        let nav = match self.tab {
            0 => self.world(ui, cx),
            1 => self.wakes(ui, cx),
            2 => Self::timer(ui, cx),
            _ => {
                self.watch(ui, cx);
                Nav::Stay
            }
        };
        ui.tabs_beside(&mut self.tab, cx.s.clock_tabs.len());
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        match self.tab {
            0 => {
                m.item(s.add_city, 'N', ADD_CITY);
                let i = self.cities.sel();
                if cx.sys.city(i).is_none() {
                    return;
                }
                m.group().item(s.move_up, 'U', CITY_UP);
                if i == 0 {
                    m.off(s.is_first);
                }
                m.item(s.move_down, 'D', CITY_DOWN);
                if cx.sys.city(i + 1).is_none() {
                    m.off(s.is_last);
                }
                m.item(s.delete_city, 'T', DROP_CITY);
            }
            1 => {
                m.item(s.new_alarm, 'N', NEW_WAKE);
                if cx.sys.wake(self.alarms.sel()).is_some() {
                    m.item(s.delete_alarm, 'T', DROP_WAKE);
                }
            }
            2 => _ = m.item(s.other_length, 'O', OTHER).item(s.new_alarm, 'N', NEW_WAKE),
            _ => _ = m.item(s.new_alarm, 'N', NEW_WAKE),
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let i = self.cities.sel();
        match m {
            Message::Command(NEW_WAKE) => {
                // The answer comes to this tab.
                self.tab = 1;
                return new_wake(cx);
            }
            Message::Command(DROP_WAKE) => drop_wake(cx, self.alarms.sel()),
            Message::Command(ADD_CITY) => return Nav::Go(Id::Zone, CITY),
            Message::Command(CITY_UP) if i > 0 => {
                cx.sys.swap_cities(i, i - 1);
                self.cities.select(i - 1);
            }
            Message::Command(CITY_DOWN) => {
                cx.sys.swap_cities(i, i + 1);
                self.cities.select(i + 1);
            }
            Message::Command(DROP_CITY) => {
                cx.sys.trash_city(i);
                cx.toast_undo(cx.s.city_deleted, Gone::City);
            }
            Message::Command(OTHER) => return other_length(cx),
            Message::Reply(Reply::Time { from, .. }) if self.tab == 2 => start_timer(cx, u32::from(from) * 60),
            Message::Reply(Reply::Time { from, .. }) => {
                let made = add_wake(cx, from);
                self.alarms.select(count(cx).saturating_sub(1));
                return made.map_or(Nav::Stay, |id| Nav::Go(Id::WakeEdit, id));
            }
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.alarms, self.tab as u32, self.cities.sel() as u32)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.alarms, self.tab, self.cities) = (restore_list(r), r.0[2] as usize, ListState::at(r.0[3] as usize));
    }
}

/// The choices of the row for the repeat, as weekdays.
const REPEATS: [u8; 4] = [0, 0x7F, 0x1F, 0x60];

/// Argument: the alarm's id.
#[derive(Default)]
pub struct WakeEdit {
    id: u32,
    name: Str<48>,
    edit: Edit,
    /// The time that is asked for is that of another, new one.
    adding: bool,
}

impl WakeEdit {
    /// Its place in the list, as long as it is there.
    fn find(&self, cx: &Cx<'_>) -> Option<(usize, Wake)> {
        (0..).map_while(|i| Some((i, cx.sys.wake(i)?))).find(|w| w.1.id == self.id)
    }

    /// Stores a change of when it rings, which also turns it on and ends a
    /// snooze.
    fn change(&self, cx: &mut Cx<'_>, f: impl FnOnce(&Cx<'_>, &mut Wake)) {
        if let Some((i, mut w)) = self.find(cx) {
            f(cx, &mut w);
            cx.sys.set_wake(i, &Wake { on: true, again: None, ..w });
        }
    }

    fn set_days(&self, cx: &mut Cx<'_>, days: u8) {
        self.change(cx, |cx, w| {
            if days == 0 && w.days != 0 {
                w.day = next_day(cx, w.minute);
            }
            w.days = days;
        });
    }

    /// The line below the switch.
    fn note(cx: &Cx<'_>, i: usize, w: &Wake) -> Str<40> {
        if let Some(s) = again(cx, w) {
            return s;
        }
        if !w.on {
            return Str::new();
        }
        if crate::services::is_missed(cx.sys) {
            return cx.s.missed.into();
        }
        let Some(at) = cx.sys.rings_at(i) else { return cx.s.no_time_why.into() };
        let now = cx.sys.now().moment();
        let left = (at.day - now.day) * 1440 + i32::from(at.minute) - i32::from(now.minute);
        text!("{} {}", cx.s.rings_in, cx.s.duration(left.max(0) as u32))
    }
}

impl Screen for WakeEdit {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.id = arg;
        self.name = self.find(cx).map_or(Str::new(), |w| w.1.name);
        self.edit = Edit::at_end(&self.name);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.alarm_word);
        let Some((i, w)) = self.find(cx) else {
            ui.empty(&icons::APP_CLOCK, s.alarm_gone, "", None);
            return if ui.bar().left(s.done) { Nav::Back } else { Nav::Stay };
        };
        let mut nav = Nav::Stay;
        if ui.autofocus().field(Rect::new(8, 30, 224, 28), &mut self.edit, &mut self.name, s.alarm_name) {
            cx.sys.set_wake(i, &Wake { name: self.name, ..w });
        }
        if pop_row(ui, 64, s.alarm_rows[0], &cx.clock(w.minute)) {
            self.adding = false;
            nav = Nav::Go(Id::PickTime, one_time(w.minute));
        }
        let kind = REPEATS.iter().position(|d| *d == w.days);
        let names = [s.repeats[0], s.every_day, s.mon_to_fri, s.weekend];
        if pop_row(ui, 120, s.alarm_rows[3], kind.map_or(s.some_days, |k| names[k])) {
            choose(cx, 0, names, kind);
        }
        let sunday = u8::from(cx.sys.pref(Pref::WeekStart) != 0);
        for (k, letter) in (0_u8..).zip(week_letters(cx)) {
            let bit = 1 << ((k + 7 - sunday) % 7);
            let r = Rect::new(9 + i32::from(k) * 32, 152, 30, 26);
            if ui.button(r, Button::new(letter).on(w.days & bit != 0)) {
                self.set_days(cx, w.days ^ bit);
            }
        }
        ui.c.dots(8, 182, 224, Ink::Black);
        let note = Self::note(cx, i, &w);
        if ui.row(Rect::new(0, 183, CONTENT.w, ROW), &Row::new(s.on).second(&note).toggle(w.waits())).clicked {
            cx.sys.set_wake(i, &Wake { on: !w.waits(), again: None, ..w });
            if !w.waits() {
                cx.alarm_is_set();
            }
        }
        let mut bar = ui.bar();
        if bar.left(s.done) {
            return Nav::Back;
        }
        if bar.left(Button::only(&icons::TRASH, s.delete)) {
            drop_wake(cx, i);
            return Nav::Back;
        }
        // Behind all others, so that the focus stays where it is when the
        // choice of a day comes and goes.
        if w.days != 0 {
            ui.c.label(8, 100, 224, s.alarm_rows[2], &SMALL_BOLD, Ink::Black);
            let day = cx.sys.rings_at(i).map_or(Str::new(), |m| s.day(m.day));
            ui.c.label(81, 100, 151, &day, &UI, Ink::Black);
            ui.c.dots(8, 118, 224, Ink::Black);
        } else if pop_row(ui, 92, s.alarm_rows[1], &days(s, &w)) {
            if cx.sys.knows_time() {
                nav = Nav::Go(Id::PickDay, w.day.max(next_day(cx, w.minute)).cast_unsigned());
            } else {
                cx.toast(s.no_time_why);
            }
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        m.item(cx.s.new_alarm, 'N', NEW_WAKE);
        if self.find(cx).is_some() {
            m.item(cx.s.delete_alarm, 'T', DROP_WAKE);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(NEW_WAKE) => {
                self.adding = true;
                return new_wake(cx);
            }
            Message::Command(_) => {
                if let Some((i, _)) = self.find(cx) {
                    drop_wake(cx, i);
                }
                return Nav::Back;
            }
            Message::Reply(Reply::Time { from, .. }) if self.adding => {
                return add_wake(cx, from).map_or(Nav::Stay, |id| Nav::Replace(Id::WakeEdit, id));
            }
            Message::Reply(Reply::Time { from, .. }) => self.change(cx, |cx, w| set_minute(cx, w, from)),
            Message::Reply(Reply::Day(day)) => {
                let late = self.find(cx).is_some_and(|w| day < next_day(cx, w.1.minute));
                if late {
                    cx.toast(cx.s.day_is_over);
                } else {
                    self.change(cx, |_, w| w.day = day);
                }
            }
            Message::Chosen(k) => self.set_days(cx, REPEATS.get(usize::from(k)).copied().unwrap_or(0)),
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        Resume([self.adding.into(), 0, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.adding = r.0[0] != 0;
    }

    fn place(&self, _: &mut Cx<'_>) -> Str<32> {
        self.name.as_str().into()
    }
}
