//! The clock as its owner uses it, by keys and by touch, on a device that has
//! nothing invented; what is made there outlives a restart.

mod device;

use device::{Metered, Parts, Unit};
use embedded_storage_async::nor_flash::{NorFlash as _, ReadNorFlash as _};
use hand_apps::Id;
use hand_apps::services::*;
use hand_apps::strings::EN;
use hand_settings::{Nor, Store};
use hand_sim::flash::Failed;
use hand_ui::Key;

/// 30 March 2030, 12:00 UTC, a Saturday.
const NOW: i64 = 1_901_102_400;
const TODAY: i32 = (NOW / 86_400) as i32;

/// Up to 48 bytes are kept.
const LONG: &str = "The early bus to the harbour, from the old mill!";

fn alarms(u: &Unit) -> Vec<Wake> {
    (0..).map_while(|i| u.stage.sys.wake(i)).collect()
}

fn towns(u: &Unit) -> Vec<String> {
    (0..).map_while(|i| u.stage.sys.city(i)).map(|c| c.name.to_string()).collect()
}

/// Adds an alarm by keys and leaves its page open.
fn make(u: &mut Unit, time: &str, name: &str) {
    u.stage.open(Id::Clock, 1);
    u.stage.keys(&[Key::Command('N')]);
    u.stage.type_text(time);
    u.stage.keys(&[Key::Enter]);
    assert_eq!(u.stage.shell.screen(), Id::WakeEdit);
    u.stage.type_text(name);
}

fn rings(u: &Unit) -> bool {
    u.stage.shell.screen() == Id::Alarm
}

/// After the first moment, in which nobody has seen it.
fn answer(u: &mut Unit, key: char) {
    u.wait(1200);
    u.stage.keys(&[Key::Char(key)]);
}

#[test]
fn an_alarm_is_made_changed_and_deleted_by_keys() {
    let p = Parts::new();
    let mut u = Unit::start(&p, Some(NOW));
    make(&mut u, "7", LONG);
    let w = alarms(&u)[0];
    assert_eq!((w.minute, w.day, w.on, w.name.as_str()), (420, TODAY + 1, true, LONG));

    // Down to the time, and on to the day, which moves by a day.
    u.stage.keys(&[Key::Down, Key::Enter]);
    assert_eq!(u.stage.shell.sheet(), Some(Id::PickTime));
    u.stage.type_text("1330");
    u.stage.keys(&[Key::Enter]);
    assert_eq!((alarms(&u)[0].minute, alarms(&u)[0].day), (13 * 60 + 30, TODAY));
    u.stage.keys(&[Key::Down, Key::Enter]);
    assert_eq!(u.stage.shell.sheet(), Some(Id::PickDay));
    u.stage.keys(&[Key::Right, Key::Right, Key::Enter]);
    assert_eq!(alarms(&u)[0].day, TODAY + 2);
    // A day that somebody chose stays when the time changes.
    u.stage.keys(&[Key::Up, Key::Enter]);
    u.stage.type_text("6");
    u.stage.keys(&[Key::Enter]);
    assert_eq!((alarms(&u)[0].minute, alarms(&u)[0].day), (360, TODAY + 2));
    // One that is over does not count.
    u.stage.keys(&[Key::Down, Key::Enter, Key::Left, Key::Left, Key::Left, Key::Enter]);
    assert_eq!((u.stage.shell.sheet(), alarms(&u)[0].day), (None, TODAY + 2));

    // "Mon to Fri", and Saturday by its letter.
    u.stage.keys(&[Key::Down, Key::Enter, Key::Down, Key::Down, Key::Enter]);
    assert_eq!(alarms(&u)[0].days, 0x1f);
    u.wait(5000);

    let mut u = Unit::start(&p, Some(NOW + 60));
    let kept = alarms(&u);
    assert_eq!((kept.len(), kept[0].name.as_str(), kept[0].days, kept[0].on), (1, LONG, 0x1f, true));
    // Deleted in the list; Z brings it back as it was.
    u.stage.open(Id::Clock, 1);
    u.stage.keys(&[Key::Command('T')]);
    assert_eq!((alarms(&u).len(), u.stage.sys.next_alarm()), (0, None));
    u.stage.keys(&[Key::Command('Z')]);
    assert_eq!(alarms(&u), kept);
    // Deleted on its page, which closes; it does not come back by itself.
    u.stage.keys(&[Key::Enter, Key::Command('T')]);
    assert_eq!((u.stage.shell.screen(), alarms(&u).len()), (Id::Clock, 0));
    u.wait(5000);
    assert!(alarms(&Unit::start(&p, Some(NOW + 120))).is_empty());
}

#[test]
fn the_same_by_touch() {
    let mut u = Unit::start(&Parts::new(), Some(NOW));
    u.stage.home();
    u.stage.open(Id::Clock, 0);
    u.stage.tap(90, 35);
    // Cancelled, there is no alarm.
    u.stage.tap(25, 303);
    assert_eq!(u.stage.shell.sheet(), Some(Id::PickTime));
    u.stage.tap(120, 187);
    assert_eq!((u.stage.shell.sheet(), alarms(&u).len()), (None, 0));
    u.stage.tap(25, 303);
    u.stage.type_text("8:15");
    u.stage.tap(192, 187);
    assert_eq!((u.stage.shell.screen(), alarms(&u)[0].minute), (Id::WakeEdit, 495));
    // The letters of Monday and Sunday, then Monday's once more.
    for (x, days) in [(24, 1), (216, 0x41), (24, 0x40)] {
        u.stage.tap(x, 165);
        assert_eq!(alarms(&u)[0].days, days);
    }
    // The switch, twice.
    for on in [false, true] {
        u.stage.tap(214, 200);
        assert_eq!(alarms(&u)[0].on, on);
    }
    // The bin, and Undo in the toast.
    u.stage.tap(77, 303);
    assert_eq!((u.stage.shell.screen(), alarms(&u).len()), (Id::Clock, 0));
    u.stage.tap(120, 265);
    assert_eq!(alarms(&u).len(), 1);
    // A hold opens the menu, whose last item deletes.
    u.stage.hold(100, 70);
    u.stage.keys(&[Key::Down, Key::Enter]);
    assert_eq!(alarms(&u).len(), 0);
}

#[test]
fn eight_alarms_are_the_most_and_none_moves_another() {
    let p = Parts::new();
    let mut u = Unit::start(&p, Some(NOW));
    for i in 0..Wakes::MOST {
        make(&mut u, &format!("{}", 10 + i), &format!("No {i}"));
    }
    u.stage.open(Id::Clock, 1);
    u.stage.keys(&[Key::Command('N')]);
    assert_eq!((u.stage.shell.sheet(), alarms(&u).len()), (None, 8));
    u.wait(5000);
    // The third goes: one key is taken out of the flash and nothing written.
    u.stage.keys(&[Key::Down, Key::Down, Key::Command('T')]);
    let names = |u: &Unit| alarms(u).iter().map(|w| w.name.to_string()).collect::<Vec<_>>();
    assert_eq!(names(&u), ["No 0", "No 1", "No 3", "No 4", "No 5", "No 6", "No 7"]);
    u.wait(5000);
    let mut u = Unit::start(&p, Some(NOW + 20));
    assert_eq!(names(&u), ["No 0", "No 1", "No 3", "No 4", "No 5", "No 6", "No 7"]);
    // Each is where it was, so that saving one writes no other.
    let places = alarms(&u).iter().map(|w| Wakes::place(w.id)).collect::<Vec<_>>();
    assert_eq!(places, [0, 1, 3, 4, 5, 6, 7]);
    make(&mut u, "9", "New");
    assert_eq!(names(&u)[2], "New");
}

/// The flash as `hand-settings` wants to see it.
struct Raw(Metered);

impl Nor for Raw {
    type Error = Failed;
    async fn read(&mut self, at: u32, out: &mut [u8]) -> Result<(), Failed> {
        self.0.read(at, out).await
    }
    async fn program(&mut self, at: u32, data: &[u8]) -> Result<(), Failed> {
        self.0.write(at, data).await
    }
    async fn erase(&mut self, at: u32) -> Result<(), Failed> {
        self.0.erase(at, at + hand_settings::SECTOR).await
    }
}

/// As the firmware before kept them: up to 24 bytes of name.
#[test]
fn alarms_of_the_firmware_before_are_there() {
    let p = Parts::new();
    embassy_futures::block_on(async {
        let mut old: Store<Raw, 3, 96> = Store::mount(Raw(p.settings())).await.unwrap();
        for (i, (minute, days, name)) in
            [(405_u16, 31, "Work"), (1439, 0, "24 bytes are the most yet")].iter().enumerate()
        {
            let mut b = minute.to_le_bytes().to_vec();
            b.extend([*days, 1]);
            b.extend((TODAY + 1).to_le_bytes());
            b.extend(&name.as_bytes()[..name.len().min(24)]);
            old.set(0x610 + i as u16, &b).await.unwrap();
        }
    });
    let u = Unit::start(&p, Some(NOW));
    let all: Vec<_> = alarms(&u).iter().map(|w| (w.minute, w.days, w.day, w.on, w.name.to_string())).collect();
    let second = (1439, 0, TODAY + 1, true, "24 bytes are the most ye".into());
    assert_eq!(all, [(405, 31, TODAY + 1, true, "Work".into()), second]);
}

/// "24" is a time that one can type; an alarm then was gone after a restart.
#[test]
fn midnight_is_a_time_too() {
    let p = Parts::new();
    let mut u = Unit::start(&p, Some(NOW));
    make(&mut u, "24", "");
    assert_eq!((alarms(&u)[0].minute, alarms(&u)[0].day), (0, TODAY + 1));
    u.wait(5000);
    assert_eq!(alarms(&Unit::start(&p, Some(NOW + 60))).len(), 1);
}

/// It was noon; one for every day at eleven begins tomorrow.
#[test]
fn a_time_that_is_over_today_does_not_ring_at_once() {
    let mut u = Unit::start(&Parts::new(), Some(NOW - 2 * 3600));
    // The device runs for two hours before.
    u.wait(1000);
    let ms = u.stage.now;
    u.learn_time(NOW + (ms / 1000) as i64);
    u.stage.sys.add_wake(&Wake { minute: 660, days: 0x7f, on: true, ..Wake::default() });
    u.wait(2000);
    assert!(!rings(&u));
    assert_eq!(u.stage.sys.next_alarm(), Some(NOW + 23 * 3600));
}

/// The clock was wrong by half a year and is put right: what comes until the
/// wrong day rings all the same.
#[test]
fn a_reminder_rings_after_the_clock_was_put_back() {
    let mut u = Unit::start(&Parts::new(), Some(NOW + 180 * 86_400));
    u.wait(1000);
    let ms = u.stage.now;
    u.learn_time(NOW + (ms / 1000) as i64);
    let id = u.stage.sys.add(Record::Event, Moment { day: TODAY, minute: 12 * 60 + 2 });
    let t = u.stage.sys.times(id).unwrap();
    u.stage.sys.set_times(
        id,
        Times { day: TODAY, from: 12 * 60 + 2, to: 12 * 60 + 30, alarms: [0].into_iter().collect(), ..t },
    );
    u.wait(1000);
    assert!(!rings(&u));
    for _ in 0..200 {
        u.wait(1000);
    }
    assert!(rings(&u));
    answer(&mut u, 's');
    assert!(!rings(&u));
}

#[test]
fn one_that_rings_while_its_page_is_open() {
    let mut u = Unit::start(&Parts::new(), Some(NOW + 50));
    make(&mut u, "1201", "S");
    while !rings(&u) {
        u.wait(100);
    }
    // What is typed on without looking does not end it.
    u.stage.type_text("s");
    assert!(rings(&u));
    answer(&mut u, 's');
    assert_eq!(u.stage.shell.screen(), Id::WakeEdit);
    let w = alarms(&u)[0];
    assert_eq!((w.on, w.waits(), w.name.as_str()), (false, false, "S"));
    // Its name can be typed on, and deleting works as before.
    u.stage.type_text("oon");
    assert_eq!(alarms(&u)[0].name, "Soon");
    u.stage.keys(&[Key::Command('T')]);
    assert!(alarms(&u).is_empty());
}

#[test]
fn a_snoozed_alarm_can_be_ended() {
    let snoozed = || {
        let mut u = Unit::start(&Parts::new(), Some(NOW + 50));
        make(&mut u, "1201", "Tea");
        u.stage.keys(&[Key::Command('N')]);
        u.stage.type_text("1300");
        u.stage.keys(&[Key::Enter]);
        u.wait(9900);
        assert!(rings(&u));
        answer(&mut u, 'x');
        u.stage.open(Id::Clock, 1);
        let w = alarms(&u)[0];
        assert_eq!((w.on, w.waits(), w.again), (false, true, Some(12 * 60 + 10)));
        u
    };
    // A new name keeps it, and it rings by that.
    let mut u = snoozed();
    u.stage.keys(&[Key::Enter]);
    u.stage.type_text(" is ready");
    u.stage.keys(&[Key::Down]);
    assert!(alarms(&u)[0].waits());
    u.wait(9 * 60_000);
    assert!(rings(&u));
    assert_eq!(u.stage.sys.alarm().unwrap().title, "Tea is ready");

    // The switch ends it.
    let mut u = snoozed();
    u.stage.keys(&[Key::Char(' ')]);
    assert!(!alarms(&u)[0].waits());
    u.wait(10 * 60_000);
    assert!(!rings(&u));

    // Deleted it is silent; with Undo it rings.
    for undo in [false, true] {
        let mut u = snoozed();
        u.stage.keys(&[Key::Command('T')]);
        if undo {
            u.stage.keys(&[Key::Command('Z')]);
        }
        u.wait(10 * 60_000);
        assert_eq!(rings(&u), undo);
    }

    // A time put anew counts, and not the snooze.
    let mut u = snoozed();
    u.stage.keys(&[Key::Enter, Key::Down, Key::Enter]);
    u.stage.type_text("1230");
    u.stage.keys(&[Key::Enter]);
    u.wait(10 * 60_000);
    assert!(!rings(&u));
    assert_eq!(u.stage.sys.next_alarm(), Some(NOW + 30 * 60));
}

#[test]
fn cities_are_added_moved_and_deleted() {
    let p = Parts::new();
    let mut u = Unit::start(&p, Some(NOW));
    let add = |u: &mut Unit, what: &str| {
        u.stage.keys(&[Key::Command('N')]);
        assert_eq!(u.stage.shell.screen(), Id::Zone);
        u.stage.type_text(what);
        u.stage.keys(&[Key::Enter]);
    };
    u.stage.open(Id::Clock, 0);
    for what in ["kolkata", "auckland", "los an"] {
        add(&mut u, what);
        assert_eq!(u.stage.shell.screen(), Id::Clock);
    }
    assert_eq!(towns(&u), ["Kolkata", "Auckland", "Los Angeles"]);
    let ahead = |u: &Unit| (0..3).map(|i| u.stage.sys.city(i).unwrap().ahead).collect::<Vec<_>>();
    assert_eq!(ahead(&u), [330, 780, -420]);
    // The owner's own zone is no other than before.
    assert_eq!(u.stage.sys.now().minutes(), 720);
    // The same twice is no use.
    add(&mut u, "kolkata");
    assert_eq!((u.stage.shell.screen(), towns(&u).len()), (Id::Zone, 3));
    u.stage.open(Id::Clock, 0);

    // Up and down; the ends say why not.
    u.stage.keys(&[Key::Down, Key::Down, Key::Command('U')]);
    assert_eq!(towns(&u), ["Auckland", "Kolkata", "Los Angeles"]);
    u.stage.keys(&[Key::Command('U')]);
    assert_eq!(towns(&u), ["Auckland", "Kolkata", "Los Angeles"]);
    u.stage.keys(&[Key::Command('D'), Key::Command('D'), Key::Command('D')]);
    assert_eq!(towns(&u), ["Kolkata", "Los Angeles", "Auckland"]);
    u.stage.keys(&[Key::Command('T')]);
    assert_eq!(towns(&u), ["Kolkata", "Los Angeles"]);
    u.stage.keys(&[Key::Command('Z')]);
    assert_eq!(towns(&u), ["Kolkata", "Los Angeles", "Auckland"]);
    // By touch: a tap opens the menu of that city.
    u.stage.tap(60, 152 + 33 + 16);
    u.stage.keys(&[Key::Down, Key::Down, Key::Down, Key::Enter]);
    assert_eq!(towns(&u), ["Kolkata", "Auckland"]);
    u.wait(5000);

    let mut u = Unit::start(&p, Some(NOW + 60));
    assert_eq!(towns(&u), ["Kolkata", "Auckland"]);
    u.stage.open(Id::Clock, 0);
    for what in ["oslo", "tokyo", "paris", "berlin", "new york", "london"] {
        add(&mut u, what);
    }
    assert_eq!(towns(&u).len(), Cities::MOST);
    add(&mut u, "madrid");
    assert_eq!(towns(&u).len(), Cities::MOST);
    // Without any there is nothing left after a restart either.
    for _ in 0..Cities::MOST {
        u.stage.keys(&[Key::Command('T')]);
    }
    u.wait(5000);
    assert!(towns(&Unit::start(&p, Some(NOW + 120))).is_empty());
}

#[test]
fn a_timer_takes_any_length_and_begins_again() {
    let mut u = Unit::start(&Parts::new(), Some(NOW));
    u.stage.open(Id::Clock, 2);
    // Nothing to go on with yet.
    u.stage.tap(40, 303);
    assert_eq!(u.stage.sys.timer(), Timer::default());
    u.stage.tap(200, 303);
    u.stage.type_text("1:30");
    u.stage.keys(&[Key::Enter]);
    assert_eq!((u.stage.sys.timer().all, u.stage.sys.timer().running), (5400, true));
    u.stage.keys(&[Key::Command('O')]);
    u.stage.type_text("1");
    u.stage.keys(&[Key::Enter]);
    u.wait(61_000);
    assert!(rings(&u));
    answer(&mut u, 's');
    assert_eq!((u.stage.shell.screen(), u.stage.sys.timer().left), (Id::Clock, 0));
    u.stage.tap(40, 303);
    assert_eq!((u.stage.sys.timer().left, u.stage.sys.timer().running), (60, true));
}

/// With the motor off an alarm is heard in headphones at best. Each way to set
/// one says so, and so does the switch.
#[test]
fn an_alarm_that_is_easily_missed_says_so() {
    for (audio, shakes) in [(false, false), (true, false), (false, true), (true, true)] {
        let mute = !shakes;
        let mut u = Unit::start(&Parts::new(), Some(NOW));
        u.stage.sys.rest.audio = audio;
        // The switch itself: the row is there, and the motor was on.
        assert_eq!(u.stage.sys.pref(Pref::Vibrate), 1);
        assert!(u.stage.sys.built(Feature::Pref(Pref::Vibrate)));
        if !shakes {
            u.stage.open(Id::SettingsPage, 2);
            assert!(u.stage.says(EN.vibrate_note));
            let row = if audio { 2 } else { 1 };
            u.stage.keys(&vec![Key::Down; row]);
            u.stage.keys(&[Key::Enter]);
            assert_eq!((u.stage.sys.pref(Pref::Vibrate), u.stage.says(EN.missed_all)), (0, mute));
        }
        let warns = |u: &mut Unit| {
            let yes = u.stage.says(EN.missed_set);
            u.wait(3000);
            assert!(!u.stage.says(EN.missed_set));
            yes
        };

        make(&mut u, "7", "");
        assert_eq!((warns(&mut u), u.stage.says(EN.missed)), (mute, mute));
        // Off is quiet, on again is not. Silence is not about alarms.
        u.stage.sys.set_flag(Flag::Silent, true);
        u.stage.tap(214, 200);
        assert_eq!((alarms(&u)[0].on, warns(&mut u), u.stage.says(EN.missed)), (false, false, false));
        u.stage.tap(214, 200);
        assert_eq!((alarms(&u)[0].on, warns(&mut u)), (true, mute));
        // The switch in the list.
        u.stage.open(Id::Clock, 1);
        u.stage.keys(&[Key::Char(' ')]);
        assert!(!warns(&mut u));
        u.stage.keys(&[Key::Char(' ')]);
        assert_eq!(warns(&mut u), mute);

        // A timer: its buttons, and going on after a pause.
        u.stage.open(Id::Clock, 2);
        u.stage.tap(40, 205);
        assert_eq!((u.stage.sys.timer().running, warns(&mut u)), (true, mute));
        u.stage.tap(40, 303);
        assert_eq!((u.stage.sys.timer().running, warns(&mut u)), (false, false));
        u.stage.tap(40, 303);
        assert_eq!((u.stage.sys.timer().running, warns(&mut u)), (true, mute));

        // An event and a task. It starts tomorrow: an alarm that is over
        // says that instead.
        let now = u.stage.sys.now().moment();
        let id = u.stage.sys.add(Record::Event, Moment { day: now.day + 1, ..now });
        u.stage.open(Id::EventEdit, id);
        u.stage.tap(100, 160);
        u.stage.keys(&[Key::Down, Key::Down, Key::Enter]);
        assert_eq!((u.stage.sys.times(id).unwrap().alarms.as_slice().len(), warns(&mut u)), (1, mute));
        let id = u.stage.sys.add(Record::Task, u.stage.sys.now().moment());
        u.stage.open(Id::TaskEdit, id);
        u.stage.tap(100, 160);
        u.stage.type_text("9");
        u.stage.keys(&[Key::Enter]);
        assert_eq!((u.stage.sys.task(id).unwrap().remind, warns(&mut u)), (Some(540), mute));
    }
}
