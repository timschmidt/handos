//! The owner's time zone: how it is chosen, and that everything with a time
//! follows it, through a restart and through the change to summer time.

mod device;

use device::{Parts, Unit};
use hand_apps::services::*;
use hand_apps::{Id, zones};
use hand_ui::Key;

/// 18 Nov 2030, 03:03:20 UTC.
const NOW: i64 = 1_921_201_400;
const DAY: i64 = 86_400;
const TIME: u32 = 7;

fn clock(u: &Unit) -> (u8, u8, u8) {
    let t = u.stage.sys.now();
    (t.day, t.hour, t.minute)
}

/// As the owner does it, on the page that is open.
fn choose(u: &mut Unit, what: &str) {
    assert_eq!(u.stage.shell.screen(), Id::Zone);
    u.stage.type_text(what);
    u.stage.keys(&[Key::Enter]);
    u.wait(100);
}

fn choose_in_settings(u: &mut Unit, what: &str) {
    u.stage.open(Id::SettingsPage, TIME);
    u.stage.keys(&[Key::Down, Key::Down, Key::Down, Key::Enter]);
    choose(u, what);
    assert_eq!(u.stage.shell.screen(), Id::SettingsPage);
}

#[test]
fn the_zone_is_asked_for_once_when_the_clock_is_first_right() {
    let p = Parts::new();
    let mut u = Unit::new_one(&p, None);
    assert_eq!(u.stage.shell.screen(), Id::Launcher);
    u.learn_time(NOW);
    choose(&mut u, "norw");
    assert_eq!((u.stage.shell.screen(), clock(&u)), (Id::Launcher, (18, 4, 3)));
    u.wait(3000);
    drop(u);
    let u = Unit::new_one(&p, Some(NOW));
    assert_eq!((u.stage.shell.screen(), clock(&u)), (Id::Launcher, (18, 4, 3)));

    // Whoever wants to do it later is not asked again.
    let p = Parts::new();
    let mut u = Unit::new_one(&p, Some(NOW));
    assert_eq!(u.stage.shell.screen(), Id::Zone);
    u.stage.tap(210, 303);
    u.stage.settle();
    assert_eq!((u.stage.shell.screen(), clock(&u)), (Id::Launcher, (18, 3, 3)));
    u.wait(3000);
    drop(u);
    let mut u = Unit::new_one(&p, None);
    u.learn_time(NOW + DAY);
    assert_eq!((u.stage.shell.screen(), clock(&u)), (Id::Launcher, (19, 3, 3)));
}

/// It would jump when the zone is chosen after that.
#[test]
fn the_zone_comes_before_a_clock_set_by_hand() {
    let mut u = Unit::new_one(&Parts::new(), None);
    u.stage.open(Id::SettingsPage, TIME);
    u.stage.keys(&[Key::Down, Key::Enter]);
    choose(&mut u, "tokyo");
    assert_eq!((u.stage.shell.screen(), u.stage.sys.knows_time()), (Id::SettingsPage, false));
    u.stage.sys.set_clock(DateTime {
        year: 2030,
        month: 11,
        day: 18,
        hour: 7,
        minute: 30,
        ..DateTime::at(Moment::default())
    });
    u.wait(100);
    // The firmware takes this for the time in UTC.
    let utc = u.stage.sys.rest.now;
    assert_eq!((utc.day, utc.hour, utc.minute, clock(&u)), (17, 22, 30, (18, 7, 30)));
}

#[test]
fn everything_shows_the_time_of_the_zone() {
    let mut u = Unit::start(&Parts::new(), Some(NOW));
    let sys = &mut u.stage.sys;
    let id = sys.add_note();
    sys.note_text(id).unwrap().splice(0..0, "Rice");
    u.wait(5000);
    let written = |u: &Unit| u.stage.sys.note(0).unwrap().changed;
    let today = (NOW / DAY) as i32;
    assert_eq!(written(&u), Moment { day: today, minute: 183 });
    choose_in_settings(&mut u, "los an");
    // What was written before shows the time that it was here.
    assert_eq!((written(&u), clock(&u)), (Moment { day: today - 1, minute: 19 * 60 + 3 }, (17, 19, 3)));
    // What a program in Rune gets as the time.
    assert_eq!(u.stage.sys.local(NOW), NOW - 8 * 3600);
}

/// An alarm at seven rings at seven.
#[test]
fn alarms_keep_their_time_of_day() {
    // 30 March 2030, 12:00 UTC; Oslo's summer begins the next morning.
    let start = 1_901_102_400;
    let mut u = Unit::start(&Parts::new(), Some(start));
    let wake = |minute, days, day| Wake { minute, days, day, on: true, ..Wake::default() };
    let day = (start / DAY) as i32;
    let sys = &mut u.stage.sys;
    sys.set_wake(0, &wake(420, 0x7f, 0));
    assert_eq!(sys.next_alarm(), Some(i64::from(day + 1) * DAY + 7 * 3600));
    choose_in_settings(&mut u, "oslo");
    // By then it is summer time: UTC+2.
    assert_eq!(u.stage.sys.next_alarm(), Some(i64::from(day + 1) * DAY + 5 * 3600));
    u.stage.sys.set_wake(0, &wake(420, 0, day + 2));
    assert_eq!(u.stage.sys.next_alarm(), Some(i64::from(day + 2) * DAY + 5 * 3600));

    // A change that jumps over the time makes nothing ring, and the alarm is
    // for the next day.
    let minute = u.stage.sys.now().minutes() as u16;
    u.stage.sys.set_wake(0, &wake(minute + 30, 0, day));
    u.stage.sys.set_wake(1, &wake(minute + 40, 0x7f, 0));
    choose_in_settings(&mut u, "tokyo");
    assert_eq!(u.stage.shell.screen(), Id::SettingsPage);
    let next = i64::from(day + 1) * DAY + i64::from(minute + 30) * 60 - 9 * 3600;
    assert_eq!((u.stage.sys.wake(0).unwrap().day, u.stage.sys.next_alarm()), (day + 1, Some(next)));
}

/// So does one that belongs to an event, while the event's own time stays
/// where it was made.
#[test]
fn an_event_stays_in_its_zone() {
    let mut u = Unit::start(&Parts::new(), Some(NOW));
    choose_in_settings(&mut u, "new york");
    let day = u.stage.sys.now().moment().day;
    let sys = &mut u.stage.sys;
    let id = sys.add(Record::Event, Moment { day: day + 1, minute: 600 });
    let at = |u: &Unit| {
        let t = u.stage.sys.times(id).unwrap();
        (t.day - day, t.from)
    };
    assert_eq!(at(&u), (1, 600));
    choose_in_settings(&mut u, "london");
    assert_eq!(at(&u), (1, 900));
}

/// Whole days are days of the calendar, in every zone.
#[test]
fn whole_days_are_kept_and_shown_on_each_of_them() {
    let mut u = Unit::start(&Parts::new(), Some(NOW));
    let day = u.stage.sys.now().moment().day;
    let id = u.stage.sys.add(Record::Event, Moment { day: day + 1, minute: 600 });
    let t = u.stage.sys.times(id).unwrap();
    u.stage.sys.set_times(id, Times { to: t.to % 1440 + 2 * 1440, all_day: true, ..t });
    for zone in ["new york", "tokyo", "london"] {
        choose_in_settings(&mut u, zone);
        let t = u.stage.sys.times(id).unwrap();
        assert_eq!((t.day, t.days(), t.all_day), (day + 1, 3, true), "{zone}");
        let on = [0, 1, 2, 3, 4].map(|n| u.stage.sys.event(day + n, 0).is_some_and(|e| e.all_day));
        assert_eq!(on, [false, true, true, true, false], "{zone}");
    }
    // Another day, and the same number of them.
    let mut t = u.stage.sys.times(id).unwrap();
    t.move_to(day + 2);
    u.stage.sys.set_times(id, t);
    let t = u.stage.sys.times(id).unwrap();
    assert_eq!((t.day, t.days()), (day + 2, 3));
}

#[test]
fn a_position_proposes_the_places_near_it() {
    let mut u = Unit::start(&Parts::new(), Some(NOW));
    let at = LatLon { lat: 601_000_000, lon: 110_000_000 };
    u.stage.sys.map.set_fix(Some(Fix { at, ..Fix::default() }), NOW as u32);
    u.stage.open(Id::SettingsPage, TIME);
    u.stage.keys(&[Key::Down, Key::Down, Key::Down, Key::Enter]);
    choose(&mut u, "");
    assert_eq!(u.stage.sys.pref(Pref::Zone), zones::by_name("Europe/Oslo").unwrap());
}
