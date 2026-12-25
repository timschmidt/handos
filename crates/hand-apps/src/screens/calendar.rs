//! `20-calendar-day`: a week strip and the hours of one day.

use crate::screen::{Cx, Nav, Resume, Screen};
use crate::services::DateTime;
use hand_ui::font::{SMALL, SMALL_BOLD, UI_BOLD};
use hand_ui::{CONTENT, Dir, Fill, Ink, Key, Rect, Str, Ui, text};

#[derive(Default)]
pub struct Calendar {
    /// Days from today.
    day: i32,
}

/// Pixels per hour.
const HOUR: i32 = 28;
const FIRST_HOUR: i32 = 9;

fn days_in(year: u16, month: u8) -> u8 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The day `n` days after `t`.
fn plus(mut t: DateTime, n: i32) -> DateTime {
    for _ in 0..n.unsigned_abs().min(400) {
        if n > 0 {
            t.day += 1;
            if t.day > days_in(t.year, t.month) {
                (t.day, t.month) = (1, t.month + 1);
            }
            if t.month > 12 {
                (t.month, t.year) = (1, t.year.saturating_add(1));
            }
        } else {
            if t.day <= 1 {
                (t.month, t.year) = if t.month <= 1 { (12, t.year.saturating_sub(1)) } else { (t.month - 1, t.year) };
                t.day = days_in(t.year, t.month) + 1;
            }
            t.day -= 1;
        }
    }
    t.weekday = (i32::from(t.weekday) + n).rem_euclid(7) as u8;
    t
}

impl Screen for Calendar {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, now) = (cx.s, cx.sys.now());
        let date = plus(now, self.day);
        ui.title(&s.short_date(&date));
        for i in 0..7 {
            let offset = self.day + i - i32::from(date.weekday);
            let (x, y) = (8 + i * 32, CONTENT.y);
            let r = Rect::new(x, y, 32, 34);
            if ui.touched(r).clicked {
                self.day = offset;
            }
            let ink = if offset == self.day { Ink::White } else { Ink::Black };
            if offset == self.day {
                ui.c.round(Rect::new(x, y + 4, 32, 26), 4, Ink::Black);
            }
            let letter = s.weekday_letters.get(i as usize).copied().unwrap_or("");
            ui.c.text_centre(x + 16, y + 7, letter, &SMALL, ink);
            let day: Str<4> = text!("{}", plus(now, offset).day);
            ui.c.text_centre(x + 16, y + 18, &day, &SMALL_BOLD, ink);
            if offset != self.day && cx.sys.event(offset, 0).is_some() {
                ui.c.fill(Rect::new(x + 14, y + 30, 4, 2), Ink::Black);
            }
        }
        let y0 = CONTENT.y + 36;
        ui.c.hline(0, y0 - 1, CONTENT.w);
        let at = |minutes: i32| y0 + ((minutes - 60 * FIRST_HOUR) * HOUR + 30).div_euclid(60);
        for i in 0..8 {
            let y = y0 + i * HOUR;
            ui.c.text(6, y + 4, &text!("{:02}:00", FIRST_HOUR + i) as &Str<8>, &SMALL, Ink::Black);
            ui.c.dots(40, y, 196, Ink::Black);
        }
        let hours = Rect::new(0, y0, CONTENT.w, CONTENT.bottom() - y0);
        ui.clipped(hours, |ui| {
            for e in (0..).map_while(|i| cx.sys.event(self.day, i)) {
                let (y, h) = (at(e.from.into()), at(e.to.into()) - at(e.from.into()));
                ui.c.fill(Rect::new(40, y, 196, h), Ink::White);
                ui.c.round_frame(Rect::new(40, y + 1, 196, h - 1), 3, 1, Ink::Black);
                ui.c.pattern(Rect::new(41, y + 2, 5, h - 3), Fill::P50);
                ui.c.fill(Rect::new(46, y + 1, 1, h - 1), Ink::Black);
                ui.c.text_fit(52, y + 6, 178, &e.title, &UI_BOLD, Ink::Black);
                let sep = if e.place.is_empty() || e.note.is_empty() { "" } else { " · " };
                let second: Str<80> = text!("{}{sep}{}", e.place, e.note);
                ui.c.text_fit(52, y + 20, 178, &second, &SMALL, Ink::Black);
            }
            if self.day == 0 {
                let y = at(now.minutes());
                ui.c.fill(Rect::new(36, y, 204, 2), Ink::Black);
                ui.c.disc(Rect::new(32, y - 3, 8, 8), Ink::Black);
            }
        });
        match ui.swipe(CONTENT) {
            Some(Dir::Left) => self.day += 1,
            Some(Dir::Right) => self.day -= 1,
            _ => {}
        }
        if ui.key(Key::Right) {
            self.day += 1;
        } else if ui.key(Key::Left) {
            self.day -= 1;
        }
        let mut bar = ui.bar();
        if bar.left(s.new) {
            cx.toast(s.not_yet);
        }
        if bar.left(s.today) {
            self.day = 0;
        }
        if bar.pop(s.day) {
            cx.toast(s.not_yet);
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        Resume([self.day.cast_unsigned(), 0, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.day = r.0[0].cast_signed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_count_across_months_and_leap_years() {
        let t = DateTime { year: 2027, month: 12, day: 30, weekday: 3, ..DateTime::default() };
        let u = plus(t, 61);
        assert_eq!((u.year, u.month, u.day, u.weekday), (2028, 2, 29, 1));
        assert_eq!(plus(u, -61), t);
        assert_eq!(plus(plus(u, 1), -1), u);
    }
}
