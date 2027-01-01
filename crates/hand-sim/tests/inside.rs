//! The small shell of the device itself, with keys alone: what is on the card,
//! and what answers in the network, here on 127.0.0.1.

use hand_apps::Id;
use hand_apps::services::*;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_ui::{Key, Switch};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

fn boot() -> Sim<Real> {
    let mut all = start(Disk::new(), Vec::new()).unwrap();
    all.1.allow_ssh().unwrap();
    let mut s = Sim::new(all);
    s.started();
    s
}

fn rows(s: &Sim<Real>) -> Vec<String> {
    (0..21).map(|y| s.stage.sys.console.row_text(y).trim_end().to_string()).collect()
}

fn until(s: &mut Sim<Real>, what: &str) {
    for _ in 0..3000 {
        s.wait(10);
        if rows(s).iter().any(|r| r == what) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("no {what:?} in {:#?}", rows(s));
}

/// Types a line into an empty terminal, and waits for the next prompt.
fn run(s: &mut Sim<Real>, line: &str) -> Vec<String> {
    begin(s, line);
    for _ in 0..3000 {
        s.wait(10);
        let all = rows(s);
        let end = all.iter().rposition(|r| !r.is_empty()).unwrap();
        if end > 0 && all[end].ends_with('$') {
            return all[1..end].to_vec();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("{line:?} does not end: {:#?}", rows(s));
}

fn begin(s: &mut Sim<Real>, line: &str) {
    s.stage.keys(&[Key::Ctrl('l')]);
    s.wait(50);
    s.stage.type_text(line);
    s.stage.keys(&[Key::Enter]);
}

/// The long text has begun and not ended.
fn begins(s: &mut Sim<Real>) {
    for _ in 0..300 {
        s.wait(10);
        if rows(s).iter().filter(|r| r.starts_with("line ")).count() > 5 {
            assert!(!rows(s).iter().any(|r| r == "line 39999"));
            return;
        }
    }
    panic!("no text in {:#?}", rows(s));
}

fn enter(s: &mut Sim<Real>) {
    s.stage.open(Id::Hosts, 0);
    assert!(s.stage.says("This device"));
    s.stage.keys(&[Key::Enter]);
    s.wait(300);
    assert_eq!((s.stage.shell.screen(), s.stage.sys.link()), (Id::Terminal, Link::Open));
}

#[test]
fn the_card_is_read_and_nothing_else_is_done() {
    let mut s = boot();
    let long: String = (0..40_000).map(|i| format!("line {i}\n")).collect();
    for (path, bytes) in [
        ("/Papers/a note.txt", "Grüße\tvon hier\r\nzwei".as_bytes()),
        ("/Papers/evil.txt", b"\x1b]0;x\x07\x1b[6nfine\x9b2J\n"),
        ("/Papers/photo.bin", &[1, 0, 2]),
        ("/Papers/long.txt", long.as_bytes()),
    ] {
        assert!(s.helpers.lay(path, bytes));
    }
    s.stage.sys.files_changed();
    enter(&mut s);
    assert!(rows(&s).iter().any(|r| r == "/ $"), "{:#?}", rows(&s));
    assert!(run(&mut s, "help").iter().any(|r| r.starts_with("cat FILE")));
    assert!(run(&mut s, "ls").iter().any(|r| r == "Papers/"));
    assert_eq!(run(&mut s, "cd nowhere"), ["No such folder"]);
    assert_eq!(run(&mut s, "cd papers/../Papers/."), [""; 0]);
    assert!(rows(&s).iter().any(|r| r.ends_with("Papers $")), "{:#?}", rows(&s));
    let mut all = run(&mut s, "ls");
    all.sort();
    assert_eq!(all, ["a note.txt  22 B", "evil.txt  18 B", "long.txt  428 kB", "photo.bin  3 B"]);
    assert_eq!(run(&mut s, "cat a note.txt"), ["Grüße   von hier", "zwei"]);
    // The letters stay and do nothing.
    assert_eq!(run(&mut s, "cat evil.txt"), ["]0;x[6nfine\u{fffd}2J"]);
    assert_eq!(run(&mut s, "cat photo.bin"), ["This is not a text"]);
    assert_eq!(run(&mut s, "cat /Papers"), ["No such file"]);
    assert_eq!(run(&mut s, "cat"), ["No such file"]);
    let all = run(&mut s, "radio");
    assert!(all.iter().any(|r| r.starts_with("Wi-Fi      ")) && all.len() <= 5, "{all:#?}");
    assert_eq!(run(&mut s, "log"), ["Nothing has failed since the last start."]);
    assert_eq!(run(&mut s, "rm evil.txt"), ["No such command. See help."]);
    assert_eq!(run(&mut s, "cd .."), [""; 0]);
    assert_eq!(run(&mut s, "pwd"), ["/"]);
    let all = run(&mut s, "status");
    assert!(all[0].starts_with("HandOS ") && all.iter().any(|r| r.starts_with("Battery  ")), "{all:#?}");

    // The arrows bring lines back, and what is typed is changed at its end.
    s.stage.keys(&[Key::Ctrl('l'), Key::Up, Key::Up, Key::Backspace]);
    s.stage.type_text("d");
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "/ $ pwd");

    // Also if it is longer than a row, at the bottom where all moves up.
    begin(&mut s, "help");
    s.wait(100);
    s.stage.keys(&[Key::Enter; 12]);
    let long = "z".repeat(50);
    for n in [0, 1, 20, 49, 50] {
        s.stage.type_text(&long);
        s.stage.keys(&vec![Key::Backspace; n]);
        s.stage.type_text("q");
        s.wait(100);
        let all = rows(&s);
        assert_eq!(all.concat().matches('z').count(), 50 - n, "{all:#?}");
        assert_eq!(all.concat().matches('q').count(), 1, "{all:#?}");
        s.stage.keys(&[Key::Ctrl('u')]);
    }

    // Ctrl-C ends a long text.
    begin(&mut s, "cat Papers/long.txt");
    begins(&mut s);
    s.stage.keys(&[Key::Ctrl('c')]);
    s.wait(500);
    let end = rows(&s);
    s.wait(2000);
    assert_eq!(rows(&s), end);
    assert!(end.iter().any(|r| r.ends_with("^C")), "{end:#?}");

    // So does the lock, and nobody hears of it.
    begin(&mut s, "cat Papers/long.txt");
    begins(&mut s);
    s.stage.switch(Switch::Side);
    s.stage.settle();
    assert_eq!(s.stage.shell.screen(), Id::Lock);
    s.wait(500);
    let end = rows(&s);
    s.wait(5000);
    assert_eq!(rows(&s), end);
    assert!(!end.iter().any(|r| r == "line 39999"));
}

#[test]
fn without_a_card_it_says_so() {
    let mut s = boot();
    enter(&mut s);
    s.stage.sys.card_is_out();
    for line in ["ls", "cd /", "cat x"] {
        assert_eq!(run(&mut s, line), ["There is no card"]);
    }
    // There is one of it, however often it is opened, and exit ends it.
    let now = s.stage.sys.session_in_use();
    enter(&mut s);
    assert_eq!(s.stage.sys.session_in_use(), now);
    s.stage.type_text("exit");
    s.stage.keys(&[Key::Enter]);
    s.wait(300);
    assert!(matches!(s.stage.sys.link(), Link::Closed(w) if w.is_empty()));
    assert!((0..SESSIONS).all(|k| !s.stage.sys.session(k).is_some_and(|r| r.is_live)));
}

/// A server that sends this to everybody, and then is silent or hangs up.
/// Returns its port and what it was asked.
fn server(says: &'static [u8], hangs_up: bool) -> (u16, std::sync::mpsc::Receiver<String>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        for c in l.incoming() {
            let mut c = c.unwrap();
            _ = c.write_all(says);
            c.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
            let mut b = [0; 500];
            let n = c.read(&mut b).unwrap_or(0);
            _ = tx.send(String::from_utf8_lossy(&b[..n]).into_owned());
            if !hangs_up {
                kept.push(c);
            }
        }
    });
    (port, rx)
}

#[test]
fn the_network_is_asked() {
    let mut s = boot();
    enter(&mut s);
    let all = run(&mut s, "dns localhost");
    assert!(all.len() == 1 && all[0].starts_with("127.0.0.1  ("), "{all:#?}");
    assert_eq!(run(&mut s, "dns nobody.invalid"), ["Nobody knows this name"]);
    for wrong in ["dns", "tcp localhost", "tcp localhost 0", "tcp localhost 70000", "http http://"] {
        assert_eq!(run(&mut s, wrong), ["Not like this. See help."], "{wrong}");
    }

    // One line of what is said, and nothing in it is an order.
    let (port, _asked) = server(b"SSH-2.0-\x1b[2JOpen\r\nsecond\r\n", true);
    for line in [format!("tcp 127.0.0.1 {port}"), format!("tcp 127.0.0.1:{port}")] {
        let all = run(&mut s, &line);
        assert!(all.len() == 2 && all[0].starts_with("Open after "), "{all:#?}");
        assert_eq!(all[1], "SSH-2.0- [2JOpen");
    }

    let (port, asked) = server(b"HTTP/1.1 200 OK\r\nServer: small\r\n\r\n", true);
    let all = run(&mut s, &format!("http http://127.0.0.1:{port}/a/page?x=1"));
    // The line that was typed has taken two rows.
    assert!(all[1].starts_with("Open after "), "{all:#?}");
    assert_eq!(all[2..4], ["HTTP/1.1 200 OK", "Server: small"]);
    let host = format!("Host: 127.0.0.1:{port}\r\n");
    assert_eq!(asked.recv().unwrap(), format!("HEAD /a/page?x=1 HTTP/1.1\r\n{host}Connection: close\r\n\r\n"));

    // Nobody is there.
    let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let all = run(&mut s, &format!("tcp 127.0.0.1 {free}"));
    assert!(all.len() == 1 && !all[0].starts_with("Open"), "{all:#?}");

    // One who is silent is not waited for, and Ctrl-C does not wait at all.
    let (port, _asked) = server(b"", false);
    begin(&mut s, &format!("tcp 127.0.0.1 {port}"));
    for _ in 0..3000 {
        s.wait(10);
        if rows(&s)[1].starts_with("Open after") {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    s.stage.keys(&[Key::Ctrl('c')]);
    s.wait(100);
    assert!(rows(&s).iter().any(|r| r == "/ $"), "{:#?}", rows(&s));
    // The next question gets its own answer.
    let all = run(&mut s, "dns localhost");
    assert!(all.len() == 1 && all[0].starts_with("127.0.0.1  ("), "{all:#?}");
}

/// A host comes back from the trash before the shell in the list: the session
/// still belongs to the shell.
#[test]
fn it_stays_itself_when_the_list_changes() {
    let mut s = boot();
    let host = HostForm { address: "a.example.org".into(), ..HostForm::default() };
    assert!(s.stage.sys.set_host(0, &host));
    s.stage.sys.trash_host(0);
    enter(&mut s);
    s.stage.sys.restore_host();
    assert_eq!(s.stage.sys.host_in_use(), Some(1));
    assert_eq!(run(&mut s, "pwd"), ["/"]);
}
