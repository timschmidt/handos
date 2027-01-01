//! `25-tasks` and `25b-task-edit`.

use super::Id;
use super::calendar::{NOTES, ask_delete, notes_area, title_of};
use super::parts::{choose, pop_row, restore_list, save_list};
use super::pick::one_time;
use super::pin::what;
use super::private;
use super::{categories, exchange};
use crate::screen::{Cx, Gone, Message, Nav, Reply, Resume, Screen};
use crate::services::{Day, Field, Moment, Record, Repeat, Task};
use crate::strings::clock;
use hand_ui::font::{SMALL, SMALL_BOLD, UI};
use hand_ui::tokens::layout::ROW;
use hand_ui::{
    Button, CONTENT, Canvas, Edit, Gesture, Ink, Key, ListEvent, ListState, Menu, Rect, Str, Ui, draw_check, icons,
    text,
};

/// "Today", "28 Dec", "Late, 21 Dec"; empty without a day.
fn due_text(cx: &Cx<'_>, t: &Task, today: Option<Day>) -> Str<32> {
    let s = cx.s;
    match t.due {
        _ if t.done => s.done.into(),
        None => Str::new(),
        Some(d) if Some(d) == today => s.today.into(),
        Some(d) if today.is_some_and(|t| t + 1 == d) => s.tomorrow.into(),
        Some(d) if today.is_some_and(|t| d < t) => text!("{} {}", s.late, s.day_month(d)),
        Some(d) => s.day_month(d).as_str().into(),
    }
}

fn draw_task(c: &mut Canvas<'_>, r: Rect, t: &Task, due: &str, late: bool, on: bool) {
    let ink = if on { Ink::White } else { Ink::Black };
    c.fill(r, if on { Ink::Black } else { Ink::White });
    // The middle, in pixels of a row with normal text.
    let mid = r.y + (r.h - ROW) / 2;
    draw_check(c, 9, mid + 10, t.done, ink);
    if t.priority > 0 {
        c.label(32, mid + 12, 13, &text!("{}", t.priority) as &Str<4>, &SMALL_BOLD, ink);
    }
    let (first, second) = c.two_lines(r, (6, 20));
    let y = if due.is_empty() { mid + 12 } else { first };
    let end = c.label(46, y, if t.private { 171 } else { 184 }, &t.title, &UI, ink);
    if t.done {
        c.fill(Rect::new(46, y + 5, end - 46, 1), ink);
    }
    c.label(46, second, 176, due, if late { &SMALL_BOLD } else { &SMALL }, ink);
    if t.private {
        c.image(221, first - 2, &icons::STATUS_LOCK, ink);
    }
    if late {
        // Below the lock, if there is one.
        c.disc(Rect::new(224, if t.private { second + 1 } else { mid + 13 }, 7, 7), ink);
    }
    if !on {
        c.dots(8, r.bottom() - 1, 224, Ink::Black);
    }
}

#[derive(Default)]
pub struct Tasks {
    list: ListState,
}

fn add(cx: &mut Cx<'_>) -> Nav {
    let at = cx.sys.now().moment();
    Nav::Go(Id::TaskEdit, cx.sys.add(Record::Task, at))
}

/// Says what became of a task that is not simply ticked now, for a slip of
/// the finger must be seen: one that repeats has moved on, and where the done
/// ones are hidden it is gone.
fn tick(cx: &mut Cx<'_>, t: &Task) {
    cx.sys.set_task(t.id, &Task { done: !t.done, ..*t });
    let s = cx.s;
    let undo = Gone::Tick { id: t.id, due: t.due, remind: t.remind, repeat: t.repeat };
    match cx.sys.task(t.id) {
        Some(Task { done: false, due: Some(day), .. }) if !t.done => {
            cx.toast_undo(&text!("{} {}", s.next_time, s.day(day)) as &Str<48>, undo);
        }
        // It repeats from today, and nobody knows which day that is.
        Some(Task { done: false, .. }) if !t.done => cx.toast(s.no_next_time),
        _ if !t.done && !cx.sys.shows_done() => cx.toast_undo(s.done, undo),
        _ => {}
    }
}

impl Screen for Tasks {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, today) = (cx.s, cx.today());
        ui.title(s.tasks);
        let count = cx.sys.tasks();
        // Space and the box itself tick; the rest of the row opens.
        let boxes = Rect::new(0, CONTENT.y, 34, CONTENT.h);
        let mut boxed = match ui.gesture(boxes) {
            Some(Gesture::Tap(p)) => self.list.under(p.y - CONTENT.y).filter(|i| *i < count),
            _ => None,
        };
        if boxed.is_some() || ui.key(Key::Char(' ')) {
            ui.take();
            let i = boxed.get_or_insert(self.list.sel());
            if let Some(t) = cx.sys.task_row(*i) {
                if private::is_shut(cx, Record::Task, t.id) {
                    return Nav::Go(Id::Pin, what::NOTES);
                }
                tick(cx, &t);
            }
        }
        let event = ui.autofocus().list(CONTENT, ROW, count, &mut self.list, |c, r, i, on| {
            let Some(mut t) = cx.sys.task_row(i) else { return };
            if private::is_shut(cx, Record::Task, t.id) {
                t.title = s.private.into();
                return draw_task(c, r, &t, s.unlock_to_read, false, on);
            }
            let late = !t.done && t.due.zip(today).is_some_and(|(d, today)| d < today);
            draw_task(c, r, &t, &due_text(cx, &t, today), late, on);
        });
        let mut nav = Nav::Stay;
        if count == 0 {
            ui.empty(&icons::APP_TASKS, s.no_tasks, s.no_tasks_why, None);
        }
        match event {
            Some(ListEvent::Open(i)) => {
                let id = cx.sys.task_row(i).map(|t| t.id);
                nav = id.map_or(Nav::Stay, |id| private::open(cx, Record::Task, id, Id::TaskEdit));
            }
            Some(ListEvent::Hold(_)) | None => {}
        }
        let shown = cx.sys.shown_category(Record::Task);
        let mut bar = ui.bar();
        if bar.left(s.new) {
            nav = add(cx);
        }
        if bar.left(s.show) {
            let done = cx.sys.shows_done();
            choose(cx, 0, [s.show_done, s.hide_done], Some(usize::from(!done)));
        }
        if bar.pop(&categories::name(cx, Record::Task, shown, s.all)) {
            categories::choose(cx, Record::Task, 16, s.all, shown);
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        m.item(s.new_task, 'N', 0).item(s.delete_task, 'T', 1);
        m.group().item(s.category, 'K', 2).item(s.show_category, 'L', 3);
        private::item(cx, m, Record::Task, 4);
        exchange::menu(cx, m, 5);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let row = cx.sys.task_row(self.list.sel());
        match m {
            Message::Command(0) => return add(cx),
            Message::Command(2) => {
                if let Some(t) = row {
                    categories::choose(cx, Record::Task, CATEGORY, cx.s.none, t.category);
                }
            }
            Message::Command(3) => {
                let shown = cx.sys.shown_category(Record::Task);
                categories::choose(cx, Record::Task, 16, cx.s.all, shown);
            }
            Message::Command(4) => return private::switch_in_list(cx, Record::Task, row.map(|t| t.id)),
            Message::Command(5) => return exchange::hand_out(Record::Task),
            Message::Command(_) => {
                if let Some(t) = row {
                    let shut = private::is_shut(cx, Record::Task, t.id);
                    let title = if shut { cx.s.private } else { t.title.get(..40).unwrap_or(&t.title) };
                    ask_delete(cx, t.id, cx.s.delete_task, title);
                }
            }
            Message::Confirmed(id) => {
                if let Some(nav) = private::answer(m) {
                    return nav;
                }
                cx.sys.trash(Record::Task, id);
                cx.toast_undo(cx.s.task_deleted, Gone::Record(Record::Task, id));
            }
            Message::Chosen(c) if c >= CATEGORY => match categories::chosen(Record::Task, CATEGORY, c) {
                Ok(i) => {
                    if let Some(t) = row {
                        cx.sys.set_category(Record::Task, t.id, i);
                    }
                }
                Err(nav) => return nav,
            },
            Message::Chosen(c) if c >= 16 => match categories::chosen(Record::Task, 16, c) {
                Ok(i) => cx.sys.show_category(Record::Task, i),
                Err(nav) => return nav,
            },
            Message::Chosen(i) => cx.sys.show_done(i == 0),
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.list, 0, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.list = restore_list(r);
    }
}

// Bases of the lists of choices.
const DUE: u16 = 0;
const PRIORITY: u16 = 16;
const REPEAT: u16 = 32;
const REMIND: u16 = 40;
const CATEGORY: u16 = 48;

/// Argument: the task's id.
#[derive(Default)]
pub struct TaskEdit {
    id: u32,
    edits: [Edit; 2],
}

impl TaskEdit {
    fn change(&self, cx: &mut Cx<'_>, f: impl FnOnce(&mut Task)) {
        if let Some(mut t) = cx.sys.task(self.id) {
            f(&mut t);
            cx.sys.set_task(self.id, &t);
        }
    }

    /// Gives it another day, or none: then nothing can ring or repeat either.
    fn set_due(&self, cx: &mut Cx<'_>, due: Option<Day>) {
        self.change(cx, |t| {
            if let Some((old, new)) = t.due.zip(due) {
                let (repeat, day) = t.repeat.moved(old, new);
                (t.repeat, t.due) = (repeat, Some(day));
                return;
            }
            t.due = due;
            if due.is_none() {
                (t.remind, t.repeat) = (None, Repeat::Never);
            }
        });
        self.is_set(cx);
    }

    /// Says so if its reminder, if it has one, is missed.
    fn is_set(&self, cx: &mut Cx<'_>) {
        match cx.sys.task(self.id) {
            Some(Task { due: Some(day), remind: Some(minute), repeat: Repeat::Never, .. }) => {
                cx.alarm_is_set_for(Moment { day, minute });
            }
            Some(Task { remind: Some(_), .. }) => cx.alarm_is_set(),
            _ => {}
        }
    }

    fn ask_delete(&self, cx: &mut Cx<'_>) {
        let title = title_of(cx, Field::TaskTitle, self.id, cx.s.new_task);
        ask_delete(cx, self.id, cx.s.delete_task, &title);
    }
}

impl Screen for TaskEdit {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.id = arg;
        for (e, f) in self.edits.iter_mut().zip([Field::TaskTitle, Field::TaskNotes]) {
            *e = cx.sys.text(f, arg).map_or(Edit::default(), |t| Edit::at_end(t.text()));
        }
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        if private::is_shut(cx, Record::Task, self.id) {
            return private::shut_page(ui, cx);
        }
        ui.title_back(&private::title(cx, Record::Task, self.id, s.task));
        let Some(t) = cx.sys.task(self.id) else { return Nav::Stay };
        if let Some(buf) = cx.sys.text(Field::TaskTitle, self.id) {
            ui.autofocus().field(Rect::new(8, 30, 224, 28), &mut self.edits[0], buf, s.new_task);
        }
        let due = t.due.map_or(s.dues[0].into(), |d| s.day(d));
        if pop_row(ui, 64, s.task_rows[0], &due) {
            choose(cx, DUE, s.dues, None);
        }
        let priority = usize::from(t.priority);
        if pop_row(ui, 92, s.task_rows[1], s.priorities.get(priority).copied().unwrap_or("")) {
            choose(cx, PRIORITY, s.priorities, Some(priority));
        }
        let first = t.due.unwrap_or_default();
        if pop_row(ui, 120, s.task_rows[2], &s.repeat(t.repeat, first)) {
            choose(cx, REPEAT, &s.repeats[..=Repeat::ALL.len()], Some(t.repeat.line()));
        }
        let remind = t.remind.map_or(s.repeats[0].into(), clock);
        let mut nav = Nav::Stay;
        if pop_row(ui, 148, s.task_rows[3], &remind) {
            if t.remind.is_some() {
                choose(cx, REMIND, s.remind_ways, None);
            } else {
                nav = Nav::Go(Id::PickTime, one_time(540));
            }
        }
        ui.c.label(8, 184, 58, s.task_rows[4], &SMALL_BOLD, Ink::Black);
        if let Some(buf) = cx.sys.text(Field::TaskNotes, self.id) {
            ui.page(notes_area(176), &mut self.edits[1], buf, &NOTES);
        }
        let mut bar = ui.bar();
        if bar.left(s.done) {
            return Nav::Back;
        }
        if bar.left(Button::only(&icons::TRASH, s.delete)) {
            self.ask_delete(cx);
        }
        if bar.pop(&categories::name(cx, Record::Task, t.category, s.none)) {
            categories::choose(cx, Record::Task, CATEGORY, s.none, t.category);
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        m.item(cx.s.new_task, 'N', 0).item(cx.s.delete_task, 'T', 1);
        m.group().item(cx.s.category, 'K', 2).item(cx.s.private, 'P', 3);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let today = cx.sys.now().moment().day;
        if private::is_shut(cx, Record::Task, self.id) && matches!(m, Message::Command(_)) {
            return Nav::Go(Id::Pin, what::NOTES);
        }
        match m {
            Message::Command(0) => return add(cx),
            Message::Command(3) => return private::switch(cx, Record::Task, self.id),
            Message::Command(2) => {
                let on = cx.sys.category_of(Record::Task, self.id);
                categories::choose(cx, Record::Task, CATEGORY, cx.s.none, on);
            }
            Message::Command(_) => self.ask_delete(cx),
            Message::Confirmed(id) if id == self.id => {
                cx.sys.trash(Record::Task, id);
                cx.toast_undo(cx.s.task_deleted, Gone::Record(Record::Task, id));
                return Nav::Back;
            }
            Message::Reply(Reply::Day(d)) => self.set_due(cx, Some(d)),
            Message::Reply(Reply::Time { from, .. }) => {
                // A reminder needs a day.
                if !cx.sys.knows_time() && cx.sys.task(self.id).is_none_or(|t| t.due.is_none()) {
                    cx.toast(cx.s.no_time_why);
                    return Nav::Stay;
                }
                // Without one it is the next day on which that time comes.
                let next = today + Day::from(from <= cx.sys.now().moment().minute);
                self.change(cx, |t| (t.remind, t.due) = (Some(from), t.due.or(Some(next))));
                self.is_set(cx);
            }
            Message::Chosen(c) if c >= CATEGORY => match categories::chosen(Record::Task, CATEGORY, c) {
                Ok(i) => cx.sys.set_category(Record::Task, self.id, i),
                Err(nav) => return nav,
            },
            Message::Chosen(REMIND) => self.change(cx, |t| t.remind = None),
            Message::Chosen(c) if c >= REMIND => {
                let now = cx.sys.task(self.id).and_then(|t| t.remind).unwrap_or(540);
                return Nav::Go(Id::PickTime, one_time(now));
            }
            Message::Chosen(c) if c >= REPEAT => {
                let chosen = Repeat::ALL.get(usize::from(c - REPEAT)).copied();
                // The page for other rules changes one: here is one to begin with.
                let r = match (chosen, cx.sys.task(self.id)) {
                    (Some(r), _) => r,
                    (None, Some(t)) if t.repeat.cycle().is_some() => t.repeat,
                    (None, _) => Repeat::Weekly,
                };
                // Without a day there is no next one: it would be done for good.
                let first = cx.today().filter(|_| r != Repeat::Never);
                self.change(cx, |t| (t.repeat, t.due) = (r, t.due.or(first).map(|d| r.first(d))));
                if chosen.is_none() {
                    if cx.sys.task(self.id).is_some_and(|t| t.due.is_some()) {
                        return Nav::Go(Id::TaskRepeat, self.id);
                    }
                    cx.toast(cx.s.no_time_why);
                }
            }
            Message::Chosen(c) if c >= PRIORITY => self.change(cx, |t| t.priority = (c - PRIORITY) as u8),
            Message::Chosen(3) => {
                let due = cx.sys.task(self.id).and_then(|t| t.due).unwrap_or(cx.first_day());
                return Nav::Go(Id::PickDay, due.cast_unsigned());
            }
            // Nobody knows when today and tomorrow are.
            Message::Chosen(1..) if !cx.sys.knows_time() => cx.toast(cx.s.no_time_why),
            Message::Chosen(c) => {
                self.set_due(cx, c.checked_sub(1).map(|n| today + Day::from(n)));
            }
            m => return private::answer(m).unwrap_or(Nav::Stay),
        }
        Nav::Stay
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        if cx.sys.is_private(Record::Task, self.id) == Some(true) {
            return Str::new();
        }
        title_of(cx, Field::TaskTitle, self.id, cx.s.new_task).as_str().into()
    }
}
