//! Rules by which an event or a task comes back, made by keys and by fingers.

use hand_apps::Id;
use hand_apps::services::*;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::script;
use hand_ui::Key;

/// Thursday 24 December 2026, the day that the simulator starts on.
const TODAY: i32 = 20_811;

fn boot(disk: &Disk) -> Sim<Real> {
    let mut s = Sim::new(start(disk.clone(), Vec::new()).unwrap());
    s.started();
    s
}

fn play(s: &mut Sim<Real>, script: &str) {
    script::run(s, script, 1).unwrap();
}

/// An event today, or a task for it, on its page; and its id.
fn new(s: &mut Sim<Real>, task: bool) -> u32 {
    if task {
        play(s, "open tasks; tap 30 303; type Water; wait 300");
        let id = s.stage.sys.task_row(0).unwrap().id;
        let t = s.stage.sys.task(id).unwrap();
        s.stage.sys.set_task(id, &Task { due: Some(TODAY), ..t });
        id
    } else {
        play(s, "open calendar; tap 30 303; type Choir; wait 300");
        s.stage.sys.event(TODAY, 0).unwrap().id
    }
}

fn repeat(s: &Sim<Real>, task: bool, id: u32) -> (Repeat, Day) {
    if task {
        s.stage.sys.task(id).map(|t| (t.repeat, t.due.unwrap()))
    } else {
        s.stage.sys.times(id).map(|t| (t.repeat, t.day))
    }
    .unwrap()
}

/// From the page of the record to that of its rule: the last line of the list.
fn open_rule(s: &mut Sim<Real>, by_touch: bool) {
    if by_touch {
        s.stage.tap(100, 132);
        // Eight lines over the command bar, of which it is the last.
        s.stage.tap(120, 265);
    } else {
        // Title, day, time or priority, rule.
        s.stage.keys(&[Key::Down, Key::Down, Key::Down, Key::Enter]);
        s.stage.keys(&[Key::Down; 7]);
        s.stage.keys(&[Key::Enter]);
    }
    s.stage.settle();
}

#[test]
fn every_second_week_on_two_days_until_a_day() {
    for (task, by_touch) in [(false, false), (false, true), (true, false), (true, true)] {
        let disk = Disk::new();
        let mut s = boot(&disk);
        let id = new(&mut s, task);
        open_rule(&mut s, by_touch);
        let page = if task { Id::TaskRepeat } else { Id::EventRepeat };
        assert_eq!(s.stage.shell.screen(), page, "{task} {by_touch}");
        assert!(s.stage.says("Every week"));
        // The number is there to be typed over.
        s.stage.type_text("2");
        if by_touch {
            // Monday, and Thursday has been on from the start; until a day.
            s.stage.tap(20, 74);
            s.stage.tap(100, 102);
            s.stage.tap(150, 244);
        } else {
            // Wednesday is under the field, and Monday two to the left of it.
            s.stage.keys(&[Key::Down, Key::Left, Key::Left, Key::Enter, Key::Down, Key::Enter]);
            s.stage.settle();
            s.stage.keys(&[Key::Down, Key::Enter]);
        }
        assert_eq!(s.stage.shell.sheet(), Some(Id::PickDay), "{task} {by_touch}");
        // 30 days later to begin with; one week less.
        s.stage.keys(&[Key::Up, Key::Enter]);
        s.stage.settle();
        let until = Until::Day(TODAY + 23);
        let c = Cycle { every: 2, days: 0b1001, until, ..Cycle::default() };
        assert_eq!(repeat(&s, task, id), (Repeat::Own(c), TODAY), "{task} {by_touch}");
        assert!(s.stage.says("Every 2 weeks on Mon, Thu, until 16 Jan 2027"));
        // Back on the page before it stands in one line.
        s.stage.keys(&[Key::Leave]);
        assert!(s.stage.says("Every 2 weeks"));
        s.wait(1500);
        drop(s);
        let s = boot(&disk);
        assert_eq!(repeat(&s, task, id), (Repeat::Own(c), TODAY));
    }
}

/// Without Thursday it begins on the next day that is left, and the last one
/// stays.
#[test]
fn the_first_day_is_one_of_the_chosen() {
    let mut s = boot(&Disk::new());
    let id = new(&mut s, false);
    s.stage.sys.set_times(id, Times { repeat: Repeat::Weekly, ..s.stage.sys.times(id).unwrap() });
    s.stage.open(Id::EventRepeat, id);
    let thursday = 8 + 32 * 3 + 15;
    s.stage.tap(thursday, 74);
    assert_eq!(repeat(&s, false, id), (Repeat::Weekly, TODAY));
    s.stage.tap(20, 74);
    s.stage.tap(thursday, 74);
    assert_eq!(repeat(&s, false, id), (Repeat::Weekly, TODAY + 4));
    assert!(s.stage.says("It begins on Mon 28 Dec."));
    // Monday to Friday has a name of its own.
    for day in 1..5 {
        s.stage.tap(20 + 32 * day, 74);
    }
    assert!(s.stage.says("Weekdays") && repeat(&s, false, id).0 == Repeat::Weekdays);
}

#[test]
fn the_fourth_or_last_weekday_of_a_month_so_many_times() {
    let mut s = boot(&Disk::new());
    let id = new(&mut s, false);
    // The last Thursday of the year, which is the fifth of its month.
    s.stage.sys.set_times(id, Times { day: TODAY + 7, repeat: Repeat::Monthly, ..s.stage.sys.times(id).unwrap() });
    s.stage.open(Id::EventRepeat, id);
    assert!(s.stage.says("Not every month has this day."));
    s.stage.keys(&[Key::Down, Key::Enter]);
    s.stage.settle();
    assert!(s.stage.says("Day 31 last Thu") && !s.stage.says("5th"));
    s.stage.keys(&[Key::Down, Key::Enter]);
    assert!(s.stage.says("Every month on the last Thu") && !s.stage.says("Not every month"));
    s.stage.keys(&[Key::Down, Key::Enter, Key::Down, Key::Down, Key::Enter]);
    assert!(s.stage.says("Every month on the last Thu, 10 times"));
    s.stage.keys(&[Key::Down, Key::Char('3')]);
    assert!(s.stage.says("Every month on the last Thu, 3 times"));
    let c = Cycle { unit: Unit::Month, every: 1, days: 0, spot: Spot::Last, until: Until::Times(3) };
    assert_eq!(repeat(&s, false, id), (Repeat::Own(c), TODAY + 7));
    // An empty field counts as one, not as none.
    s.stage.keys(&[Key::Backspace]);
    assert!(s.stage.says("on the last Thu, once"));
    // Another day, a week earlier: then it is the fourth one.
    s.stage.open(Id::EventEdit, id);
    s.stage.tap(100, 76);
    s.stage.keys(&[Key::Up, Key::Enter]);
    assert_eq!(repeat(&s, false, id).1, TODAY);
    assert!(matches!(repeat(&s, false, id).0, Repeat::Own(Cycle { spot: Spot::Nth, .. })));
    // Each year, that is the fourth Thursday of December.
    s.stage.open(Id::EventRepeat, id);
    s.stage.tap(150, 44);
    s.stage.settle();
    s.stage.keys(&[Key::Down, Key::Enter]);
    assert!(s.stage.says("Every year on the 4th Thu of Dec, once"));
}

/// The end cannot be before the beginning: it would be on no day.
#[test]
fn it_does_not_end_before_it_begins() {
    let mut s = boot(&Disk::new());
    let id = new(&mut s, false);
    let until = Until::Day(TODAY + 1);
    let c = Cycle { every: 3, until, ..Cycle::default() };
    s.stage.sys.set_times(id, Times { repeat: Repeat::Own(c), ..s.stage.sys.times(id).unwrap() });
    s.stage.open(Id::EventRepeat, id);
    s.stage.tap(100, 102);
    s.stage.settle();
    s.stage.keys(&[Key::Enter]);
    assert_eq!(s.stage.shell.sheet(), Some(Id::PickDay));
    s.stage.keys(&[Key::Left, Key::Left, Key::Enter]);
    assert!(s.stage.says("It begins after that day"));
    assert_eq!(repeat(&s, false, id).0, Repeat::Own(c));
    // Moved behind its end, it takes the end along.
    s.stage.open(Id::EventEdit, id);
    s.stage.tap(100, 76);
    s.stage.keys(&[Key::Down, Key::Enter]);
    assert!(s.stage.sys.event(TODAY + 7, 0).is_some());
}

/// A task that comes three times is done for good after the third, and Undo
/// gives back what a tick has taken.
#[test]
fn a_task_comes_so_many_times() {
    let mut s = boot(&Disk::new());
    let id = new(&mut s, true);
    let c = Cycle { unit: Unit::Day, every: 1, until: Until::Times(3), ..Cycle::default() };
    let t = s.stage.sys.task(id).unwrap();
    s.stage.sys.set_task(id, &Task { repeat: Repeat::Own(c), ..t });
    s.stage.open(Id::Tasks, 0);
    for (day, left) in [(1, 2), (2, 1)] {
        s.stage.keys(&[Key::Char(' ')]);
        let want = Cycle { until: Until::Times(left), ..c };
        assert_eq!(repeat(&s, true, id), (Repeat::Own(want), TODAY + day));
    }
    s.stage.keys(&[Key::Command('Z')]);
    let before = Cycle { until: Until::Times(2), ..c };
    assert_eq!(repeat(&s, true, id), (Repeat::Own(before), TODAY + 1));
    s.stage.keys(&[Key::Char(' '), Key::Char(' ')]);
    assert!(s.stage.sys.task(id).unwrap().done);
}
