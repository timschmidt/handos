//! The calendar: `20` a day, `21` a month, `28` the agenda, `22` editing.

use super::Id;
use super::parts::{choose, pop_row};
use super::pick::{lead, month_away, month_start, time_range, walk, week_letters};
use crate::screen::{Cx, Message, Nav, Question, Reply, Resume, Screen};
use crate::services::{DateTime, Day, Event, Field, Leads, Moment, Record, Repeat, Times, weekday};
use crate::strings::Strings;
use hand_ui::font::{SMALL, SMALL_BOLD, UI, UI_BOLD};
use hand_ui::tokens::layout::ROW_COMPACT;
use hand_ui::{BAR_TOP, Button, CONTENT, Dir, Edit, Fill, Gesture, Ink, Key, Menu, Page, Rect, Str, Ui, icons, text};

const DAY: u32 = 0;
const MONTH: u32 = 1;

/// Pixels per hour.
const HOUR: i32 = 28;
/// Hours that fit.
const HOURS: i32 = 8;

mod command {
    pub const NEW: u16 = 0;
    pub const TODAY: u16 = 1;
    /// The three views follow.
    pub const VIEW: u16 = 10;
    /// What to do with an event that repeats.
    pub const SERIES: u16 = 20;
    pub const ONE: u16 = 21;
    pub const LEAVE_OUT: u16 = 22;
}

/// Argument: a day, or 0 for today.
#[derive(Default)]
pub struct Calendar {
    view: u32,
    day: Day,
    /// The first hour shown; by itself until it is scrolled.
    hour: Option<i32>,
    /// The chosen line of the agenda.
    line: usize,
    /// The repeating event that is asked about, and its day.
    asked: (u32, Day),
}

impl Calendar {
    fn go_to(&mut self, day: Day) {
        (self.day, self.hour, self.line) = (day.clamp(0, 200_000), None, 0);
    }

    fn go_to_today(&mut self, cx: &mut Cx<'_>) {
        if !cx.sys.knows_time() {
            cx.toast(cx.s.no_time_why);
        }
        self.go_to(cx.first_day());
    }

    fn new_event(&self, cx: &mut Cx<'_>) -> Nav {
        // The next full hour today, else the morning.
        let now = cx.sys.now();
        let hour = if self.day == now.moment().day { (u16::from(now.hour) + 1).min(23) } else { 9 };
        Nav::Go(Id::EventEdit, cx.sys.add(Record::Event, Moment { day: self.day, minute: 60 * hour }))
    }

    /// Of one that repeats, asks which to open.
    fn open_event(&mut self, cx: &mut Cx<'_>, e: Option<(Event, Day)>) -> Nav {
        let Some((e, day)) = e else { return Nav::Stay };
        if !e.repeats {
            return Nav::Go(Id::EventEdit, e.id);
        }
        self.asked = (e.id, day);
        let s = cx.s;
        let on = |word| -> Str<48> { text!("{word} {}", s.day(day)) };
        choose(cx, command::SERIES, [s.series.into(), on(s.only_this), on(s.leave_out)], None);
        Nav::Stay
    }

    fn day_view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let now = cx.sys.now();
        let (today, day) = (now.moment().day, self.day);
        let start = day - lead(cx, day);
        let letters = week_letters(cx);
        for i in 0..7 {
            let (x, y, d) = (8 + i * 32, CONTENT.y, start + i);
            if ui.touched(Rect::new(x, y, 32, 34)).clicked {
                self.go_to(d);
            }
            let ink = if d == day { Ink::White } else { Ink::Black };
            if d == day {
                ui.c.round(Rect::new(x, y + 4, 32, 26), 4, Ink::Black);
            }
            ui.c.text_centre(x + 16, y + 7, letters[i as usize], &SMALL, ink);
            let number: Str<4> = text!("{}", DateTime::at(Moment { day: d, minute: 0 }).day);
            ui.c.text_centre(x + 16, y + 18, &number, &SMALL_BOLD, ink);
            if d != day && cx.sys.parts(d) != 0 {
                ui.c.fill(Rect::new(x + 14, y + 30, 4, 2), Ink::Black);
            }
        }
        let mut y0 = CONTENT.y + 36;
        let mut open = None;
        // What lasts all day stands above the hours, two at most.
        for e in (0..).map_while(|i| cx.sys.event(day, i)).filter(|e| e.all_day).take(2) {
            let hit = ui.target(Rect::new(40, y0 - 1, 196, 17));
            ui.c.text_right(36, y0 + 4, cx.s.all_day_short, &SMALL, Ink::Black);
            draw_strip(ui, y0, &e, hit.focused && ui.focus_shown());
            if hit.clicked {
                open = Some(e);
            }
            y0 += 18;
        }
        ui.c.hline(0, y0 - 1, CONTENT.w);
        let events = || (0..).map_while(|i| cx.sys.event(day, i)).filter(|e| !e.all_day);
        let own = events().map(|e| i32::from(e.from) / 60).min().unwrap_or(9).min(9);
        let first = self.hour.unwrap_or(own);
        let at = |minutes: i32| y0 + ((minutes - 60 * first) * HOUR + 30).div_euclid(60);
        for i in 0..HOURS {
            let y = y0 + i * HOUR;
            ui.c.text(6, y + 4, &cx.hour(first + i), &SMALL, Ink::Black);
            ui.c.dots(40, y, 196, Ink::Black);
        }
        let hours = Rect::new(0, y0, CONTENT.w, CONTENT.bottom() - y0);
        let mut to = None;
        ui.clipped(hours, |ui| {
            for e in events() {
                let (y, end) = (at(e.from.into()), at(i32::from(e.to).max(i32::from(e.from) + 30)));
                let r = Rect::new(40, y, 196, end - y);
                let hit = ui.target_in(r, r.intersect(&hours));
                draw_event(ui, r, &e, hit.focused && ui.focus_shown());
                if hit.clicked {
                    open = Some(e);
                }
                if hit.focused && !hours.contains(r.centre()) {
                    to = Some((i32::from(e.from) / 60).clamp(0, 24 - HOURS));
                }
            }
            if day == today {
                let y = at(now.minutes());
                ui.c.fill(Rect::new(36, y, 204, 2), Ink::Black);
                ui.c.disc(Rect::new(32, y - 3, 8, 8), Ink::Black);
            }
        });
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
        self.open_event(cx, open.map(|e| (e, day)))
    }

    fn month_view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let wide = cx.wide();
        let mut open = None;
        if ui.key(Key::Enter) {
            self.view = DAY;
        }
        if walk(ui, &mut self.day) {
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
            ui.c.text_centre(24 + i as i32 * 32, CONTENT.y + 5, l, &SMALL_BOLD, Ink::Black);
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
            ui.c.fill(Rect::new(x + 2, y + 2, 17, 12), if on { Ink::Black } else { Ink::White });
            let (font, ink) = if on { (&SMALL_BOLD, Ink::White) } else { (&SMALL, Ink::Black) };
            ui.c.text(x + 4, y + 4, &text!("{}", d - first + 1) as &Str<4>, font, ink);
            let parts = cx.sys.parts(d);
            for b in 0..3 {
                if parts >> b & 1 != 0 {
                    ui.c.fill(Rect::new(x + 4 + b * 9, y + h - 11, 7, 6), Ink::Black);
                }
            }
        }
        let mut y = y0 + weeks * h + 6;
        for e in (0..).map_while(|i| cx.sys.event(self.day, i)) {
            if y + ROW_COMPACT > CONTENT.bottom() + 6 {
                break;
            }
            if ui.touched(Rect::new(0, y - 2, CONTENT.w, ROW_COMPACT)).clicked {
                open = Some((e, self.day));
            }
            ui.c.text(8, y + 5, &start(cx, &e), &SMALL_BOLD, Ink::Black);
            ui.c.text_fit(48 + wide, y + 4, 184 - wide, &e.title, &UI, Ink::Black);
            ui.c.dots(8, y + 22, 224, Ink::Black);
            y += ROW_COMPACT;
        }
        self.open_event(cx, open)
    }

    /// Days with something in them, from `self.day` on.
    fn agenda_view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let wide = cx.wide();
        let (s, today) = (cx.s, cx.sys.now().moment().day);
        if ui.key(Key::Down) {
            self.line += 1;
        } else if ui.key(Key::Up) {
            match self.line.checked_sub(1) {
                Some(l) => self.line = l,
                None => self.earlier(cx),
            }
        }
        match ui.swipe(CONTENT) {
            Some(Dir::Up) => self.go_to(cx.sys.next_busy(self.day + 1).unwrap_or(self.day)),
            Some(Dir::Down) => self.earlier(cx),
            _ => {}
        }
        let mut open = ui.key(Key::Enter);
        let (mut y, mut line, mut day, mut opened) = (CONTENT.y, 0, self.day, None);
        while let Some(d) = cx.sys.next_busy(day) {
            if y + 20 + ROW_COMPACT > CONTENT.bottom() {
                break;
            }
            let name = s.day(d);
            let head: Str<32> = if d == today { text!("{}, {name}", s.today) } else { name.as_str().into() };
            y = ui.section(y, &head);
            for e in (0..).map_while(|i| cx.sys.event(d, i)) {
                if y + ROW_COMPACT > CONTENT.bottom() {
                    break;
                }
                let r = Rect::new(0, y, CONTENT.w, ROW_COMPACT);
                if ui.touched(r).clicked {
                    (self.line, open) = (line, true);
                }
                let on = line == self.line;
                let ink = if on { Ink::White } else { Ink::Black };
                if on {
                    ui.c.fill(r, Ink::Black);
                    if open {
                        opened = Some((e, d));
                    }
                }
                ui.c.text(8, y + 8, &start(cx, &e), &SMALL_BOLD, ink);
                ui.c.text_fit(48 + wide, y + 7, 184 - wide, &e.title, &UI, ink);
                (y, line) = (y + ROW_COMPACT, line + 1);
            }
            day = d.saturating_add(1);
        }
        if line == 0 {
            ui.empty(&icons::APP_CALENDAR, s.no_tasks, "", None);
        } else if self.line >= line {
            // Past the end: a day further, with the same line in sight.
            let gone = (0..).map_while(|i| cx.sys.event(self.day, i)).count();
            if let Some(d) = cx.sys.next_busy(self.day + 1) {
                self.go_to(d);
            }
            self.line = line.saturating_sub(gone);
        }
        self.open_event(cx, opened)
    }

    fn earlier(&mut self, cx: &Cx<'_>) {
        // A year of empty days is the end.
        if let Some(d) = cx.sys.last_busy(self.day) {
            self.go_to(d);
        }
    }
}

fn draw_strip(ui: &mut Ui<'_>, y: i32, e: &Event, on: bool) {
    let r = Rect::new(40, y, 196, 16);
    ui.c.card(r, 3, if on { 2 } else { 1 }, Ink::Black, Ink::White);
    ui.c.text_fit(48, y + 4, 180, &e.title, &SMALL_BOLD, Ink::Black);
}

/// When an event starts, as a list has room for it.
fn start(cx: &Cx<'_>, e: &Event) -> Str<8> {
    if e.all_day { cx.s.all_day_short.into() } else { cx.clock(e.from) }
}

fn draw_event(ui: &mut Ui<'_>, r: Rect, e: &Event, on: bool) {
    let Rect { y, h, .. } = r;
    ui.c.fill(r, Ink::White);
    ui.c.round_frame(Rect::new(40, y + 1, 196, h - 1), 3, if on { 3 } else { 1 }, Ink::Black);
    ui.c.pattern(Rect::new(41, y + 2, 5, h - 3), Fill::P50);
    ui.c.fill(Rect::new(46, y + 1, 1, h - 1), Ink::Black);
    ui.c.text_fit(52, y + 6, 178, &e.title, &UI_BOLD, Ink::Black);
    if h > 28 {
        let sep = if e.place.is_empty() || e.note.is_empty() { "" } else { " · " };
        let second: Str<112> = text!("{}{sep}{}", e.place, e.note);
        ui.c.text_fit(52, y + 20, 178, &second, &SMALL, Ink::Black);
    }
}

impl Screen for Calendar {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.day = if arg == 0 { cx.first_day() } else { arg.cast_signed() };
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let title: Str<24> = match self.view {
            DAY => s.day(self.day),
            MONTH => s.month(&DateTime::at(Moment { day: self.day, minute: 0 })),
            _ => s.agenda.into(),
        };
        ui.title(&title);
        let mut nav = match self.view {
            DAY => self.day_view(ui, cx),
            MONTH => self.month_view(ui, cx),
            _ => self.agenda_view(ui, cx),
        };
        let mut bar = ui.bar();
        if bar.left(s.new) {
            nav = self.new_event(cx);
        }
        if bar.left(s.today) {
            self.go_to_today(cx);
        }
        let view = self.view as usize;
        if bar.pop(s.views.get(view).copied().unwrap_or("")) {
            choose(cx, 0, s.views, Some(view));
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        m.item(s.new_event, 'N', command::NEW).item(s.today, 'T', command::TODAY).group();
        for ((name, letter), i) in s.views.iter().zip(['D', 'M', 'G']).zip(command::VIEW..) {
            m.item(name, letter, i);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(command::NEW) => return self.new_event(cx),
            Message::Command(command::TODAY) => self.go_to_today(cx),
            Message::Command(v) => self.view = u32::from(v - command::VIEW),
            Message::Chosen(command::SERIES) => return Nav::Go(Id::EventEdit, self.asked.0),
            Message::Chosen(command::ONE) => {
                if let Some(id) = cx.sys.take_out(self.asked.0, self.asked.1) {
                    return Nav::Go(Id::EventEdit, id);
                }
            }
            Message::Chosen(command::LEAVE_OUT) => {
                cx.sys.leave_out(self.asked.0, self.asked.1);
                cx.toast_undo(cx.s.left_out, self.asked.0);
            }
            Message::Chosen(v) => self.view = v.into(),
            Message::Undo(id) => cx.sys.restore(Record::Event, id),
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        let hour = self.hour.map_or(0, |h| h as u32 + 1);
        Resume([self.view, self.day.cast_unsigned(), hour, self.line as u32, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        let [view, day, hour, line, ..] = r.0;
        (self.view, self.day, self.line) = (view, day.cast_signed(), line as usize);
        self.hour = hour.checked_sub(1).map(|h| h as i32);
    }
}

pub(super) static NOTES: Page = Page { font: &UI, title: &UI, lead: 15, ruled: false };

/// The area for a [`Ui::page`] whose text starts at `(70, y + 8)`, beside
/// a label.
pub(super) fn notes_area(y: i32) -> Rect {
    Rect::new(62, y - 2, 178, BAR_TOP - y)
}

/// Bases of the lists of choices.
const REPEAT: u16 = 0;
const ALARM: u16 = 16;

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

/// "11:30 – 13:00"
fn range(cx: &Cx<'_>, t: &Times) -> Str<24> {
    if t.all_day { cx.s.all_day.into() } else { text!("{} – {}", cx.clock(t.from), cx.clock(t.to)) }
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
        ui.title_back(s.event);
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
            nav = Nav::Go(Id::PickTime, time_range(t.from, t.to, t.all_day));
        }
        if pop_row(ui, 120, s.event_rows[2], s.repeat(t.repeat)) {
            choose(cx, REPEAT, &s.repeats[..Repeat::ALL.len()], Some(t.repeat as usize));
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
        ui.c.text(8, 184, s.event_rows[4], &SMALL_BOLD, Ink::Black);
        if let Some(buf) = cx.sys.text(Field::EventPlace, self.id) {
            ui.field(Rect::new(70, 176, 162, 24), place, buf, "");
        }
        ui.c.dots(8, 202, 224, Ink::Black);
        ui.c.text(8, 212, s.event_rows[5], &SMALL_BOLD, Ink::Black);
        if let Some(buf) = cx.sys.text(Field::EventNotes, self.id) {
            ui.page(notes_area(204), notes, buf, &NOTES);
        }
        let mut bar = ui.bar();
        if bar.left(s.done) {
            return Nav::Back;
        }
        if bar.left(Button::only(&icons::TRASH)) {
            self.ask_delete(cx);
        }
        if bar.right(Button::new(s.send).icon(&icons::SHARE)) {
            cx.toast(s.not_yet);
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        m.item(cx.s.new_event, 'N', 0).item(cx.s.delete_event, 'T', 1);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let s = cx.s;
        match m {
            Message::Command(0) => {
                let t = cx.sys.times(self.id).unwrap_or_default();
                let id = cx.sys.add(Record::Event, Moment { day: t.day, minute: t.to.min(1380) });
                return Nav::Replace(Id::EventEdit, id);
            }
            Message::Command(_) => self.ask_delete(cx),
            Message::Confirmed(id) if id == self.id => {
                cx.sys.trash(Record::Event, id);
                cx.toast_undo(s.event_deleted, id);
                return Nav::Back;
            }
            Message::Reply(Reply::Day(day)) => self.change(cx, |t| t.day = day),
            Message::Reply(Reply::Time { from, to, all_day }) => {
                self.change(cx, |t| (t.from, t.to, t.all_day) = (from, to, all_day));
            }
            Message::Chosen(c) if c >= ALARM => {
                // One more, or one less.
                let mut room = true;
                self.change(cx, |t| match (c - ALARM).checked_sub(1) {
                    Some(i) => room = leads(s, t).get(usize::from(i)).is_none_or(|m| t.alarms.toggle(*m)),
                    None => t.alarms = Leads::default(),
                });
                if !room {
                    cx.toast(s.many_alarms);
                }
            }
            Message::Chosen(c) => {
                if let Some(r) = Repeat::ALL.get(usize::from(c - REPEAT)) {
                    self.change(cx, |t| t.repeat = *r);
                }
            }
            _ => {}
        }
        Nav::Stay
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        title_of(cx, Field::EventTitle, self.id, cx.s.new_event).as_str().into()
    }
}
