//! `22d-repeat`: a rule of the owner's own, for an event or a task. What is
//! changed here holds at once, as on the page before.

use super::Id;
use super::calendar::title_of;
use super::parts::{choose, pop_row};
use super::pick::week_letters;
use super::private;
use crate::screen::{Cx, Message, Nav, Reply, Screen};
use crate::services::{
    Cycle, DateTime, Day, Field, MOST_CYCLES, MOST_TIMES, Moment, Pref, Record, Spot, Unit, Until, place_in_month,
};
use hand_ui::font::{SMALL, SMALL_BOLD, UI_BOLD};
use hand_ui::{BAR_TOP, Button, Edit, Ink, Rect, Str, Ui, text};

const UNIT: u16 = 0;
const SPOT: u16 = 8;
const ENDS: u16 = 16;

/// So many times, until the owner says how many.
const TIMES: u16 = 10;

/// Argument: the record.
pub struct Page<const TASK: bool> {
    id: u32,
    /// How many days or weeks, and how many times.
    texts: [Str<4>; 2],
    edits: [Edit; 2],
}

pub type EventRepeat = Page<false>;
pub type TaskRepeat = Page<true>;

impl<const TASK: bool> Default for Page<TASK> {
    fn default() -> Self {
        Self { id: 0, texts: Default::default(), edits: Default::default() }
    }
}

impl<const TASK: bool> Page<TASK> {
    const KIND: Record = if TASK { Record::Task } else { Record::Event };

    /// The rule, and the day on which it begins.
    fn now(&self, cx: &Cx<'_>) -> Option<(Cycle, Day)> {
        let (repeat, day) = if TASK {
            let t = cx.sys.task(self.id)?;
            (t.repeat, t.due?)
        } else {
            let t = cx.sys.times(self.id)?;
            (t.repeat, t.day)
        };
        Some((repeat.cycle()?, day))
    }

    fn change(&self, cx: &mut Cx<'_>, f: impl FnOnce(&mut Cycle, Day)) {
        let Some((mut c, day)) = self.now(cx) else { return };
        let before = c;
        f(&mut c, day);
        let repeat = c.repeat(day);
        if c == before {
            return;
        }
        if TASK {
            if let Some(mut t) = cx.sys.task(self.id) {
                (t.repeat, t.due) = (repeat, Some(repeat.first(day)));
                cx.sys.set_task(self.id, &t);
            }
        } else if let Some(mut t) = cx.sys.times(self.id) {
            t.set_repeat(repeat);
            cx.sys.set_times(self.id, t);
        }
    }

    fn fill_in(&mut self, cx: &Cx<'_>) {
        let Some((c, _)) = self.now(cx) else { return };
        let times = if let Until::Times(n) = c.until { n } else { TIMES };
        self.texts = [text!("{}", c.every), text!("{times}")];
        for (e, t) in self.edits.iter_mut().zip(&self.texts) {
            e.select_all(t);
        }
    }

    /// A field for a number; `true` after a change.
    fn number(&mut self, ui: &mut Ui<'_>, y: i32, label: &str, i: usize) -> bool {
        ui.c.label(8, y + 8, 58, label, &SMALL_BOLD, Ink::Black);
        let used = ui.number_field(Rect::new(70, y, 48, 24), &mut self.edits[i], &mut self.texts[i], "1");
        ui.c.dots(8, y + 26, 224, Ink::Black);
        used
    }

    /// What is in the field. Nothing is once.
    fn read(&self, i: usize, most: u16) -> u16 {
        self.texts[i].parse().unwrap_or(1).clamp(1, most)
    }
}

/// The places that a day has in its month: its date, and the fourth or the last
/// of its weekday.
fn spots(day: Day) -> impl Iterator<Item = Spot> {
    let (n, last) = place_in_month(day);
    [(Spot::Date, true), (Spot::Nth, n < 5), (Spot::Last, last)].into_iter().filter(|s| s.1).map(|s| s.0)
}

impl<const TASK: bool> Screen for Page<TASK> {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.id = arg;
        self.fill_in(cx);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        if private::is_shut(cx, Self::KIND, self.id) {
            return private::shut_page(ui, cx);
        }
        ui.title_back(s.repeat_head);
        let Some((c, day)) = self.now(cx) else { return Nav::Stay };
        ui.autofocus();
        if self.number(ui, 32, s.repeat_rows[0], 0) {
            let every = self.read(0, MOST_CYCLES);
            self.change(cx, |c, _| c.every = every);
        }
        if ui.wide_popup(130, 40, 102, s.repeat_units[c.unit as usize][usize::from(c.every != 1)]) {
            choose(cx, UNIT, s.repeat_units.map(|u| u[1]), Some(c.unit as usize));
        }
        let mut y = 62;
        match c.unit {
            Unit::Day => {}
            Unit::Week => {
                // As the calendar has them.
                let first = if cx.sys.pref(Pref::WeekStart) != 0 { 6 } else { 0 };
                for (i, letter) in week_letters(cx).into_iter().enumerate() {
                    let bit = 1 << ((i + first) % 7);
                    let on = c.on(day) & bit != 0;
                    let at = Rect::new(8 + 32 * i as i32, y, 30, 24);
                    if ui.button(at, Button::new(letter).on(on)) {
                        // One of them at least.
                        self.change(cx, |c, day| match c.on(day) ^ bit {
                            0 => {}
                            days => c.days = days,
                        });
                    }
                }
                ui.c.dots(8, y + 28, 224, Ink::Black);
                y += 32;
            }
            Unit::Month | Unit::Year => {
                if pop_row(ui, y, s.repeat_rows[1], &s.spot(c.unit, c.spot, day)) {
                    let on = spots(day).position(|x| x == c.spot);
                    choose(cx, SPOT, spots(day).map(|x| s.spot(c.unit, x, day)), on);
                }
                y += 28;
            }
        }
        let on = match c.until {
            Until::Never => 0,
            Until::Day(_) => 1,
            Until::Times(_) => 2,
        };
        let ends = if let Until::Day(d) = c.until { s.day_year(d) } else { s.repeat_ends_short[on].into() };
        if pop_row(ui, y, s.repeat_rows[2], &ends) {
            choose(cx, ENDS, s.repeat_ends, Some(on));
        }
        y += 28;
        if on == 2 {
            if self.number(ui, y + 2, s.repeat_rows[3], 1) {
                let n = self.read(1, MOST_TIMES);
                self.change(cx, |c, _| c.until = Until::Times(n));
            }
            y += 30;
        }
        // All of it once more, as the page before says it.
        y = ui.c.prose((8, y + 16), 224, 16, &s.repeat(c.repeat(day), day), &UI_BOLD, Ink::Black, BAR_TOP - 48);
        let begins = text!("{} {}.", s.repeat_begins, s.day(day)) as Str<48>;
        y = ui.c.prose((8, y + 4), 224, 13, &begins, &SMALL, Ink::Black, BAR_TOP - 30);
        let date = DateTime::at(Moment { day, minute: 0 }).day;
        if c.spot == Spot::Date && date > if c.unit == Unit::Month { 28 } else { 99 } {
            ui.c.prose((8, y + 4), 224, 13, s.repeat_short, &SMALL, Ink::Black, BAR_TOP);
        }
        if ui.bar().left(s.done) { Nav::Back } else { Nav::Stay }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let Some((c, day)) = self.now(cx) else { return private::answer(m).unwrap_or(Nav::Stay) };
        match m {
            Message::Chosen(i) if i >= ENDS => match i - ENDS {
                0 => self.change(cx, |c, _| c.until = Until::Never),
                1 => {
                    let d = if let Until::Day(d) = c.until { d } else { day.saturating_add(30) };
                    return Nav::Go(Id::PickDay, d.cast_unsigned());
                }
                _ => {
                    let n = self.read(1, MOST_TIMES);
                    self.change(cx, |c, _| c.until = Until::Times(n));
                }
            },
            Message::Chosen(i) if i >= SPOT => {
                if let Some(spot) = spots(day).nth(usize::from(i - SPOT)) {
                    self.change(cx, |c, _| c.spot = spot);
                }
            }
            Message::Chosen(i) => {
                let units = [Unit::Day, Unit::Week, Unit::Month, Unit::Year];
                if let Some(unit) = units.get(usize::from(i - UNIT)) {
                    self.change(cx, |c, _| c.unit = *unit);
                }
            }
            // It would be on no day at all.
            Message::Reply(Reply::Day(d)) if d < day => cx.toast(cx.s.ends_too_early),
            Message::Reply(Reply::Day(d)) => self.change(cx, |c, _| c.until = Until::Day(d)),
            _ => {}
        }
        Nav::Stay
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        if cx.sys.is_private(Self::KIND, self.id) == Some(true) {
            return Str::new();
        }
        let (field, empty) = if TASK { (Field::TaskTitle, cx.s.new_task) } else { (Field::EventTitle, cx.s.new_event) };
        title_of(cx, field, self.id, empty).as_str().into()
    }
}
