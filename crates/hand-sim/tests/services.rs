//! What rings, and what programs in Rune can do outside their own page. The
//! tests with programs need the real Rune, see `rune.rs`.

use hand_apps::Id;
use hand_apps::services::{
    Agenda, Bench as _, Clocks, Device as _, Flag, Lock, LockStyle, Maps, Permission, Pref, Programs, RunState,
    Settings as _, Tape as _, Test, Tested, Trash, Vault, Verdict, Wake, Waste,
};
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::rune::built;
use hand_sim::script;
use hand_system::rune::{Arrival, Order};
use hand_ui::Key;

fn boot(disk: &Disk) -> Sim<Real> {
    let mut s = Sim::new(start(disk.clone(), Vec::new()).unwrap());
    s.started();
    s
}

fn real(disk: &Disk) -> Option<Sim<Real>> {
    let engine = built()?;
    let mut s = boot(disk);
    s.use_rune(&engine).unwrap();
    // The one alarm of the samples that is on.
    s.stage.sys.set_wake(0, &Wake::default());
    Some(s)
}

/// Waits until `done`, and says yes to whatever a program asks meanwhile.
fn until(s: &mut Sim<Real>, what: &str, done: impl Fn(&Sim<Real>) -> bool) {
    for _ in 0..200 {
        if done(s) {
            return;
        }
        s.wait(100);
        if !s.stage.sys.is_waking() {
            s.stage.sys.stage(&mut |session, _, services, _| session.agree(services, true));
        }
    }
    let r = s.stage.sys.report().unwrap();
    panic!("{what}: {:?} {:?} {:?}", s.stage.sys.progress(), r.flaws(), r.failure);
}

/// Runs a program to its end; what it printed.
fn run(s: &mut Sim<Real>, id: u32) -> Vec<String> {
    s.stage.open(Id::Code, id);
    s.stage.keys(&[Key::Command('R')]);
    until(s, "the end", |s| s.stage.sys.progress() == (id, RunState::Ended));
    s.wait(300);
    let r = s.stage.sys.report().unwrap();
    (0..r.lines()).map(|i| r.line(i).unwrap().text.to_string()).collect()
}

/// After the first moment, in which nobody has seen what rings.
fn answer(s: &mut Sim<Real>, key: char) {
    s.wait(1000);
    s.stage.keys(&[Key::Char(key)]);
}

fn rings(s: &Sim<Real>) -> Option<(String, String)> {
    let a = s.stage.sys.alarm().filter(|_| s.stage.shell.screen() == Id::Alarm)?;
    Some((a.title.to_string(), a.note.to_string()))
}

fn banner(s: &mut Sim<Real>) -> bool {
    // The black line below a banner; there is none in the launcher.
    let all: Vec<bool> = hand_sim::pixels(s.stage.frame()).collect();
    (20..220).all(|x| !all[43 * 240 + x])
}

#[test]
fn the_clock_rings() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let none = Wake::default();
    // It is Thursday the 24th, 10:41. One that is turned on for a time that
    // is over rings tomorrow.
    for i in 0..3 {
        s.stage.sys.set_wake(i, &none);
    }
    let sys = &mut s.stage.sys;
    sys.set_wake(0, &Wake { minute: 640, name: "Once".into(), day: 20_811, on: true, ..none });
    assert_eq!(sys.wake(0).unwrap().day, 20_812);
    sys.set_wake(1, &Wake { minute: 645, name: "Often".into(), days: 0b11000, on: true, ..none });
    s.wait(2000);
    drop(s);

    // It was off for five minutes, and what rang then is over.
    let mut s = boot(&disk);
    s.forward(5);
    assert_eq!(rings(&s), Some(("Often".into(), String::new())));
    answer(&mut s, 'x');
    assert_eq!(rings(&s), None);
    // The second before the answer counts as well.
    let now = 20_811 * 86_400 + 646 * 60 + 1;
    assert_eq!(s.stage.sys.next_alarm(), Some(now + 9 * 60));
    s.forward(9);
    assert_eq!(rings(&s).unwrap().0, "Often");
    answer(&mut s, 's');
    s.forward(60);
    assert_eq!(rings(&s), None);

    // Tomorrow both, five minutes apart; the one for once is off then.
    s.forward(22 * 60 + 45);
    assert_eq!(rings(&s).unwrap().0, "Once");
    answer(&mut s, 's');
    assert!(!s.stage.sys.wake(0).unwrap().on);
    // Three days later the week is not caught up with.
    s.forward(4 * 24 * 60);
    assert_eq!(rings(&s).unwrap().0, "Often");
    answer(&mut s, 's');
    s.wait(1000);
    assert_eq!(rings(&s), None);
}

#[test]
fn the_timer_rings_and_the_stopwatch_counts() {
    let mut s = boot(&Disk::new());
    s.stage.sys.start_timer(60);
    s.wait(20_000);
    s.stage.sys.pause_timer(true);
    s.wait(30_000);
    assert_eq!((s.stage.sys.timer().left, s.stage.sys.timer().running), (40, false));
    s.stage.sys.pause_timer(false);
    s.wait(39_000);
    assert_eq!((rings(&s), s.stage.sys.timer().left), (None, 1));
    s.wait(1500);
    assert_eq!(rings(&s).unwrap().0, "The time is over");
    assert_eq!((s.stage.sys.timer().left, s.stage.sys.timer().running), (0, false));
    answer(&mut s, 's');

    // It goes on over a power cut, and one that stands still stands still.
    for (minutes, pause) in [(5, false), (2, true)] {
        let disk = Disk::new();
        let mut t = boot(&disk);
        t.stage.sys.start_timer(300);
        t.wait(10_000);
        t.stage.sys.pause_timer(pause);
        t.wait(2000);
        drop(t);
        let mut t = boot(&disk);
        t.wait(100);
        // The simulator's clock begins anew.
        assert_eq!((t.stage.sys.timer().left, t.stage.sys.timer().running), (if pause { 290 } else { 300 }, !pause));
        t.forward(minutes);
        assert_eq!(rings(&t).is_some(), !pause);
    }

    let sys = &mut s.stage.sys;
    sys.run_stopwatch(true);
    s.wait(1500);
    s.stage.sys.add_lap();
    s.wait(1000);
    s.stage.sys.run_stopwatch(false);
    s.wait(5000);
    let w = s.stage.sys.stopwatch();
    assert_eq!((w.tenths, w.running, w.laps, s.stage.sys.lap(0)), (25, false, 1, (15, 15)));
}

const TEA: &str = r#"pub fn main() {
    let now = clock::now();
    clock::alarm(now + 300, "Tea is ready");
    for i in 0..7 { clock::alarm(now + 3600 + i, "Later"); }
    clock::alarm(now + 9000, "One more");
}
"#;

/// The owner sets a timer and an alarm by keys, locks the device and leaves it.
/// Asleep nobody asks four times a second whether something is due: each has to
/// be woken for, and to the second.
#[test]
fn what_is_due_rings_out_of_sleep() {
    for locks in [false, true] {
        let mut s = boot(&Disk::new());
        for i in 0..3 {
            s.stage.sys.set_wake(i, &Wake::default());
        }
        // The rules let nothing sleep right after a start.
        s.wait(100_000);
        s.stage.open(Id::Clock, 2);
        s.stage.keys(&[Key::Command('O')]);
        s.stage.type_text("7");
        s.stage.keys(&[Key::Enter]);
        assert!(s.stage.sys.timer().running);
        let set = s.stage.now;
        s.stage.open(Id::Clock, 1);
        s.stage.keys(&[Key::Command('N')]);
        s.stage.type_text("1100");
        s.stage.keys(&[Key::Enter]);
        s.stage.type_text("Tea");
        s.stage.keys(&[Key::Enter]);
        if locks {
            s.stage.keys(&[Key::Lock]);
        }
        // Typed words are stored as when awake.
        s.wait(1500);

        let rang = |s: &Sim<Real>| s.stage.shell.screen() == Id::Alarm;
        let d = s.doze(3_600_000, rang);
        // The services count whole seconds, asleep or not.
        let late = s.stage.now.cast_signed() - (set + 7 * 60_000).cast_signed();
        assert!(rang(&s) && (-1000..=1000).contains(&late), "locked {locks}: {:?}, {late} ms, {d:?}", rings(&s));
        assert_eq!(rings(&s).unwrap().0, "The time is over");
        assert!(d.asleep * 100 > d.passed * 98, "{d:?}");
        answer(&mut s, 's');

        // The alarm rings at eleven, after nine minutes more, and is over then.
        let minute = |s: &Sim<Real>| s.stage.sys.now().minutes();
        for due in [660, 669] {
            let d = s.doze(3_600_000, rang);
            assert!(rang(&s), "locked {locks}: {d:?}");
            assert_eq!((rings(&s).unwrap().0.as_str(), minute(&s)), ("Tea", due));
            answer(&mut s, 'x');
        }
        let d = s.doze(9 * 60_000 + 1000, rang);
        assert!(rang(&s), "{d:?}");
        answer(&mut s, 's');

        // For the rest of the day it wakes for little more than the minute.
        let d = s.doze(8 * 3_600_000, rang);
        assert!(!rang(&s) && d.wakes <= 8 * 60 * 3, "{d:?}");
        assert!(d.asleep * 1000 > d.passed * 995, "{d:?}");
        assert_eq!(minute(&s), 678 + 480);
    }
}

/// Its alarm rings no louder than the owner's own ones.
#[test]
fn a_program_that_sets_an_alarm_without_the_motor_says_so() {
    let disk = Disk::new();
    let Some(mut s) = real(&disk) else { return };
    let missed = hand_apps::strings::EN.missed_set;
    let id = s.stage.sys.create_program("Kettle", "pub fn main() { clock::alarm(clock::now() + 300, \"Tea\"); }\n");
    for shakes in [true, false] {
        s.stage.sys.set_pref(Pref::Vibrate, shakes.into());
        assert!(run(&mut s, id.unwrap()).is_empty());
        let mut told = false;
        for _ in 0..10 {
            told |= s.stage.says(missed);
            s.wait(50);
        }
        assert_eq!(told, !shakes);
    }
}

#[test]
fn an_alarm_of_a_program_outlives_a_power_cut() {
    let disk = Disk::new();
    let Some(mut s) = real(&disk) else { return };
    let id = s.stage.sys.create_program("Kettle", TEA).unwrap();
    assert_eq!(run(&mut s, id), ["This app has set 8 times already"]);
    let late = s.stage.sys.create_program("Late", "pub fn main() { clock::alarm(clock::now() - 5, \"Gone\"); }\n");
    assert_eq!(run(&mut s, late.unwrap()), ["This time is over"]);
    s.wait(1500);
    let at = s.stage.sys.next_alarm().unwrap();
    drop(s);

    let mut s = boot(&disk);
    s.stage.sys.set_wake(0, &Wake::default());
    assert_eq!(s.stage.sys.next_alarm(), Some(at));
    s.forward(6);
    // Whose it is says HandOS.
    assert_eq!(rings(&s), Some(("Tea is ready".into(), "Kettle, an app".into())));
    answer(&mut s, 's');
    // What lies in the trash is silent, and comes back with its alarms.
    s.stage.sys.trash_program(id);
    s.forward(90);
    assert_eq!(rings(&s), None);
    assert!(s.stage.sys.bring_back(Waste::Program, id));
    s.wait(200);
    assert_eq!(rings(&s).unwrap().0, "Later");
}

const DAYS: &str = r#"pub fn start() { #{ n: 0 } }
pub fn view(s) { ui::page("Days", [ui::text(s.n)]).button("Go", go) }
fn go(s) { clock::wake(clock::now() + 600)?; Ok(()) }
pub fn wake(s) {
    s.n += 1;
    ui::badge(s.n);
    if s.n == 3 { let a = [1]; s.n = a[5]; }
    ui::banner(`Day ${s.n}`);
    println!("not for the report");
    clock::wake(clock::now() + 600)?;
    Ok(())
}
"#;

#[test]
fn a_program_wakes_without_a_screen() {
    let disk = Disk::new();
    let Some(mut s) = real(&disk) else { return };
    let id = s.stage.sys.create_program("Days", DAYS).unwrap();
    s.stage.sys.set_in_launcher(id, true);
    s.stage.open(Id::RuneApp, id);
    until(&mut s, "the page", |s| s.stage.sys.progress().1 == RunState::Open);
    s.wait(300);
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "the permission", |s| s.stage.sys.next_alarm().is_some());
    s.stage.keys(&[Key::Backspace]);
    until(&mut s, "the end", |s| s.stage.sys.progress().1 == RunState::Ended);
    s.stage.keys(&[Key::Home]);
    s.wait(1500);
    drop(s);

    let mut s = real(&disk).unwrap();
    assert!(!banner(&mut s));
    s.forward(11);
    until(&mut s, "the first day", |s| s.stage.sys.program_by(id).unwrap().badge == 1 && !s.stage.sys.is_waking());
    // Nobody saw a program run.
    assert_eq!((s.stage.sys.progress().0, s.stage.sys.report().unwrap().lines()), (0, 0));
    assert_eq!(s.stage.shell.screen(), Id::Launcher);
    // The banner stays until somebody is there, and five seconds more.
    s.wait(9000);
    assert!(banner(&mut s));
    s.stage.keys(&[Key::Down]);
    s.wait(4000);
    assert!(banner(&mut s));
    s.wait(1500);
    assert!(!banner(&mut s));

    // Again. A tap opens the app, which has the state of its `wake`.
    s.forward(10);
    until(&mut s, "the second day", |s| s.stage.sys.program_by(id).unwrap().badge == 2 && !s.stage.sys.is_waking());
    s.wait(500);
    s.stage.tap(120, 20);
    until(&mut s, "the app", |s| s.stage.sys.progress() == (id, RunState::Open));
    assert_eq!(s.stage.shell.screen(), Id::RuneApp);

    // While it is open, its `wake` waits. The third has an error.
    s.forward(11);
    s.wait(1000);
    assert_eq!(s.stage.sys.program_by(id).unwrap().badge, 2);
    // An app that is only covered gives way.
    s.stage.keys(&[Key::Home]);
    until(&mut s, "the third day", |s| s.stage.sys.program_by(id).unwrap().badge == 3 && !s.stage.sys.is_waking());
    s.wait(500);
    assert!(banner(&mut s));
    assert_eq!(s.stage.sys.next_alarm(), None);
}

#[test]
fn a_wake_that_is_not_allowed_any_more_does_not_run() {
    let Some(mut s) = real(&Disk::new()) else { return };
    let id = s.stage.sys.create_program("Days", DAYS).unwrap();
    s.stage.open(Id::RuneApp, id);
    until(&mut s, "the page", |s| s.stage.sys.progress().1 == RunState::Open);
    s.wait(300);
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "the permission", |s| s.stage.sys.next_alarm().is_some());
    s.stage.keys(&[Key::Home]);
    s.stage.sys.close_program();
    until(&mut s, "the end", |s| s.stage.sys.progress().1 == RunState::Ended);
    let row = (0..).find(|i| s.stage.sys.access(id, *i).unwrap().what == Permission::Wake).unwrap();
    assert!(s.stage.sys.next_alarm().is_some());
    s.stage.sys.set_access(id, row, false);
    s.forward(11);
    s.wait(1000);
    assert_eq!((s.stage.sys.program_by(id).unwrap().badge, s.stage.sys.next_alarm()), (0, None));
}

#[test]
fn a_strangers_wake_waits_for_the_vault_and_no_code_is_compared_meanwhile() {
    let Some(mut s) = real(&Disk::new()) else { return };
    let source = r#"pub fn view(s) { ui::page("P", []).button("Go", go) }
fn go(s) { clip::set("theirs"); gps::last(); clock::wake(clock::now() + 60)?; Ok(()) }
pub async fn wake(s) {
    if clip::get().is_none() { ui::badge(1); }
    loop { gps::here().await; }
}
"#;
    let mut uses = hand_rune_abi::calls::Permissions::default();
    uses.set(Permission::Wake, true);
    uses.set(Permission::Gps, true);
    let a = Arrival { name: "Tides", source, uses, from: Some(("Sam", "by mesh")), ..Arrival::default() };
    let id = s.stage.sys.receive_program(&a).unwrap();
    s.stage.sys.keep_parcel(true);
    s.stage.sys.set_code("", LockStyle::Pin, "2468", false);
    s.wait(300);
    assert_eq!(s.stage.sys.lock_style(), LockStyle::Pin);
    s.stage.sys.run_program(id, false);
    until(&mut s, "the page", |s| s.stage.sys.progress().1 == RunState::Open);
    s.stage.open(Id::RuneApp, id);
    s.wait(300);
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "the permission", |s| s.stage.sys.next_alarm().is_some());
    s.stage.keys(&[Key::Home]);
    until(&mut s, "the end", |s| s.stage.sys.progress().1 == RunState::Ended);

    s.stage.sys.try_code(Lock::Vault, "2468");
    s.wait(300);
    assert!(s.stage.sys.is_open(Lock::Vault));
    s.forward(2);
    s.wait(1000);
    assert_eq!((s.stage.sys.is_waking(), s.stage.sys.is_open(Lock::Vault)), (false, true));
    s.stage.open(Id::Find, 0);
    s.stage.type_text("Quokka");
    s.stage.keys(&[Key::Command('A'), Key::Command('C')]);
    s.stage.sys.close(Lock::Vault);
    s.stage.sys.close(Lock::Notes);
    s.stage.sys.rest.gps = true;
    until(&mut s, "the wake", |s| s.stage.sys.program_by(id).unwrap().badge == 1);
    assert!(s.stage.sys.is_waking() && !s.stage.sys.stranger_runs());
    // It would go on for two minutes; now it gets three seconds.
    s.stage.sys.try_code(Lock::Vault, "2468");
    assert!(!s.stage.sys.code_waits());
    until(&mut s, "the vault", |s| s.stage.sys.is_open(Lock::Vault));
    assert!(!s.stage.sys.is_waking());
    // What the owner had copied is still there.
    s.stage.keys(&[Key::Command('V'), Key::Command('V')]);
    let mut text = String::new();
    s.stage.sys.clip_news(&mut |t| text = format!("{t:?}"));
    assert_eq!(text, "");
}

#[test]
fn a_program_leads_to_other_screens_and_uses_the_board() {
    let Some(mut s) = real(&Disk::new()) else { return };
    let source = r#"pub fn view(s) {
    ui::page("P", []).button("A", a).button("B", b).button("C", c)
}
fn a(s) { nav::app(" calendar "); }
fn b(s) { map::show(#{ lat: 38.89, lon: -77.03 }, "Home"); }
fn c(s) {
    buzz::play([100, 50, 100]);
    sound::beep(440, 200);
    store::write("bell.wav", "RIFF");
    sound::play("bell.wav");
    println!("done");
}
"#;
    let id = s.stage.sys.create_program("Ways", source).unwrap();
    let open = |s: &mut Sim<Real>| {
        s.stage.open(Id::RuneApp, id);
        until(s, "the page", |s| s.stage.sys.progress() == (id, RunState::Open));
        s.wait(300);
    };
    open(&mut s);
    s.stage.tap(18, 303);
    until(&mut s, "the calendar", |s| s.stage.shell.screen() == Id::Calendar);
    // The way back leads to the program.
    s.stage.keys(&[Key::Backspace]);
    s.wait(300);
    assert_eq!((s.stage.shell.screen(), s.stage.sys.progress()), (Id::RuneApp, (id, RunState::Open)));
    s.stage.tap(50, 303);
    until(&mut s, "the map", |s| s.stage.shell.screen() == Id::Maps);
    let at = s.stage.sys.map_place().0.lat_lon();
    assert!((at.lat - 388_900_000).abs() < 100 && (at.lon + 770_300_000).abs() < 100, "{at:?}");

    for silent in [false, true] {
        s.stage.home();
        s.stage.sys.set_flag(Flag::Silent, silent);
        open(&mut s);
        s.stage.tap(80, 303);
        until(&mut s, "the output", |s| s.stage.sys.report().unwrap().lines() == 1);
        let mut times = [0; 16];
        times[..3].copy_from_slice(&[100, 50, 100]);
        let orders: Vec<_> = std::iter::from_fn(|| s.stage.sys.take_order()).collect();
        let play = Order::Play { program: id, name: "bell.wav".into() };
        let all = [Order::Buzz(times), Order::Beep { hertz: 440, ms: 200 }, play];
        assert_eq!(orders, all[..if silent { 1 } else { 3 }]);
        assert_eq!(s.stage.sys.sound(id, "bell.wav", <[u8]>::to_vec).unwrap(), b"RIFF");
        s.stage.sys.stage(&mut |_, _, services, _| {
            assert!(services.play("other.wav").is_err() && !services.open_app("Nothing"));
            assert!(!services.open_app("ways") && services.open_app("maps"));
        });
        s.stage.sys.close_program();
        until(&mut s, "the end", |s| s.stage.sys.progress().1 == RunState::Ended);
    }

    // With Vibrate off a program does not get at the motor either.
    s.stage.home();
    s.stage.sys.set_pref(Pref::Vibrate, 0);
    open(&mut s);
    s.stage.tap(80, 303);
    until(&mut s, "the output", |s| s.stage.sys.report().unwrap().lines() == 1);
    assert!(!std::iter::from_fn(|| s.stage.sys.take_order()).any(|o| matches!(o, Order::Buzz(_))));
}

/// The line that was half typed, the tape and the memory, on every page.
#[test]
fn the_calculator_is_as_it_was_left() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let play = |s: &mut Sim<Real>, what: &str| script::run(s, what, 1).unwrap();
    play(&mut s, "open calculator; type 6*7=; type 1/3=; wait 100; tap 214 228");
    let long = "123456789+".repeat(4);
    for _ in 0..9 {
        play(&mut s, &format!("type {long}1="));
    }
    play(&mut s, "type 5*");
    let tape = |s: &Sim<Real>| (0..).map_while(|i| s.stage.sys.tape(i)).collect::<Vec<_>>();
    let (before, state) = (tape(&s), s.stage.sys.calc());
    assert_eq!((before.len(), state.memory > 0.0), (8, true));
    s.switch_off().unwrap();
    let mut s = boot(&disk);
    assert_eq!((s.stage.sys.calc(), s.stage.sys.calc_line(0).as_str()), (state, "5 × "));
    // As much of the tape as one value of the store holds.
    let after = tape(&s);
    assert!((5..=8).contains(&after.len()) && before.starts_with(&after), "{}", after.len());
    // Cleared is cleared.
    play(&mut s, "open calculator; wait 100; tap 100 303");
    s.switch_off().unwrap();
    assert_eq!(tape(&boot(&disk)), []);
}

/// The card is really written; what was found is there after a restart.
#[test]
fn the_hardware_test_is_kept() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let play = |s: &mut Sim<Real>, what: &str| script::run(s, what, 1).unwrap();
    assert_eq!(s.stage.sys.tested(), Tested::default());
    s.stage.open(Id::HardwareStep, Test::Card as u32);
    play(&mut s, "wait 5000");
    let found = s.stage.sys.tested();
    assert_eq!(found.found[Test::Card as usize], Verdict::Passed, "{:?}", s.stage.sys.finding(Test::Card));
    assert!(found.day.is_some());
    s.stage.open(Id::Launcher, 0);
    s.switch_off().unwrap();
    assert_eq!(boot(&disk).stage.sys.tested(), found);
}
