//! Sheets that answer with a day (`22b`) or a time (`22c`).

use crate::screen::{Cx, Nav, Reply, Screen};
use crate::services::{DateTime, Day, Moment, Pref, Times, day_number, weekday};
use crate::strings::clock;
use hand_ui::font::{SMALL, SMALL_BOLD, UI, UI_BOLD};
use hand_ui::{Button, Dialog, Edit, Ink, Key, Rect, Str, Ui, draw_check, icons, text};

/// The first of a month, `by` months from the one that `day` is in.
pub fn month_start(day: Day, by: i32) -> Day {
    let t = DateTime::at(Moment { day, minute: 0 });
    let months = i32::from(t.year) * 12 + i32::from(t.month) - 1 + by;
    day_number(months.div_euclid(12), (months.rem_euclid(12) + 1) as u8, 1)
}

/// The same day of another month, or its last.
pub fn month_away(day: Day, by: i32) -> Day {
    let in_month = day - month_start(day, 0);
    (month_start(day, by) + in_month).min(month_start(day, by + 1) - 1)
}

/// Columns between the week's first day and the month's first.
pub fn lead(cx: &Cx<'_>, first: Day) -> i32 {
    let sunday = cx.sys.pref(Pref::WeekStart) != 0;
    (i32::from(weekday(first)) + i32::from(sunday)) % 7
}

/// The letters over the columns.
pub fn week_letters(cx: &Cx<'_>) -> [&'static str; 7] {
    let mut l = cx.s.weekday_letters;
    if cx.sys.pref(Pref::WeekStart) != 0 {
        l.rotate_right(1);
    }
    l
}

/// Moves a day by the arrow keys: true when one was used.
pub fn walk(ui: &mut Ui<'_>, day: &mut Day) -> bool {
    for (k, by) in [(Key::Left, -1), (Key::Right, 1), (Key::Up, -7), (Key::Down, 7)] {
        if ui.key(k) {
            *day = day.saturating_add(by);
            return true;
        }
    }
    false
}

/// No year, and none at all is an answer.
const EACH_YEAR: u32 = 1 << 24;

/// A leap year, so that 29 February is there.
fn in_leap_year(day: Day) -> Day {
    let t = DateTime::at(Moment { day, minute: 0 });
    day_number(2024, t.month, t.day)
}

/// The argument of [`PickDay`] for a day of each year.
pub fn each_year(day: Day) -> u32 {
    EACH_YEAR | in_leap_year(day).cast_unsigned()
}

/// Argument: the day to start from.
#[derive(Default)]
pub struct PickDay {
    day: Day,
    each_year: bool,
}

impl Screen for PickDay {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        // Within the years that a date can have.
        self.each_year = arg & EACH_YEAR != 0;
        self.day = (arg & !EACH_YEAR).cast_signed().clamp(0, 200_000);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        // The arrows walk through the days, not to the buttons.
        walk(ui, &mut self.day);
        if self.each_year {
            self.day = in_leap_year(self.day);
        }
        let d = Dialog { head: s.choose_day, room: 156, ..Dialog::default() };
        let first = match cx.sys.knows_time() {
            _ if self.each_year => Button::new(s.none),
            true => Button::new(s.today),
            false => Button::new(s.today).disabled(s.no_time_why),
        };
        let buttons = [first, Button::new(s.cancel), Button::new(s.use_day).enter()];
        let used = ui.dialog(&d, &buttons, |ui, r| {
            for (im, x, by) in [(&icons::BACK, r.x + 12, -1), (&icons::FORWARD, r.right() - 28, 1)] {
                ui.c.image(x, r.y - 4, im, Ink::Black);
                if ui.touched(Rect::new(x - 9, r.y - 10, 34, 26)).clicked {
                    self.day = month_away(self.day, by);
                }
            }
            let first = month_start(self.day, 0);
            let t = DateTime::at(Moment { day: first, minute: 0 });
            let name = if self.each_year { s.months[usize::from(t.month - 1) % 12].into() } else { s.month(&t) };
            ui.c.label_centre(r.x + r.w / 2, r.y, 150, &name, &UI_BOLD, Ink::Black);
            // Without a year there are no days of the week.
            for (i, l) in week_letters(cx).iter().enumerate().filter(|_| !self.each_year) {
                ui.c.label_centre(r.x + 24 + i as i32 * 28, r.y + 18, 27, l, &SMALL_BOLD, Ink::Black);
            }
            let lead = if self.each_year { 0 } else { lead(cx, first) };
            for i in 0..month_start(first, 1) - first {
                let (x, y) = (r.x + 10 + (lead + i) % 7 * 28, r.y + 30 + (lead + i) / 7 * 20);
                if ui.touched(Rect::new(x, y - 1, 28, 20)).clicked {
                    self.day = first + i;
                }
                let on = first + i == self.day;
                if on {
                    ui.c.round(Rect::new(x + 2, y, 24, 18), 4, Ink::Black);
                }
                let (font, ink) = if on { (&UI_BOLD, Ink::White) } else { (&UI, Ink::Black) };
                ui.c.label_centre(x + 14, y + 5, 23, &text!("{}", i + 1) as &Str<4>, font, ink);
            }
        });
        match used {
            Some(0) if self.each_year => return Nav::Reply(Reply::NoDay),
            Some(0) => self.day = cx.first_day(),
            Some(1) => return Nav::Back,
            Some(_) => return Nav::Reply(Reply::Day(self.day)),
            None if ui.key(Key::Backspace) => return Nav::Back,
            None => {}
        }
        Nav::Stay
    }

    fn is_sheet(&self) -> bool {
        true
    }
}

const ONE: u32 = 1 << 23;
const ALL_DAY: u32 = 1 << 22;
/// Minutes, and no time of day.
const LENGTH: u32 = 1 << 24;
/// Where the days of an all-day event begin, less one.
const DAYS: u32 = 25;

/// The argument of [`PickTime`] for a single time.
pub fn one_time(minute: u16) -> u32 {
    ONE | u32::from(minute)
}

/// The same for how long a timer runs; the answer is a [`Reply::Time`] too.
pub fn a_length(minutes: u16) -> u32 {
    ONE | LENGTH | u32::from(minutes)
}

/// The same for a start and an end, which may be on a later day.
pub fn time_range(t: &Times) -> u32 {
    let days = if t.all_day { ALL_DAY | u32::from((t.days() - 1).min(Times::DAYS - 1)) << DAYS } else { 0 };
    u32::from(t.from % 1440) | u32::from(t.to % 1440) << 11 | days
}

/// Reads "9", "930", "9:30", "21.05" as minutes since midnight.
fn read_time(s: &str) -> Option<u16> {
    let mut digits: Str<4> = Str::new();
    let mut colon = None;
    for c in s.trim().chars() {
        match c {
            '0'..='9' if digits.len() < 4 => digits.push(c),
            ':' | '.' | ',' if colon.is_none() && !digits.is_empty() => colon = Some(digits.len()),
            _ => return None,
        }
    }
    let split = colon.unwrap_or(if digits.len() <= 2 { digits.len() } else { digits.len() - 2 });
    let (h, m) = digits.split_at_checked(split)?;
    let m = if m.is_empty() { 0 } else { m.parse::<u16>().ok()? };
    let h: u16 = h.parse().ok()?;
    ((h < 24 && m < 60) || (h, m) == (24, 0)).then_some(h * 60 + m)
}

/// Reads "45" as minutes, and "1:30" as hours and minutes; a day at most.
fn read_length(s: &str) -> Option<u16> {
    let s = s.trim();
    let all = match s.split_once([':', '.', ',']) {
        Some((h, m)) => h.parse::<u16>().ok()?.checked_mul(60)?.checked_add(m.parse().ok().filter(|m| *m < 60)?)?,
        None => s.parse().ok()?,
    };
    (1..=1440).contains(&all).then_some(all)
}

/// From the first to the second. An end before the start is on the next day.
fn length(times: [Option<u16>; 2]) -> u16 {
    let [Some(a), Some(b)] = times else { return 0 };
    (b + 1440 - a) % 1440
}

/// Argument: from [`one_time`] or [`time_range`].
#[derive(Default)]
pub struct PickTime {
    one: bool,
    length: bool,
    all_day: bool,
    /// Minutes between the two: the end follows the start.
    long: u16,
    /// The start, the end, and the days of one that is all day.
    text: [Str<8>; 3],
    edit: [Edit; 3],
}

impl PickTime {
    /// In place of the start and the end.
    fn days(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, r: Rect) {
        ui.c.label(r.x + 14, r.y + 6, 50, cx.s.day_count, &UI_BOLD, Ink::Black);
        let field = Rect::new(r.x + 70, r.y - 2, 72, 26);
        ui.autofocus().number_field(field, &mut self.edit[2], &mut self.text[2], "");
    }

    fn length_view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let d = Dialog { head: s.timer_word, room: 46, ..Dialog::default() };
        let used = ui.dialog(&d, &[Button::new(s.cancel), Button::new(s.start).enter()], |ui, r| {
            ui.c.label(r.x + 14, r.y + 6, 64, s.minutes_word, &UI_BOLD, Ink::Black);
            let field = Rect::new(r.x + 80, r.y - 2, 72, 26);
            ui.autofocus().number_field(field, &mut self.edit[0], &mut self.text[0], "");
            ui.c.label(r.x + 14, r.y + 34, 232 - (r.x + 14), s.length_note, &SMALL, Ink::Black);
        });
        match (used, read_length(&self.text[0])) {
            (Some(1), Some(from)) => Nav::Reply(Reply::Time { from, to: from, all_day: false }),
            (Some(1), None) => {
                cx.toast(s.bad_length);
                Nav::Stay
            }
            (Some(_), _) => Nav::Back,
            (None, _) if ui.key(Key::Backspace) => Nav::Back,
            _ => Nav::Stay,
        }
    }
}

impl Screen for PickTime {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        (self.one, self.all_day, self.length) = (arg & ONE != 0, arg & ALL_DAY != 0, arg & LENGTH != 0);
        if self.length {
            self.text[0] = text!("{}", arg & 0x7FF);
            self.edit[0].select_all(&self.text[0]);
            return;
        }
        self.text[2] = text!("{}", (arg >> DAYS) + 1);
        for (i, t) in self.text.iter_mut().enumerate() {
            if i < 2 {
                *t = clock((arg >> (11 * i) & 0x7FF) as u16 % 1440);
            }
            self.edit[i].select_all(t);
        }
        self.long = length([read_time(&self.text[0]), read_time(&self.text[1])]);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        if self.length {
            return self.length_view(ui, cx);
        }
        let s = cx.s;
        let times = [read_time(&self.text[0]), read_time(&self.text[1])];
        let d = Dialog { head: s.time_word, room: if self.one { 24 } else { 84 }, ..Dialog::default() };
        let used = ui.dialog(&d, &[Button::new(s.cancel), Button::new(s.use_day).enter()], |ui, r| {
            let fields = if self.one { 1 } else { 2 };
            if self.all_day {
                self.days(ui, cx, r);
            }
            let fields = if self.all_day { 0 } else { fields };
            for (i, name) in [s.from, s.to].iter().enumerate().take(fields) {
                let y = r.y + i as i32 * 32;
                ui.c.label(
                    r.x + 14,
                    y + 6,
                    232 - (r.x + 14),
                    if self.one { s.time_word } else { name },
                    &UI_BOLD,
                    Ink::Black,
                );
                if i == 0 {
                    ui.autofocus();
                }
                let field = Rect::new(r.x + 70, y - 2, 72, 26);
                if !ui.number_field(field, &mut self.edit[i], &mut self.text[i], "") {
                    continue;
                }
                match (i, read_time(&self.text[0])) {
                    (0, Some(from)) => {
                        self.text[1] = clock((from + self.long) % 1440);
                        self.edit[1].select_all(&self.text[1]);
                    }
                    (0, None) => {}
                    (_, from) => self.long = length([from, read_time(&self.text[1])]),
                }
            }
            if self.one {
                return;
            }
            if !self.all_day
                && let [Some(_), Some(_)] = times
            {
                let long = length(times);
                ui.c.label_right(r.right() - 14, r.y + 7, 60, &s.duration(long.into()), &SMALL, Ink::Black);
                if times[1] < times[0] {
                    ui.c.label_right(r.right() - 14, r.y + 39, 60, s.on_next_day, &SMALL, Ink::Black);
                }
            }
            let hit = ui.target(Rect::new(r.x + 12, r.y + 60, 100, 21));
            draw_check(&mut ui.c, r.x + 14, r.y + 64, self.all_day, Ink::Black);
            ui.c.label(r.x + 36, r.y + 66, 232 - (r.x + 36), s.all_day, &UI, Ink::Black);
            if hit.focused && ui.focus_shown() {
                ui.c.round_frame(Rect::new(r.x + 10, r.y + 60, 84, 21), 4, 1, Ink::Black);
            }
            if hit.clicked || (hit.focused && ui.key(Key::Char(' '))) {
                self.all_day = !self.all_day;
            }
        });
        let days = self.text[2].trim().parse().ok().filter(|d| (1..=Times::DAYS).contains(d));
        match (used, times) {
            (Some(1), [Some(from), Some(to)]) if self.all_day => match days {
                Some(d) => Nav::Reply(Reply::Time { from, to: to % 1440 + 1440 * (d - 1), all_day: true }),
                None => {
                    cx.toast(s.bad_days);
                    Nav::Stay
                }
            },
            (Some(1), [Some(from), to]) if self.one || to.is_some() => {
                Nav::Reply(Reply::Time { from, to: to.unwrap_or(from), all_day: self.all_day })
            }
            (Some(1), _) => {
                cx.toast(s.bad_time);
                Nav::Stay
            }
            (Some(_), _) => Nav::Back,
            (None, _) if ui.key(Key::Backspace) => Nav::Back,
            _ => Nav::Stay,
        }
    }

    fn is_sheet(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_as_they_are_typed() {
        let t = |h: u16, m: u16| Some(h * 60 + m);
        for (s, want) in [
            ("9", t(9, 0)),
            ("930", t(9, 30)),
            ("0930", t(9, 30)),
            ("9:30", t(9, 30)),
            ("21.05", t(21, 5)),
            ("9:5", t(9, 5)),
            ("24", t(24, 0)),
            ("2400", t(24, 0)),
            ("2401", None),
            ("25", None),
            ("960", None),
            (":30", None),
            ("", None),
            ("12345", None),
            ("9-30", None),
        ] {
            assert_eq!(read_time(s), want, "{s}");
        }
    }

    #[test]
    fn lengths_are_minutes_unless_there_is_a_colon() {
        for (s, want) in [
            ("7", Some(7)),
            ("90", Some(90)),
            ("1:30", Some(90)),
            ("0.5", Some(5)),
            ("24:00", Some(1440)),
            ("1440", Some(1440)),
            ("1441", None),
            ("24:01", None),
            ("1:60", None),
            ("1:", None),
            ("0", None),
            ("0:00", None),
            ("", None),
            ("99999", None),
            ("1100:30", None),
            ("-5", None),
        ] {
            assert_eq!(read_length(s), want, "{s}");
        }
    }

    #[test]
    fn a_month_away_stays_in_the_month() {
        let d = |y, m, d| day_number(y, m, d);
        assert_eq!(month_away(d(2027, 1, 31), 1), d(2027, 2, 28));
        assert_eq!(month_away(d(2028, 3, 31), -1), d(2028, 2, 29));
        assert_eq!(month_away(d(2026, 12, 24), 1), d(2027, 1, 24));
        assert_eq!(month_start(d(2026, 1, 9), -1), d(2025, 12, 1));
    }
}
