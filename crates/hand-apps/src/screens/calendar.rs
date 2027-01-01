//! The calendar: `20` a day, `21b` a week, `21` a month, `28` the agenda,
//! `22` editing.

use super::parts::{choose, pop_row};
use super::pick::{lead, month_away, month_start, time_range, walk, week_letters};
use super::pin::what;
use super::private;
use super::{Id, TIME_PAGE};
use super::{categories, exchange};
use crate::screen::{Cx, Gone, Message, Nav, Question, Reply, Resume, SOME_DAY, Screen};
use crate::services::{DateTime, Day, Event, Field, Leads, Lock, Moment, Record, Repeat, Times, weekday};
use crate::strings::Strings;
use hand_ui::font::{HEAD, LARGE, SMALL, SMALL_BOLD, UI, UI_BOLD};
use hand_ui::tokens::layout::ROW_COMPACT;
use hand_ui::{
    BAR_TOP, Button, CONTENT, Dir, Edit, Fill, Gesture, Ink, Key, Menu, Page, Rect, Request, Str, Ui, draw_scrollbar,
    icons, text,
};

const DAY: u32 = 0;
const WEEK: u32 = 1;
const MONTH: u32 = 2;
const AGENDA: u32 = 3;

/// Pixels per hour.
const HOUR: i32 = 28;
/// Hours that fit.
const HOURS: i32 = 8;

/// A week's columns begin here, beside the hours, and are so wide.
const LEFT: i32 = 30;
const COLUMN: i32 = 30;
/// Height of all hours that a week shows.
const WEEK_H: i32 = 168;
/// Events that a week has boxes for. Further ones are in its list only.
const BOXES: usize = 64;
/// Room for the lock behind the title of a private event.
const LOCK: i32 = 15;
/// How many stand beside each other in a day.
const LANES: usize = 3;
/// Events that the day view sets beside each other. Further ones are as wide
/// as the day.
const BESIDE: usize = 32;

mod command {
    pub const NEW: u16 = 0;
    pub const TODAY: u16 = 1;
    pub const DELETE: u16 = 2;
    pub const CATEGORY: u16 = 3;
    pub const PRIVATE: u16 = 4;
    pub const EXPORT: u16 = 5;
    /// The four views follow.
    pub const VIEW: u16 = 10;
    /// What to do with an event that repeats.
    pub const SERIES: u16 = 20;
    pub const ONE: u16 = 21;
    pub const SPLIT: u16 = 22;
    pub const LEAVE_OUT: u16 = 23;
    pub const ALL: u16 = 24;
    /// The answers of the list of categories.
    pub const FILTER: u16 = 32;
}

/// Argument: a day, or 0 for today.
#[derive(Default)]
pub struct Calendar {
    view: u32,
    day: Day,
    /// The first hour shown; by itself until it is scrolled.
    hour: Option<i32>,
    /// The chosen event: one of `day`, in the agenda counted from the first
    /// line on.
    line: usize,
    /// Events of `day` above the agenda's first line.
    skip: usize,
    /// In the month the arrows are for the events of the day.
    below: bool,
    /// The owner has chosen the day. Without a time a calendar begins at a
    /// day that means nothing.
    picked: bool,
    /// The repeating event that is asked about, and its day.
    asked: (u32, Day),
    /// The event being edited: on the way back it is the chosen one, wherever
    /// it is by then.
    edited: Option<u32>,
    /// The event that gets the focus of the keys in the day view.
    focus: Option<u32>,
}

/// An event in a week.
#[derive(Clone, Copy, Default)]
struct Box7 {
    /// Its column and its place in the day.
    day: u8,
    line: u8,
    from: u16,
    to: u16,
    all_day: bool,
    lane: u8,
}

/// Where an event stands in the day view: in which lane, of how many. As wide
/// as the day where nothing else is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Lane {
    n: u8,
    of: u8,
}

/// Lanes for events, each from and to, in the order of their beginning. Those
/// that hang together through others have lanes of one width.
fn side_by_side(events: impl Iterator<Item = (i32, i32)>) -> [Lane; BESIDE] {
    let mut out = [Lane::default(); BESIDE];
    // Since when all lanes are of this group, and when each is free again.
    let (mut begin, mut most, mut free) = (0, 0, [i32::MIN; LANES]);
    for (i, (from, to)) in events.take(BESIDE).enumerate() {
        if free.iter().all(|t| *t <= from) {
            (begin, most, free) = (i, 0, [i32::MIN; LANES]);
        }
        // With all of them taken, over the last one.
        let n = free.iter().position(|t| *t <= from).unwrap_or(LANES - 1);
        free[n] = free[n].max(to);
        most = most.max(n as u8 + 1);
        out[i].n = n as u8;
        out[begin..=i].iter_mut().for_each(|l| l.of = most);
    }
    out
}

fn events_on(cx: &Cx<'_>, day: Day) -> usize {
    (0..).take_while(|i| cx.sys.event(day, *i).is_some()).count()
}

impl Calendar {
    fn go_to(&mut self, day: Day) {
        self.day = day.clamp(0, 200_000);
        (self.hour, self.line, self.skip, self.below) = (None, 0, 0, false);
        self.picked = true;
    }

    /// Without a time, to the page where it is set.
    fn go_to_today(&mut self, cx: &mut Cx<'_>) -> Nav {
        let Some(today) = cx.today() else {
            cx.toast(cx.s.no_time_why);
            return Nav::Go(Id::SettingsPage, TIME_PAGE);
        };
        self.go_to(today);
        Nav::Stay
    }

    /// The mark of the chosen day. While nobody knows the day of today it is
    /// a frame, or it would look like that.
    fn mark(ui: &mut Ui<'_>, cx: &Cx<'_>, r: Rect) -> Ink {
        if cx.sys.knows_time() {
            ui.c.round(r, 4, Ink::Black);
            Ink::White
        } else {
            ui.c.round_frame(r, 4, 1, Ink::Black);
            Ink::Black
        }
    }

    /// Another view of the day of the chosen event.
    fn turn_to(&mut self, cx: &Cx<'_>, view: u32) {
        if self.view == AGENDA
            && view != AGENDA
            && let Some((day, line)) = self.place_of(cx, self.line)
        {
            self.go_to(day);
            self.line = line;
        }
        (self.view, self.skip, self.below) = (view, 0, false);
    }

    fn edit(&mut self, id: u32) -> Nav {
        self.edited = Some(id);
        Nav::Go(Id::EventEdit, id)
    }

    /// Chooses an event and shows where it is. Nothing changes if it is gone,
    /// or of a category that is not shown.
    fn show(&mut self, cx: &Cx<'_>, id: u32) {
        let on = |day| (0..).map_while(|i| cx.sys.event(day, i)).position(|e| e.id == id);
        if self.chosen(cx).is_none_or(|(e, _)| e.id != id) {
            // Of one that repeats, the day that was open if it is on it.
            let here = on(self.day).map(|line| (self.day, line));
            let Some((day, line)) = here.or_else(|| {
                let day = cx.sys.times(id)?.day;
                Some((day, on(day)?))
            }) else {
                return;
            };
            if day != self.day {
                self.go_to(day);
            }
            self.below = self.view == MONTH;
            (self.line, self.skip) = if self.view == AGENDA { (0, line) } else { (line, 0) };
        }
        if self.view == DAY
            && let Some((e, day)) = self.chosen(cx)
        {
            self.focus = Some(id);
            let (at, first) = (i32::from(e.from) / 60, self.hour.unwrap_or_else(|| first_hour(cx, day)));
            if !e.all_day && !(first..first + HOURS).contains(&at) {
                self.hour = Some((at - 1).clamp(0, 24 - HOURS));
            }
        }
    }

    fn new_event(&mut self, cx: &mut Cx<'_>) -> Nav {
        if !self.picked && !cx.sys.knows_time() {
            return Nav::Go(Id::PickDay, self.day.cast_unsigned());
        }
        // The next full hour today, else the morning.
        let hour = if Some(self.day) == cx.today() { (u16::from(cx.sys.now().hour) + 1).min(23) } else { 9 };
        let id = cx.sys.add(Record::Event, Moment { day: self.day, minute: 60 * hour });
        self.edit(id)
    }

    /// The day and the place in it of a line of the agenda.
    fn place_of(&self, cx: &Cx<'_>, line: usize) -> Option<(Day, usize)> {
        let (mut day, mut left) = (cx.sys.next_busy(self.day)?, line);
        if day == self.day {
            left += self.skip;
        }
        loop {
            let n = events_on(cx, day);
            if left < n {
                return Some((day, left));
            }
            (day, left) = (cx.sys.next_busy(day.saturating_add(1))?, left - n);
        }
    }

    fn chosen(&self, cx: &Cx<'_>) -> Option<(Event, Day)> {
        let (day, line) = if self.view == AGENDA { self.place_of(cx, self.line)? } else { (self.day, self.line) };
        Some((cx.sys.event(day, line)?, day))
    }

    /// Of one that repeats, asks which to open.
    fn open_event(&mut self, cx: &mut Cx<'_>, e: Option<(Event, Day)>) -> Nav {
        let Some((e, day)) = e else { return Nav::Stay };
        if !e.repeats {
            return self.edit(e.id);
        }
        self.asked = (e.id, day);
        let s = cx.s;
        let on = |word| -> Str<48> { text!("{word} {}", s.day(day)) };
        let from = text!("{} {}", on(s.from_then[0]), s.from_then[1]);
        let lines = [s.series.into(), on(s.only_this), from, on(s.leave_out), s.delete_series.into()];
        choose(cx, command::SERIES, lines, None);
        Nav::Stay
    }

    /// Of one that repeats, asks how much of it.
    fn delete(&mut self, cx: &mut Cx<'_>) {
        let s = cx.s;
        let Some((e, day)) = self.chosen(cx) else { return cx.toast(s.no_event_here) };
        if e.repeats {
            self.asked = (e.id, day);
            let one: Str<48> = text!("{} {}", s.leave_out, s.day(day));
            choose(cx, command::LEAVE_OUT, [&*one, s.delete_series], None);
        } else {
            self.ask(cx, e.id, s.delete_event);
        }
    }

    fn ask(&self, cx: &mut Cx<'_>, id: u32, head: &'static str) {
        let title = title_of(cx, Field::EventTitle, id, cx.s.new_event);
        ask_delete(cx, id, head, &title);
    }

    /// The letters and numbers of a week from `x` on, a column each. What
    /// day was touched.
    fn week_days(&self, ui: &mut Ui<'_>, cx: &Cx<'_>, x: i32, w: i32, dots: bool) -> Option<Day> {
        let start = self.day - lead(cx, self.day);
        let mut touched = None;
        for (d, letter) in (start..).zip(week_letters(cx)) {
            let (x, y) = (x + (d - start) * w, CONTENT.y);
            if ui.touched(Rect::new(x, y, w, 34)).clicked {
                touched = Some(d);
            }
            let ink = if d == self.day { Self::mark(ui, cx, Rect::new(x, y + 4, w, 26)) } else { Ink::Black };
            let up = i32::from(ui.c.is_large());
            ui.c.label_centre(x + w / 2, y + 7 - up, w, letter, &SMALL, ink);
            let number: Str<4> = text!("{}", DateTime::at(Moment { day: d, minute: 0 }).day);
            // The day is what one looks for.
            if ui.c.is_large() {
                ui.c.text_centre(x + w / 2, y + 17, &number, if w > 22 { &HEAD } else { &UI_BOLD }, ink);
            } else {
                ui.c.text_centre(x + w / 2, y + 18, &number, &SMALL_BOLD, ink);
            }
            if dots && d != self.day && cx.sys.parts(d) != 0 {
                ui.c.fill(Rect::new(x + w / 2 - 2, y + 30, 4, 2), Ink::Black);
            }
        }
        touched
    }

    fn day_view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (now, day) = (cx.sys.now(), self.day);
        if let Some(d) = self.week_days(ui, cx, 8, 32, true) {
            self.go_to(d);
        }
        let mut y0 = CONTENT.y + 36;
        let (mut open, mut held) = (false, false);
        let all = || (0..).map_while(|i| Some((i, cx.sys.event(day, i)?)));
        // What lasts all day stands above the hours, two at most.
        for (i, e) in all().filter(|e| e.1.all_day).take(2) {
            let hit = ui.target(Rect::new(40, y0 - 1, 196, 17));
            ui.c.label_right(36, y0 + 4, 28, cx.s.all_day_short, &SMALL, Ink::Black);
            draw_strip(ui, y0, &e, hit.focused && ui.focus_shown());
            if hit.focused || hit.clicked || hit.held {
                self.line = i;
            }
            (open, held) = (open | hit.clicked, held | hit.held);
            y0 += 18;
        }
        ui.c.hline(0, y0 - 1, CONTENT.w);
        let events = || all().filter(|e| !e.1.all_day);
        let first = self.hour.unwrap_or_else(|| first_hour(cx, day));
        let wanted = self.focus.take();
        let at = |minutes: i32| y0 + ((minutes - 60 * first) * HOUR + 30).div_euclid(60);
        for i in 0..HOURS {
            let y = y0 + i * HOUR;
            let x = if ui.c.is_large() { 2 } else { 6 };
            ui.c.label(x, y + 4, 37, &cx.hour(first + i), &SMALL, Ink::Black);
            ui.c.dots(40, y, 196, Ink::Black);
        }
        let hours = Rect::new(0, y0, CONTENT.w, CONTENT.bottom() - y0);
        let mut to = None;
        // A short one still has room for its title.
        let span = |e: &Event| (i32::from(e.from), i32::from(e.to).max(i32::from(e.from) + 30));
        let lanes = side_by_side(events().map(|e| span(&e.1)));
        ui.clipped(hours, |ui| {
            for (k, (i, e)) in events().enumerate() {
                let (top, till) = span(&e);
                let (y, end) = (at(top), at(till));
                let lane = lanes.get(k).copied().unwrap_or_default();
                let w = 198 / i32::from(lane.of.max(1));
                let r = Rect::new(40 + i32::from(lane.n) * w, y, w - 2, end - y);
                let hit = ui.target_in(r, r.intersect(&hours));
                let mut focused = hit.focused;
                if wanted == Some(e.id) {
                    (self.line, focused) = (i, true);
                    ui.focus_here();
                }
                draw_event(ui, r, &e, focused && ui.focus_shown());
                if hit.focused && wanted.is_none() || hit.clicked || hit.held {
                    self.line = i;
                }
                (open, held) = (open | hit.clicked, held | hit.held);
                if hit.focused && !hours.contains(r.centre()) {
                    to = Some((i32::from(e.from) / 60).clamp(0, 24 - HOURS));
                }
            }
            if Some(day) == cx.today() {
                let y = at(now.minutes());
                ui.c.fill(Rect::new(36, y, 204, 2), Ink::Black);
                ui.c.disc(Rect::new(32, y - 3, 8, 8), Ink::Black);
            }
        });
        if held {
            ui.request(Request::Menu);
        }
        if let Some(Gesture::Drop { swipe: Some(d @ (Dir::Up | Dir::Down)), .. }) = ui.gesture(hours) {
            ui.take();
            to = Some((first + if d == Dir::Up { 4 } else { -4 }).clamp(0, 24 - HOURS));
        }
        self.hour = to.or(self.hour);
        match ui.swipe(CONTENT) {
            Some(Dir::Left) => self.go_to(day + 1),
            Some(Dir::Right) => self.go_to(day - 1),
            _ => {}
        }
        if ui.key(Key::Right) {
            self.go_to(day + 1);
        } else if ui.key(Key::Left) {
            self.go_to(day - 1);
        }
        let e = open.then(|| cx.sys.event(day, self.line)).flatten();
        self.open_event(cx, e.map(|e| (e, day)))
    }

    /// Below a week or a month: the events of the day in `rows` rows. True
    /// if the chosen one is to be opened.
    fn day_list(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, y: i32, rows: usize, active: bool) -> bool {
        let (wide, all) = (time_width(ui, cx), events_on(cx, self.day));
        if active {
            let last = all.saturating_sub(1);
            if ui.key(Key::Down) {
                self.line = (self.line + 1).min(last);
            } else if ui.key(Key::Up) {
                self.line = self.line.saturating_sub(1);
            }
            self.line = self.line.min(last);
        }
        let top = if active { (self.line + 1).saturating_sub(rows) } else { 0 };
        let mut open = active && all > 0 && ui.key(Key::Enter);
        for (i, line) in (top..all).take(rows).enumerate() {
            let Some(e) = cx.sys.event(self.day, line) else { break };
            let r = Rect::new(0, y + i as i32 * ROW_COMPACT, CONTENT.w, ROW_COMPACT);
            let hit = ui.touched(r);
            if hit.clicked || hit.held {
                (self.line, open) = (line, hit.clicked);
            }
            if hit.held {
                ui.request(Request::Menu);
            }
            let on = active && line == self.line;
            let ink = if on { Ink::White } else { Ink::Black };
            if on {
                ui.c.fill(r, Ink::Black);
            }
            ui.c.label(8, r.y + 8, 37 + wide, &start(cx, &e), &SMALL_BOLD, ink);
            draw_title(ui, 48 + wide, r.y + 7, 180 - wide, &e, ink);
            if !on {
                ui.c.dots(8, r.bottom() - 1, 224, Ink::Black);
            }
        }
        if all > rows {
            let r = Rect::new(0, y, CONTENT.w, rows as i32 * ROW_COMPACT);
            ui.c.tell_part(r, ROW_COMPACT, top as i32 * ROW_COMPACT, all as i32 * ROW_COMPACT);
            draw_scrollbar(&mut ui.c, r, top as i32, rows as i32, all as i32);
        }
        open
    }

    fn week_view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        if ui.key(Key::Right) {
            self.go_to(self.day + 1);
        } else if ui.key(Key::Left) {
            self.go_to(self.day - 1);
        }
        match ui.swipe(CONTENT) {
            Some(Dir::Left | Dir::Up) => self.go_to(self.day + 7),
            Some(Dir::Right | Dir::Down) => self.go_to(self.day - 7),
            _ => {}
        }
        // The list may move the choice, and Enter on an empty day opens that.
        let mut open = self.day_list(ui, cx, CONTENT.y + 36 + WEEK_H + 6, 2, true);
        if ui.key(Key::Enter) {
            self.turn_to(cx, DAY);
            return Nav::Stay;
        }
        let mut touched = self.week_days(ui, cx, LEFT, COLUMN, false);

        let week = self.day - lead(cx, self.day);
        let mut boxes = [Box7::default(); BOXES];
        let n = in_boxes(cx, week, &mut boxes);
        let boxes = &boxes[..n];
        // All that is taken fits, and the usual hours at least.
        let timed = || boxes.iter().filter(|b| !b.all_day);
        let first = timed().map(|b| i32::from(b.from) / 60).min().unwrap_or(8).min(8);
        let last = timed().map(|b| (i32::from(b.to) + 59) / 60).max().unwrap_or(18).clamp(18, 24);
        let above = if boxes.iter().any(|b| b.all_day) { 10 } else { 0 };
        let (y0, h) = (CONTENT.y + 36 + above, WEEK_H - above);
        let at = |minutes: i32| {
            let all = 60 * (last - first);
            y0 + (2 * h * (minutes - 60 * first) + all).div_euclid(2 * all).clamp(0, h)
        };
        for i in (0..7).filter(|i| weekday(week + i) > 4) {
            ui.c.pattern(Rect::new(LEFT + i * COLUMN, y0, COLUMN, h), Fill::P12);
        }
        let step = if last - first > 12 { 3 } else { 2 };
        for hour in (first..last).step_by(step) {
            ui.c.label(1, at(60 * hour) + 3, LEFT - 2, &cx.hour(hour), &SMALL, Ink::Black);
            ui.c.dots(LEFT, at(60 * hour), 7 * COLUMN, Ink::Black);
        }
        for i in 0..7 {
            ui.c.dots_down(LEFT + i * COLUMN, y0, h, Ink::Black);
        }
        for b in boxes {
            let lanes = boxes.iter().filter(|o| o.day == b.day && o.all_day == b.all_day);
            let lanes = 1 + i32::from(lanes.map(|o| o.lane).max().unwrap_or(0));
            let w = (COLUMN - 2) / lanes;
            let x = LEFT + i32::from(b.day) * COLUMN + 2 + i32::from(b.lane) * w;
            let (y, end) = if b.all_day {
                (y0 - 10, y0 - 3)
            } else {
                let y = at(b.from.into()).min(y0 + h - 6);
                (y, at(b.to.into()).max(y + 6))
            };
            let (day, line) = (week + i32::from(b.day), usize::from(b.line));
            let on = (day, line) == (self.day, self.line);
            let hit = ui.touched(Rect::new(x, y, w, end - y));
            if hit.clicked || hit.held {
                // The second tap opens it.
                open |= on && hit.clicked;
                if !on {
                    self.go_to(day);
                    self.line = line;
                }
            }
            if hit.held {
                ui.request(Request::Menu);
            }
            ui.c.fill(Rect::new(x, y, w, end - y + 1), Ink::White);
            let r = Rect::new(x + 1, y + 1, w - 2, end - y - 1);
            if on {
                ui.c.fill(r, Ink::Black);
            } else {
                ui.c.frame(r, 1, Ink::Black);
                ui.c.pattern(r.inset(1), Fill::P50);
            }
        }
        let minute = cx.sys.now().minutes();
        if let Some(today) = cx.today().map(|d| d - week).filter(|d| (0..7).contains(d))
            && (60 * first..60 * last).contains(&minute)
        {
            ui.c.fill(Rect::new(LEFT + today * COLUMN, at(minute), COLUMN, 2), Ink::Black);
        }
        ui.c.hline(0, CONTENT.y + 35, CONTENT.w);
        ui.c.hline(0, y0 + h, CONTENT.w);
        for i in 0..7 {
            if ui.touched(Rect::new(LEFT + i * COLUMN, CONTENT.y + 36, COLUMN, WEEK_H)).clicked {
                touched = Some(week + i);
            }
        }
        match touched {
            // The second tap on a day opens it.
            Some(d) if d == self.day => self.turn_to(cx, DAY),
            Some(d) => self.go_to(d),
            None => {}
        }
        let e = open.then(|| self.chosen(cx)).flatten();
        self.open_event(cx, e)
    }

    fn month_view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        if self.below {
            if ui.key(Key::Backspace) || (self.line == 0 && ui.key(Key::Up)) {
                self.below = false;
            }
        } else if ui.key(Key::Enter) {
            // First to the events of the day, if it has any.
            if cx.sys.event(self.day, 0).is_some() {
                (self.below, self.line) = (true, 0);
            } else {
                self.turn_to(cx, DAY);
                return Nav::Stay;
            }
        }
        if self.below {
            for (k, by) in [(Key::Left, -1), (Key::Right, 1)] {
                if ui.key(k) {
                    self.go_to(self.day + by);
                }
            }
        } else if walk(ui, &mut self.day) {
            self.go_to(self.day);
        }
        match ui.swipe(CONTENT) {
            Some(Dir::Left | Dir::Up) => self.go_to(month_away(self.day, 1)),
            Some(Dir::Right | Dir::Down) => self.go_to(month_away(self.day, -1)),
            _ => {}
        }
        let first = month_start(self.day, 0);
        let (before, days) = (lead(cx, first), month_start(first, 1) - first);
        for (i, l) in week_letters(cx).iter().enumerate() {
            ui.c.label_centre(24 + i as i32 * 32, CONTENT.y + 5, 30, l, &SMALL_BOLD, Ink::Black);
        }
        // Six weeks need lower rows to leave room for the list.
        let weeks = if before + days > 35 { 6 } else { 5 };
        let (y0, h) = (CONTENT.y + 16, if weeks == 6 { 26 } else { 31 });
        for n in 0..weeks * 7 {
            let d = first - before + n;
            let (x, y) = (8 + n % 7 * 32, y0 + n / 7 * h);
            let r = Rect::new(x, y, 32, h);
            if weekday(d) > 4 {
                ui.c.pattern(r, Fill::P12);
            }
            ui.c.frame(Rect::new(x, y, 33, h + 1), 1, Ink::Black);
            if !(first..first + days).contains(&d) {
                continue;
            }
            if ui.touched(r).clicked {
                // The second tap on a day opens it.
                if d == self.day {
                    self.view = DAY;
                }
                self.go_to(d);
            }
            let on = d == self.day;
            // As in [`Calendar::mark`].
            let large = ui.c.is_large();
            let number = if large { Rect::new(x + 1, y + 1, 23, 17) } else { Rect::new(x + 2, y + 2, 17, 12) };
            let full = on && cx.sys.knows_time();
            ui.c.fill(number, if full { Ink::Black } else { Ink::White });
            if on && !full {
                ui.c.frame(number, 1, Ink::Black);
            }
            let font = match (large, on) {
                (false, true) => &SMALL_BOLD,
                (false, false) => &SMALL,
                (true, true) => &HEAD,
                (true, false) => &LARGE,
            };
            let ink = if full { Ink::White } else { Ink::Black };
            let (dx, dy) = if large { (3, 3) } else { (4, 4) };
            ui.c.text(x + dx, y + dy, &text!("{}", d - first + 1) as &Str<4>, font, ink);
            let parts = cx.sys.parts(d);
            for b in 0..3 {
                if parts >> b & 1 != 0 {
                    let bar =
                        if large { Rect::new(x + 4, y + h - 7, 7, 5) } else { Rect::new(x + 4, y + h - 11, 7, 6) };
                    ui.c.fill(bar.moved(b * 9, 0), Ink::Black);
                }
            }
        }
        // The last one may have been deleted.
        self.below &= cx.sys.event(self.day, 0).is_some();
        let open = self.day_list(ui, cx, y0 + weeks * h + 3, 3, self.below);
        let e = open.then(|| self.chosen(cx)).flatten();
        self.open_event(cx, e)
    }

    /// How many lines of the agenda fit, and whether there are more.
    fn fits(&self, cx: &Cx<'_>) -> (usize, bool) {
        let (mut y, mut lines, mut day, mut skip) = (CONTENT.y, 0, self.day, self.skip);
        while let Some(d) = cx.sys.next_busy(day) {
            if d != self.day {
                skip = 0;
            }
            y += 20;
            for _ in skip..events_on(cx, d) {
                y += ROW_COMPACT;
                if y > CONTENT.bottom() {
                    return (lines, true);
                }
                lines += 1;
            }
            day = d.saturating_add(1);
        }
        (lines, false)
    }

    /// Scrolls the agenda until its chosen line is in sight.
    fn follow(&mut self, cx: &Cx<'_>) {
        loop {
            let (lines, more) = self.fits(cx);
            if self.line < lines {
                return;
            }
            if !more {
                self.line = lines.saturating_sub(1);
                return;
            }
            // The first line goes.
            let Some((day, at)) = self.place_of(cx, 1) else { return };
            (self.day, self.skip, self.line) = (day, at, self.line.saturating_sub(1));
        }
    }

    /// Days with something in them, from `self.day` on.
    fn agenda_view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let wide = time_width(ui, cx);
        let (s, today) = (cx.s, cx.today());
        if ui.key(Key::Down) {
            self.line += 1;
        } else if ui.key(Key::Up) {
            match (self.line.checked_sub(1), self.skip.checked_sub(1)) {
                (Some(l), _) => self.line = l,
                (None, Some(l)) => self.skip = l,
                // The last one of the day before. A year of empty days is the
                // end.
                (None, None) => {
                    if let Some(d) = cx.sys.last_busy(self.day) {
                        self.go_to(d);
                        self.skip = events_on(cx, d).saturating_sub(1);
                    }
                }
            }
        }
        match ui.swipe(CONTENT) {
            Some(Dir::Up) => self.go_to(cx.sys.next_busy(self.day + 1).unwrap_or(self.day)),
            Some(Dir::Down) => self.go_to(cx.sys.last_busy(self.day).unwrap_or(self.day)),
            _ => {}
        }
        self.follow(cx);
        let mut open = ui.key(Key::Enter);
        let (mut y, mut line, mut day, mut opened) = (CONTENT.y, 0, self.day, None);
        while let Some(d) = cx.sys.next_busy(day) {
            if y + 20 + ROW_COMPACT > CONTENT.bottom() {
                break;
            }
            let name = s.day(d);
            let head: Str<32> = if Some(d) == today { text!("{}, {name}", s.today) } else { name.as_str().into() };
            y = ui.section(y, &head);
            let skip = if d == self.day { self.skip } else { 0 };
            for e in (skip..).map_while(|i| cx.sys.event(d, i)) {
                if y + ROW_COMPACT > CONTENT.bottom() {
                    break;
                }
                let r = Rect::new(0, y, CONTENT.w, ROW_COMPACT);
                let hit = ui.touched(r);
                if hit.clicked || hit.held {
                    (self.line, open) = (line, hit.clicked);
                }
                if hit.held {
                    ui.request(Request::Menu);
                }
                let on = line == self.line;
                let ink = if on { Ink::White } else { Ink::Black };
                if on {
                    ui.c.fill(r, Ink::Black);
                    if open {
                        opened = Some((e, d));
                    }
                }
                ui.c.label(8, y + 8, 37 + wide, &start(cx, &e), &SMALL_BOLD, ink);
                draw_title(ui, 48 + wide, y + 7, 184 - wide, &e, ink);
                (y, line) = (y + ROW_COMPACT, line + 1);
            }
            day = d.saturating_add(1);
        }
        if line == 0 {
            ui.empty(&icons::APP_CALENDAR, s.no_events, s.no_events_why, None);
        }
        self.open_event(cx, opened)
    }

    fn title(&self, cx: &Cx<'_>) -> Str<24> {
        let (s, at) = (cx.s, |day| DateTime::at(Moment { day, minute: 0 }));
        match self.view {
            DAY => s.day(self.day),
            WEEK => {
                let first = self.day - lead(cx, self.day);
                let end = s.day_month(first + 6);
                if at(first).month == at(first + 6).month {
                    text!("{} – {end}", at(first).day)
                } else {
                    text!("{} – {end}", s.day_month(first))
                }
            }
            MONTH => s.month(&at(self.day)),
            _ => s.agenda.into(),
        }
    }
}

/// Where the day view begins by itself: with the first event, at nine at the
/// latest.
fn first_hour(cx: &Cx<'_>, day: Day) -> i32 {
    let events = (0..).map_while(|i| cx.sys.event(day, i)).filter(|e| !e.all_day);
    events.map(|e| i32::from(e.from) / 60).min().unwrap_or(9).min(9)
}

/// The events of the week from `week` on, and how many.
fn in_boxes(cx: &Cx<'_>, week: Day, boxes: &mut [Box7; BOXES]) -> usize {
    let mut n = 0;
    for day in 0..7 {
        // Until when each lane is taken, for all-day events and for others.
        let mut taken = [[0; LANES]; 2];
        for (line, e) in (0..=u8::MAX).map_while(|i| Some((i, cx.sys.event(week + i32::from(day), i.into())?))) {
            let Some(to) = boxes.get_mut(n) else { return n };
            let lanes = &mut taken[usize::from(!e.all_day)];
            // With all of them taken, over the last one.
            let lane = lanes.iter().position(|t| *t <= e.from).unwrap_or(LANES - 1);
            lanes[lane] = e.to.max(e.from + 1);
            *to = Box7 { day, line, from: e.from, to: e.to, all_day: e.all_day, lane: lane as u8 };
            n += 1;
        }
    }
    n
}

/// The title of an event in a list, with the lock of a private one.
fn draw_title(ui: &mut Ui<'_>, x: i32, y: i32, w: i32, e: &Event, ink: Ink) {
    let room = if e.private { w - LOCK } else { w };
    let end = ui.c.label(x, y, room, &e.title, &UI, ink);
    if e.private {
        ui.c.image(end + 3, y - 2, &icons::STATUS_LOCK, ink);
    }
}

fn draw_strip(ui: &mut Ui<'_>, y: i32, e: &Event, on: bool) {
    let r = Rect::new(40, y, 196, 16);
    ui.c.card(r, 3, if on { 2 } else { 1 }, Ink::Black, Ink::White);
    ui.c.label(48, y + 4, if e.private { 180 - LOCK } else { 180 }, &e.title, &SMALL_BOLD, Ink::Black);
    if e.private {
        ui.c.image(221, y + 2, &icons::STATUS_LOCK, Ink::Black);
    }
}

/// When an event starts, as a list has room for it.
fn start(cx: &Cx<'_>, e: &Event) -> Str<8> {
    if e.all_day { cx.s.all_day_short.into() } else { cx.clock(e.from) }
}

fn draw_event(ui: &mut Ui<'_>, r: Rect, e: &Event, on: bool) {
    let Rect { x, y, w, h } = r;
    ui.c.fill(r, Ink::White);
    ui.c.round_frame(Rect::new(x, y + 1, w, h - 1), 3, if on { 3 } else { 1 }, Ink::Black);
    ui.c.pattern(Rect::new(x + 1, y + 2, 5, h - 3), Fill::P50);
    ui.c.fill(Rect::new(x + 6, y + 1, 1, h - 1), Ink::Black);
    // Half an hour is a low box.
    let top = if h < 20 { y + (h - 8) / 2 } else { y + 6 };
    let room = if e.private { w - 18 - LOCK } else { w - 18 };
    if h < 20 {
        ui.c.text_fit(x + 12, top, room, &e.title, &UI_BOLD, Ink::Black);
    } else {
        ui.c.label(x + 12, top, room, &e.title, &UI_BOLD, Ink::Black);
    }
    if e.private {
        ui.c.image(r.right() - 16, top - 2, &icons::STATUS_LOCK, Ink::Black);
    }
    if h > 28 {
        let sep = if e.place.is_empty() || e.note.is_empty() { "" } else { " · " };
        let second: Str<112> = text!("{}{sep}{}", e.place, e.note);
        let low = 3 * i32::from(ui.c.is_large());
        ui.c.label(x + 12, y + 20 + low, w - 18, &second, &SMALL, Ink::Black);
    }
}

impl Screen for Calendar {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        (self.day, self.picked) = if arg == 0 { (cx.first_day(), false) } else { (arg.cast_signed(), true) };
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        // The time is known by now: from the day that stood for it to today.
        if !self.picked && self.day == SOME_DAY {
            self.day = cx.first_day();
        }
        ui.title(&self.title(cx));
        let mut nav = match self.view {
            DAY => self.day_view(ui, cx),
            WEEK => self.week_view(ui, cx),
            MONTH => self.month_view(ui, cx),
            _ => self.agenda_view(ui, cx),
        };
        let mut bar = ui.bar();
        if bar.left(s.new) {
            nav = self.new_event(cx);
        }
        if bar.left(s.today) {
            nav = self.go_to_today(cx);
        }
        let view = self.view as usize;
        if bar.pop(s.views.get(view).copied().unwrap_or("")) {
            choose(cx, command::VIEW, s.views, Some(view));
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        m.item(s.new_event, 'N', command::NEW).item(s.delete_event_dots, 'T', command::DELETE);
        m.item(s.today, 'H', command::TODAY).group();
        // The one that is open would do nothing, and there is no room for it.
        let now = command::VIEW + self.view as u16;
        for ((name, letter), i) in s.views.iter().zip(['D', 'W', 'M', 'G']).zip(command::VIEW..).filter(|v| v.1 != now)
        {
            m.item(name, letter, i);
        }
        m.group().item(s.show_category, 'L', command::CATEGORY);
        private::item(cx, m, Record::Event, command::PRIVATE);
        exchange::menu(cx, m, command::EXPORT);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let (id, day) = self.asked;
        match m {
            Message::Command(command::NEW) => return self.new_event(cx),
            Message::Command(command::TODAY) => return self.go_to_today(cx),
            // For a new event while nobody knows the day of today.
            Message::Reply(Reply::Day(day)) => {
                self.go_to(day);
                return self.new_event(cx);
            }
            Message::Command(command::DELETE) => self.delete(cx),
            Message::Command(command::PRIVATE) => {
                // Of one that repeats, all of them.
                let id = self.chosen(cx).map(|(e, _)| e.id);
                if id.is_none() && !(cx.sys.hides(Record::Event) && !cx.sys.is_open(Lock::Notes)) {
                    cx.toast(cx.s.no_event_here);
                }
                return private::switch_in_list(cx, Record::Event, id);
            }
            Message::Command(command::EXPORT) => return exchange::hand_out(Record::Event),
            Message::Command(command::CATEGORY) => {
                let shown = cx.sys.shown_category(Record::Event);
                categories::choose(cx, Record::Event, command::FILTER, cx.s.all, shown);
            }
            Message::Chosen(command::SERIES) => return self.edit(id),
            Message::Chosen(command::ONE) => {
                if let Some(id) = cx.sys.take_out(id, day) {
                    return self.edit(id);
                }
            }
            // This one and all that follow.
            Message::Chosen(command::SPLIT) => match cx.sys.split(id, day) {
                Some(id) => return self.edit(id),
                None => cx.toast(cx.s.not_stored),
            },
            Message::Chosen(command::LEAVE_OUT) => {
                cx.sys.leave_out(id, day);
                cx.toast_undo(cx.s.left_out, Gone::Record(Record::Event, id));
            }
            Message::Chosen(command::ALL) => self.ask(cx, id, cx.s.delete_series),
            Message::Chosen(c) if c >= command::FILTER => match categories::chosen(Record::Event, command::FILTER, c) {
                Ok(i) => {
                    cx.sys.show_category(Record::Event, i);
                    self.go_to(self.day);
                }
                Err(nav) => return nav,
            },
            Message::Command(v) | Message::Chosen(v) => self.turn_to(cx, u32::from(v.saturating_sub(command::VIEW))),
            Message::Confirmed(id) => {
                if let Some(nav) = private::answer(m) {
                    return nav;
                }
                cx.sys.trash(Record::Event, id);
                cx.toast_undo(cx.s.event_deleted, Gone::Record(Record::Event, id));
            }
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        let hour = self.hour.map_or(0, |h| h as u32 + 1);
        let (line, skip) = (self.line as u32, self.skip as u32);
        Resume([
            self.view | u32::from(self.below) << 8 | u32::from(self.picked) << 9,
            self.day.cast_unsigned(),
            hour,
            line,
            skip,
            self.edited.map_or(0, |id| id.wrapping_add(1)),
        ])
    }

    fn restore(&mut self, cx: &mut Cx<'_>, r: &Resume) {
        let [view, day, hour, line, skip, edited] = r.0;
        (self.view, self.day, self.line, self.skip) = (view & 0xff, day.cast_signed(), line as usize, skip as usize);
        (self.hour, self.below) = (hour.checked_sub(1).map(|h| h as i32), view >> 8 & 1 != 0);
        self.picked = view >> 9 & 1 != 0;
        if let Some(id) = edited.checked_sub(1) {
            self.show(cx, id);
        }
    }
}

pub(super) static NOTES: Page = Page { font: &UI, title: &UI, lead: 15, ruled: false };

/// How much wider than usual the times before events are.
fn time_width(ui: &Ui<'_>, cx: &Cx<'_>) -> i32 {
    cx.wide() + if ui.c.is_large() { 5 } else { 0 }
}

/// The area for a [`Ui::page`] whose text starts at `(70, y + 8)`, beside
/// a label.
pub(super) fn notes_area(y: i32) -> Rect {
    Rect::new(62, y - 2, 178, BAR_TOP - y)
}

/// Bases of the lists of choices.
const REPEAT: u16 = 0;
const ALARM: u16 = 16;
const CATEGORY: u16 = 32;

/// The alarms to choose from: those of the event, and as many of the usual
/// ones as a list has room for.
fn leads(s: &Strings, t: &Times) -> [u16; 7] {
    let mut all = s.alarms.map(|a| a.0);
    for m in t.alarms.as_slice() {
        if !all.contains(m)
            && let Some(i) = all.iter().rposition(|a| !t.alarms.as_slice().contains(a))
        {
            all[i] = *m;
        }
    }
    all.sort_unstable();
    all
}

/// Argument: the event's id. Everything is stored at once.
#[derive(Default)]
pub struct EventEdit {
    id: u32,
    edits: [Edit; 3],
}

/// "11:30 – 13:00", and the day of the end if that is a later one.
fn range(cx: &Cx<'_>, t: &Times) -> Str<48> {
    if t.all_day {
        return match t.days() {
            1 => cx.s.all_day.into(),
            n => text!("{}, {} {}", cx.s.all_day, cx.s.till_day, cx.s.day(t.day + Day::from(n) - 1)),
        };
    }
    let hours: Str<48> = text!("{} – {}", cx.clock(t.from), cx.clock(t.to % 1440));
    match Day::from(t.to / 1440) {
        0 => hours,
        1..=6 => text!("{hours} {}", cx.s.weekday(weekday(t.day + Day::from(t.to / 1440)))),
        n => text!("{hours} {}", cx.s.day_month(t.day + n)),
    }
}

/// The end as minutes from the start's midnight: one before the start is on
/// the next day. What lasted for days still does.
fn end_of(old: &Times, from: u16, to: u16, all_day: bool) -> u16 {
    if all_day {
        return to;
    }
    let days = if old.all_day { 0 } else { old.to.saturating_sub(old.from) / 1440 };
    to.saturating_add(1440 * (days + u16::from(to < from)))
}

/// So many minutes before it starts.
fn before_by(t: &Times, lead: u16) -> Moment {
    let at = i32::from(t.from) - i32::from(lead);
    Moment { day: t.day + at.div_euclid(1440), minute: at.rem_euclid(1440) as u16 }
}

impl EventEdit {
    fn change(&self, cx: &mut Cx<'_>, f: impl FnOnce(&mut Times)) {
        if let Some(mut t) = cx.sys.times(self.id) {
            f(&mut t);
            cx.sys.set_times(self.id, t);
        }
    }

    fn ask_delete(&self, cx: &mut Cx<'_>) {
        let title = title_of(cx, Field::EventTitle, self.id, cx.s.new_event);
        ask_delete(cx, self.id, cx.s.delete_event, &title);
    }
}

/// The first text of a record, or what stands for an empty one.
pub(super) fn title_of(cx: &mut Cx<'_>, f: Field, id: u32, empty: &str) -> Str<40> {
    let t: Str<40> = cx.sys.text(f, id).map_or(Str::new(), |t| t.text().into());
    if t.is_empty() { empty.into() } else { t }
}

pub(super) fn ask_delete(cx: &mut Cx<'_>, id: u32, head: &'static str, title: &str) {
    let [before, after] = cx.s.delete_note_ask;
    let body = text!("{before}{title}{after}");
    cx.ask(Question { id, head, body, icon: Some(&icons::ALERT), yes: cx.s.delete });
}

impl Screen for EventEdit {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.id = arg;
        let fields = [Field::EventTitle, Field::EventPlace, Field::EventNotes];
        for (e, f) in self.edits.iter_mut().zip(fields) {
            *e = cx.sys.text(f, arg).map_or(Edit::default(), |t| Edit::at_end(t.text()));
        }
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        if private::is_shut(cx, Record::Event, self.id) {
            return private::shut_page(ui, cx);
        }
        ui.title_back(&private::title(cx, Record::Event, self.id, s.event));
        let Some(t) = cx.sys.times(self.id) else { return Nav::Stay };
        let [title, place, notes] = &mut self.edits;
        if let Some(buf) = cx.sys.text(Field::EventTitle, self.id) {
            ui.autofocus().field(Rect::new(8, 30, 224, 28), title, buf, s.new_event);
        }
        let mut nav = Nav::Stay;
        if pop_row(ui, 64, s.event_rows[0], &s.day(t.day)) {
            nav = Nav::Go(Id::PickDay, t.day.cast_unsigned());
        }
        if pop_row(ui, 92, s.event_rows[1], &range(cx, &t)) {
            nav = Nav::Go(Id::PickTime, time_range(&t));
        }
        if pop_row(ui, 120, s.event_rows[2], &s.repeat(t.repeat, t.day)) {
            choose(cx, REPEAT, &s.repeats[..=Repeat::ALL.len()], Some(t.repeat.line()));
        }
        let mut alarms = s.alarm_text(t.alarms.as_slice());
        if UI.width(&alarms) > 150 {
            alarms = text!("{} {}", t.alarms.as_slice().len(), s.alarms_word);
        }
        if pop_row(ui, 148, s.event_rows[3], &alarms) {
            let mut m = Menu::new();
            m.choice(s.no_alarm, ALARM, t.alarms.as_slice().is_empty());
            for (minutes, i) in leads(s, &t).into_iter().zip(ALARM + 1..) {
                m.choice(&s.alarm_text(&[minutes]), i, t.alarms.as_slice().contains(&minutes));
            }
            cx.choose(m);
        }
        ui.c.label(8, 184, 58, s.event_rows[4], &SMALL_BOLD, Ink::Black);
        if let Some(buf) = cx.sys.text(Field::EventPlace, self.id) {
            ui.field(Rect::new(70, 176, 162, 24), place, buf, "");
        }
        ui.c.dots(8, 202, 224, Ink::Black);
        ui.c.label(8, 212, 58, s.event_rows[5], &SMALL_BOLD, Ink::Black);
        if let Some(buf) = cx.sys.text(Field::EventNotes, self.id) {
            ui.page(notes_area(204), notes, buf, &NOTES);
        }
        let mut bar = ui.bar();
        if bar.left(s.done) {
            return Nav::Back;
        }
        if bar.left(Button::only(&icons::TRASH, s.delete)) {
            self.ask_delete(cx);
        }
        if cx.planned() {
            _ = bar.right(Button::new(s.send).icon(&icons::SHARE));
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        m.item(cx.s.new_event, 'N', 0).item(cx.s.delete_event_dots, 'T', 1);
        m.group().item(cx.s.category, 'K', 2).item(cx.s.private, 'P', 3);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let s = cx.s;
        if private::is_shut(cx, Record::Event, self.id) && matches!(m, Message::Command(_)) {
            return Nav::Go(Id::Pin, what::NOTES);
        }
        match m {
            Message::Command(0) => {
                let t = cx.sys.times(self.id).unwrap_or_default();
                let id = cx.sys.add(Record::Event, Moment { day: t.day, minute: t.to.min(1380) });
                return Nav::Replace(Id::EventEdit, id);
            }
            Message::Command(2) => {
                let on = cx.sys.category_of(Record::Event, self.id);
                categories::choose(cx, Record::Event, CATEGORY, s.none, on);
            }
            Message::Command(3) => return private::switch(cx, Record::Event, self.id),
            Message::Command(_) => self.ask_delete(cx),
            Message::Confirmed(id) if id == self.id => {
                cx.sys.trash(Record::Event, id);
                cx.toast_undo(s.event_deleted, Gone::Record(Record::Event, id));
                return Nav::Back;
            }
            Message::Reply(Reply::Day(day)) => self.change(cx, |t| t.move_to(day)),
            Message::Reply(Reply::Time { from, to, all_day }) => {
                self.change(cx, |t| (t.from, t.to, t.all_day) = (from, end_of(t, from, to, all_day), all_day));
            }
            Message::Chosen(c) if c >= CATEGORY => match categories::chosen(Record::Event, CATEGORY, c) {
                Ok(i) => cx.sys.set_category(Record::Event, self.id, i),
                Err(nav) => return nav,
            },
            Message::Chosen(c) if c >= ALARM => {
                // One more, or one less.
                let (mut room, mut more, mut at) = (true, false, None);
                self.change(cx, |t| {
                    let before = t.alarms.as_slice().len();
                    match (c - ALARM).checked_sub(1) {
                        Some(i) => {
                            if let Some(lead) = leads(s, t).get(usize::from(i)) {
                                room = t.alarms.toggle(*lead);
                                at = (!t.all_day && t.repeat == Repeat::Never).then(|| before_by(t, *lead));
                            }
                        }
                        None => t.alarms = Leads::default(),
                    }
                    more = t.alarms.as_slice().len() > before;
                });
                if !room {
                    cx.toast(s.many_alarms);
                } else if more {
                    match at {
                        Some(at) => cx.alarm_is_set_for(at),
                        None => cx.alarm_is_set(),
                    }
                }
            }
            Message::Chosen(c) => {
                if let Some(r) = Repeat::ALL.get(usize::from(c - REPEAT)) {
                    self.change(cx, |t| t.set_repeat(*r));
                } else {
                    // The page changes a rule; here is one to begin with.
                    self.change(cx, |t| {
                        if t.repeat.cycle().is_none() {
                            t.set_repeat(Repeat::Weekly);
                        }
                    });
                    return Nav::Go(Id::EventRepeat, self.id);
                }
            }
            m => return private::answer(m).unwrap_or(Nav::Stay),
        }
        Nav::Stay
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        if cx.sys.is_private(Record::Event, self.id) == Some(true) {
            return Str::new();
        }
        title_of(cx, Field::EventTitle, self.id, cx.s.new_event).as_str().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_at_one_time_stand_beside_each_other() {
        let lanes = |e: &[(i32, i32)]| side_by_side(e.iter().copied()).map(|l| (l.n, l.of));
        // One after the other: each has the whole width.
        assert_eq!(lanes(&[(0, 60), (60, 90), (100, 130)])[..4], [(0, 1), (0, 1), (0, 1), (0, 0)]);
        // The third touches only the second, but its place depends on the first.
        let l = lanes(&[(0, 60), (30, 120), (60, 90), (120, 150)]);
        assert_eq!(l[..4], [(0, 2), (1, 2), (0, 2), (0, 1)]);
        // More than there are lanes, and one that lasts longer than those over it.
        let l = lanes(&[(0, 600), (0, 600), (0, 600), (10, 40), (50, 80), (590, 700), (650, 660), (700, 710)]);
        assert_eq!(l[..8], [(0, 3), (1, 3), (2, 3), (2, 3), (2, 3), (2, 3), (0, 3), (0, 1)]);
        assert_eq!(lanes(&[(0, 60); 100])[BESIDE - 1], (2, 3));
    }
}
