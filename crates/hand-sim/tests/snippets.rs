//! Lines that are kept, and the width of the terminal, with keys alone and a
//! shell of this PC.

use hand_apps::Id;
use hand_apps::services::*;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_ui::Key;

fn boot(disk: &Disk) -> Sim<Real> {
    let mut all = start(disk.clone(), Vec::new()).unwrap();
    all.1.allow_shell(&mut all.0, "/bin/sh".into());
    let mut s = Sim::new(all);
    s.started();
    s
}

fn rows(s: &Sim<Real>) -> Vec<String> {
    (0..31).map(|y| s.stage.sys.console.row_text(y).trim_end().to_string()).collect()
}

fn until(s: &mut Sim<Real>, what: &str) {
    for _ in 0..3000 {
        s.wait(10);
        if rows(s).iter().any(|r| r == what) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("no {what:?} in {:#?}", rows(s));
}

fn keys(s: &mut Sim<Real>, keys: &[Key]) {
    for k in keys {
        s.stage.keys(&[*k]);
        s.wait(200);
    }
}

fn add(s: &mut Sim<Real>, line: &str) {
    keys(s, &[Key::Command('N')]);
    s.stage.type_text(line);
    keys(s, &[Key::Enter]);
}

fn all(s: &Sim<Real>) -> Vec<String> {
    (0..).map_while(|i| s.stage.sys.snippet(i)).map(|l| l.as_str().into()).collect()
}

#[test]
fn a_line_is_typed_and_runs_only_by_enter() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    s.stage.open(Id::Hosts, 0);
    keys(&mut s, &[Key::Enter]);
    s.stage.type_text("PS1='> '; stty size");
    keys(&mut s, &[Key::Enter]);
    until(&mut s, "21 40");
    keys(&mut s, &[Key::Command('P')]);
    assert!(s.stage.says("No snippets yet"));
    add(&mut s, "echo $((6*7)) once");
    add(&mut s, "echo two");
    add(&mut s, "echo three");
    assert_eq!(all(&s), ["echo $((6*7)) once", "echo two", "echo three"]);

    // Changed, deleted and brought back, and the order stays.
    keys(&mut s, &[Key::Down, Key::Command('E')]);
    s.stage.type_text(" 2");
    keys(&mut s, &[Key::Enter, Key::Command('T')]);
    assert_eq!(all(&s), ["echo $((6*7)) once", "echo three"]);
    keys(&mut s, &[Key::Command('Z')]);
    assert_eq!(all(&s)[1], "echo two 2");

    // It stands in the terminal, and nothing ran.
    keys(&mut s, &[Key::Up, Key::Up, Key::Enter]);
    assert_eq!(s.stage.shell.screen(), Id::Terminal);
    until(&mut s, "> echo $((6*7)) once");
    s.wait(500);
    assert!(!rows(&s).iter().any(|r| r == "42 once"));
    keys(&mut s, &[Key::Enter]);
    until(&mut s, "42 once");

    // Three widths, and each is told to the program.
    for (choice, size) in [(1, "15 30"), (2, "31 48"), (0, "21 40"), (2, "31 48")] {
        keys(&mut s, &[Key::Command('K')]);
        keys(&mut s, &[Key::Up; 3]);
        keys(&mut s, &vec![Key::Down; choice]);
        keys(&mut s, &[Key::Enter]);
        s.stage.type_text("clear; stty size");
        keys(&mut s, &[Key::Enter]);
        until(&mut s, size);
        if choice > 0 {
            let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
            s.stage.frame();
            hand_sim::script::run(&mut s, &format!("shot {}/columns{choice}.png", dir.display()), 1).unwrap();
        }
    }
    // On its side and back, it is as it was.
    keys(&mut s, &[Key::Command('W')]);
    assert_eq!(s.stage.sys.console_size(), (80, 28));
    keys(&mut s, &[Key::Command('W')]);
    assert_eq!(s.stage.sys.console_size(), (48, 31));

    // After a restart all of it is still there.
    s.wait(5_000);
    drop(s);
    let s = boot(&disk);
    assert_eq!(all(&s), ["echo $((6*7)) once", "echo two 2", "echo three"]);
    assert_eq!(s.stage.sys.console_size(), (48, 31));
}

#[test]
fn a_dead_terminal_takes_no_snippet() {
    let mut s = boot(&Disk::new());
    assert!(s.stage.sys.set_snippet(0, "echo lost"));
    s.stage.open(Id::Snippets, 0);
    keys(&mut s, &[Key::Enter]);
    assert!(s.stage.says("Connection closed"));
    assert_eq!(s.stage.shell.screen(), Id::Snippets);
    // No more than there is room for.
    (1..SNIPPETS).for_each(|i| assert!(s.stage.sys.set_snippet(i, "x")));
    add(&mut s, "one too many");
    assert!(s.stage.says("No room for more snippets"));
}

/// More hosts than a menu has rows, and only those that are reached directly.
#[test]
fn a_jump_host_is_chosen_by_keys() {
    let mut s = boot(&Disk::new());
    for i in 0..10 {
        let name = format!("host{i}");
        let via = (i == 1).then(|| s.stage.sys.host_id(0).unwrap());
        let address = "a.example.org".into();
        assert!(s.stage.sys.set_host(i, &HostForm { name: name.as_str().into(), address, via, ..HostForm::default() }));
    }
    s.stage.open(Id::HostEdit, 10);
    // A finger on the port is for the port.
    s.stage.tap(100, 105);
    s.wait(300);
    assert!(!s.stage.says("More hosts"));
    // Beside it, at the end of the number.
    keys(&mut s, &[Key::Right, Key::Enter]);
    assert!(s.stage.says("More hosts") && !s.stage.says("host1"));
    keys(&mut s, &[Key::Down; 7]);
    keys(&mut s, &[Key::Enter]);
    keys(&mut s, &[Key::Down, Key::Down, Key::Enter]);
    assert!(s.stage.says("Via host8"));
    assert_eq!(s.stage.sys.host_form(9).unwrap().via, s.stage.sys.host_id(8));
    keys(&mut s, &[Key::Enter, Key::Up, Key::Up, Key::Enter]);
    assert!(s.stage.says("Via: none"));
}
