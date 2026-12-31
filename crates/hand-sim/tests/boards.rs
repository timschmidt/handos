//! Bluetooth keyboards as the owner meets them: from the settings to what they
//! type, through the screens and the services of the device. The radio and the
//! keyboards are invented, see `hand_sim::boards`.

use hand_apps::services::*;
use hand_apps::{Id, zones};
use hand_sim::machine::{Disk, Sim, Unit, audio_model, start_unit, with_bluetooth};
use hand_sim::script;
use hand_system::keyboards::TIRED_MS;
use hand_ui::Key;
use std::time::Duration;

fn boot(disk: &Disk) -> Sim<Unit> {
    let mut s = Sim::new(start_unit(disk.clone(), Vec::new(), with_bluetooth).unwrap());
    s.started();
    // Whoever has just got the device is asked where it is.
    s.stage.sys.set_pref(Pref::Zone, zones::NONE);
    s
}

fn boot_open(disk: &Disk) -> Sim<Unit> {
    let mut s = boot(disk);
    s.stage.open(Id::Launcher, 0);
    s
}

fn play(s: &mut Sim<Unit>, script: &str) {
    script::run(s, script, 1).unwrap();
}

/// Up to the sheet of the keyboard in this row of the list.
fn call(s: &mut Sim<Unit>, row: i32) {
    s.stage.sys.set_radio(Radio::Bluetooth, true);
    play(s, "open bluetooth; wait 300; tap 60 304; wait 1000");
    assert!(s.stage.says("Keys One") && s.stage.says("Pocket Keys") && s.stage.says("Old Board"));
    play_on(s, &format!("tap 80 {}; wait 1000", 70 + 36 * row));
    assert_eq!(s.stage.shell.sheet(), Some(Id::KeyboardPair));
}

/// The script goes on where the last one stopped: `run` begins at the launcher.
fn play_on(s: &mut Sim<Unit>, script: &str) {
    let (id, sheet) = (s.stage.shell.screen(), s.stage.shell.sheet());
    for line in script.split("; ") {
        let (word, rest) = line.split_once(' ').unwrap();
        match word {
            "wait" => s.wait(rest.parse().unwrap()),
            "tap" => {
                let (x, y) = rest.split_once(' ').unwrap();
                s.stage.tap(x.parse().unwrap(), y.parse().unwrap());
                s.beat();
            }
            _ => panic!("{line} on {id:?} {sheet:?}"),
        }
    }
}

/// Keys of the outer keyboard, wherever the device is.
fn board(s: &mut Sim<Unit>, keys: &str) {
    for chord in keys.split_whitespace() {
        let all: Vec<_> = chord.split('+').map(|k| hand_sim::boards::usage(k).unwrap()).collect();
        let down = all.iter().map(|k| (*k, true));
        for (k, d) in down.chain(all.iter().rev().map(|k| (*k, false))) {
            assert!(s.boards.key(k, d) || !d, "{chord}: nobody hears it");
            s.wait(20);
        }
    }
}

fn with_board(disk: &Disk) -> Sim<Unit> {
    let mut s = boot_open(disk);
    call(&mut s, 0);
    // The number is shown, but not read aloud.
    assert!(s.stage.says("Type this on") && !s.stage.says("402718"));
    assert_eq!(s.stage.sys.keyboard_step().map(|k| k.1), Some(KeyboardStep::Passkey(402_718)));
    board(&mut s, "4 0 2 7 1 8 enter");
    s.wait(1000);
    assert_eq!((s.stage.shell.sheet(), s.stage.shell.screen()), (None, Id::Bluetooth));
    assert!(s.stage.says("Connected"));
    s
}

#[test]
fn paired_through_the_screens_it_types_everywhere() {
    let disk = Disk::new();
    let mut s = with_board(&disk);
    s.stage.open(Id::Find, 0);
    board(&mut s, "shift+h e l l o space 7");
    assert!(s.stage.says("Hello 7"));
    // Out of reach with a key held, which stops there.
    s.boards.key(4, true);
    s.boards.go();
    s.wait(3000);
    assert!(s.stage.says("Hello 7a"));
    s.boards.come();
    s.wait(1000);
    board(&mut s, "b");
    assert!(s.stage.says("Hello 7ab"));
    s.switch_off().unwrap();
    drop(s);

    // After a restart it comes back by itself.
    let mut s = boot_open(&disk);
    s.wait(2000);
    s.stage.open(Id::Find, 0);
    board(&mut s, "o n c e");
    assert!(s.stage.says("once"));
}

#[test]
fn only_a_checked_one_pairs_without_a_question() {
    let mut s = boot_open(&Disk::new());
    call(&mut s, 2);
    assert!(s.stage.says("It cannot pair in the safe way"));
    play_on(&mut s, "tap 120 222; wait 300");
    assert_eq!(s.stage.sys.keyboards(), 3, "nothing is paired");
    call(&mut s, 1);
    assert!(s.stage.says("Pair only if you are sure who is"));
    assert!(!s.boards.key(4, true) || s.stage.sys.keyboard(0).is_none_or(|k| !k.paired));
    play_on(&mut s, "wait 2000; tap 195 222; wait 1000");
    assert!(s.stage.says("Connected, not checked"));
    // A wrong number.
    let mut s = boot_open(&Disk::new());
    call(&mut s, 0);
    board(&mut s, "4 0 2 7 1 9 enter");
    s.wait(1000);
    assert!(s.stage.says("The number was"));
    assert!(!s.boards.key(4, true), "it is not connected");
}

/// After a start the built-in keys open the lock, since what pairing left is
/// sealed by it. From then on this keyboard may do so too.
#[test]
fn it_unlocks_but_not_the_first_time() {
    let disk = Disk::new();
    let mut s = with_board(&disk);
    s.stage.sys.set_code("", LockStyle::Pin, "2468", false);
    s.wait(1500);
    s.switch_off().unwrap();
    drop(s);

    let mut s = boot(&disk);
    s.wait(5000);
    assert!(!s.stage.sys.is_open(Lock::Device));
    s.boards.come();
    assert!(!s.boards.key(4, true), "nobody hears it yet");
    s.stage.type_text(" 2468");
    s.stage.keys(&[Key::Enter]);
    s.wait(2000);
    assert!(s.stage.sys.is_open(Lock::Device) && s.stage.shell.screen() == Id::Launcher);
    // It has been told of it by now, and comes when it is used.
    board(&mut s, "shift");

    let lock = |s: &mut Sim<Unit>| {
        s.stage.keys(&[Key::Lock]);
        s.wait(500);
        assert_eq!((s.stage.shell.screen(), s.stage.sys.is_open(Lock::Device)), (Id::Lock, false));
        board(s, "space");
        assert_eq!(s.stage.shell.screen(), Id::Pin);
    };
    lock(&mut s);
    let wrong = s.stage.sys.tries().wrong;
    board(&mut s, "1 1 1 1 enter");
    s.wait(1500);
    assert_eq!((s.stage.sys.tries().wrong, s.stage.sys.is_open(Lock::Device)), (wrong + 1, false));
    board(&mut s, "2 4 6 8 enter");
    s.wait(1500);
    assert!(s.stage.sys.is_open(Lock::Device));
}

/// On battery nothing listens for a keyboard that nobody uses.
#[test]
fn the_radio_stops_after_a_while() {
    let mut s = with_board(&Disk::new());
    s.stage.open(Id::Launcher, 0);
    s.wait(TIRED_MS + 2000);
    assert!(!s.boards.key(4, true));
    assert_eq!(&*s.stage.sys.radio(Radio::Bluetooth).detail, "Stopped to save battery");
}

#[test]
fn aeroplane_mode_ends_it_at_once() {
    let mut s = with_board(&Disk::new());
    s.stage.sys.set_flag(Flag::Aeroplane, true);
    s.wait(200);
    assert!(!s.boards.key(4, true));
}

/// What a program in the terminal gets of the special keys: `cat` shows it.
#[test]
fn the_terminal_gets_all_its_keys() {
    let mut all = start_unit(Disk::new(), Vec::new(), with_bluetooth).unwrap();
    all.1.allow_shell(&mut all.0, "/bin/cat".into());
    let mut s = Sim::new(all);
    s.started();
    s.stage.open(Id::Launcher, 0);
    call(&mut s, 0);
    board(&mut s, "4 0 2 7 1 8 enter");
    s.wait(1000);
    s.stage.open(Id::Hosts, 0);
    board(&mut s, "enter");
    s.wait(200);
    assert_eq!(s.stage.shell.screen(), Id::Terminal);
    board(&mut s, "x up left f5 ctrl+x alt+b esc tab z delete");
    let row = |s: &Sim<Unit>| s.stage.sys.console.row_text(0).trim_end().to_string();
    for _ in 0..3000 {
        if row(&s).ends_with("[3~") {
            break;
        }
        s.wait(10);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(row(&s).split_whitespace().collect::<Vec<_>>(), ["x^[[A^[[D^[[15~^X^[b^[", "z^[[3~"]);
}

/// The usual firmware has no such feature, and shows nothing of it.
#[test]
fn without_the_feature_nothing_speaks_of_it() {
    let mut s = Sim::new(start_unit(Disk::new(), Vec::new(), audio_model).unwrap());
    s.started();
    for open in ["settings", "panel", "settingspage 3"] {
        play(&mut s, &format!("open {open}; wait 300"));
        assert!(!s.stage.says("Bluetooth") && !s.stage.says("External keyboard"), "{open}");
    }
    let mut s = boot_open(&Disk::new());
    for (open, word) in [("radios", "Bluetooth"), ("panel", "Bluetooth")] {
        play(&mut s, &format!("open {open}; wait 300"));
        assert!(s.stage.says(word), "{open}");
    }
}
