//! Telnet, with the keys alone: to equipment that a thread plays here on
//! 127.0.0.1, and behind a jump host (that one in `jump.rs`).

use hand_apps::Id;
use hand_apps::services::*;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_ui::Key;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

fn boot(disk: &Disk) -> Sim<Real> {
    let mut all = start(disk.clone(), Vec::new()).unwrap();
    all.1.allow_ssh().unwrap();
    let mut s = Sim::new(all);
    s.started();
    s
}

fn rows(s: &Sim<Real>) -> Vec<String> {
    (0..21).map(|y| s.stage.sys.console.row_text(y).trim_end().to_string()).collect()
}

fn until(s: &mut Sim<Real>, what: &str, f: impl Fn(&Sim<Real>) -> bool) {
    for _ in 0..3000 {
        s.wait(10);
        if f(s) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("no {what} in {:#?}, {:?}", rows(s), s.stage.sys.link());
}

fn until_row(s: &mut Sim<Real>, what: &str) {
    until(s, what, |s| rows(s).iter().any(|r| r == what));
}

/// A host by Telnet, entered on its page as a person does it.
fn enter_host(s: &mut Sim<Real>, port: u16) {
    s.stage.open(Id::HostEdit, 0);
    s.stage.type_text("router");
    s.stage.keys(&[Key::Down]);
    s.stage.type_text("127.0.0.1");
    s.stage.keys(&[Key::Down]);
    s.stage.type_text(&port.to_string());
    // "Log in by", and then the last line of its menu.
    s.stage.tap(150, 22 + 6 + 4 * 32 + 13);
    s.wait(300);
    assert!(s.stage.says("Telnet, unprotected"));
    s.stage.keys(&[Key::Down; 8]);
    s.stage.keys(&[Key::Enter]);
    s.wait(300);
    let h = s.stage.sys.host_form(0).unwrap();
    assert!(h.telnet && h.port == port && h.address == "127.0.0.1", "{h:?}");
}

/// Plays one connection in a thread.
fn play(f: impl Fn(TcpStream) + Send + 'static) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for c in l.incoming() {
            f(c.unwrap());
        }
    });
    port
}

fn read(c: &mut TcpStream, n: usize) -> Vec<u8> {
    let mut b = vec![0; n];
    c.read_exact(&mut b).unwrap();
    b
}

/// A router with a login and a small shell, that shows what is typed.
fn router() -> (u16, Receiver<Vec<u8>>) {
    let (tx, rx) = channel();
    let port = play(move |mut c| {
        // Type and size of the terminal, and it shows the letters itself.
        c.write_all(b"\xff\xfd\x18\xff\xfd\x1f\xff\xfb\x01\xff\xfb\x03\r\nlogin: ").unwrap();
        _ = tx.send(read(&mut c, 3 + 3 + 9 + 3 + 3));
        let line = |c: &mut TcpStream, shows: bool| {
            let mut all = Vec::new();
            loop {
                let b = read(c, 1)[0];
                if b == b'\r' {
                    assert_eq!(read(c, 1), [0], "a zero behind the return");
                    c.write_all(b"\r\n").unwrap();
                    return all;
                }
                all.push(b);
                if shows {
                    c.write_all(&[b]).unwrap();
                }
            }
        };
        _ = tx.send(line(&mut c, true));
        c.write_all(b"Password: ").unwrap();
        _ = tx.send(line(&mut c, false));
        c.write_all(b"Welcome\r\n# ").unwrap();
        // The window was turned.
        _ = tx.send(read(&mut c, 9));
        c.write_all(b"\xff\xfa\x18\x01\xff\xf0").unwrap();
        _ = tx.send(read(&mut c, 4 + 14 + 2));
        _ = tx.send(line(&mut c, true));
        c.write_all(b"bye\r\n").unwrap();
    });
    (port, rx)
}

#[test]
fn a_router_lets_one_in_and_says_goodbye() {
    let (port, heard) = router();
    // The device works only while its time goes on.
    let heard = |s: &mut Sim<Real>| {
        for _ in 0..3000 {
            s.wait(10);
            if let Ok(h) = heard.recv_timeout(Duration::from_millis(2)) {
                return h;
            }
        }
        panic!("the router hears nothing: {:#?}", rows(s));
    };
    let disk = Disk::new();
    let mut s = boot(&disk);
    enter_host(&mut s, port);
    s.stage.open(Id::Hosts, 0);
    assert!(s.stage.sys.host(0).unwrap().detail.ends_with(" · Telnet"), "{:?}", s.stage.sys.host(0));
    s.stage.keys(&[Key::Enter]);
    until_row(&mut s, "login:");
    assert!(rows(&s)[0].starts_with("Telnet: others on the way"), "it says what it is: {:#?}", rows(&s));
    assert_eq!(s.stage.shell.screen(), Id::Terminal);
    let first = b"\xff\xfb\x18\xff\xfb\x1f\xff\xfa\x1f\0\x28\0\x15\xff\xf0\xff\xfd\x01\xff\xfd\x03";
    assert_eq!(heard(&mut s), first);
    s.stage.type_text("admin");
    until_row(&mut s, "login: admin");
    s.stage.keys(&[Key::Enter]);
    assert_eq!(heard(&mut s), b"admin");
    until_row(&mut s, "Password:");
    s.stage.type_text("secret");
    s.stage.keys(&[Key::Enter]);
    assert_eq!(heard(&mut s), b"secret");
    until_row(&mut s, "Welcome");
    assert!(!rows(&s).iter().any(|r| r.contains("secret")), "{:#?}", rows(&s));
    s.stage.keys(&[Key::Command('W')]);
    s.wait(300);
    assert_eq!(heard(&mut s), b"\xff\xfa\x1f\0\x50\0\x1c\xff\xf0", "80 by 28");
    assert_eq!(heard(&mut s), b"\xff\xfa\x18\0xterm-256color\xff\xf0");
    s.stage.type_text("exit");
    s.stage.keys(&[Key::Enter]);
    assert_eq!(heard(&mut s), b"exit");
    until(&mut s, "the end", |s| matches!(s.stage.sys.link(), Link::Closed(w) if w.is_empty()));
    // What came last is there to be read.
    assert!(rows(&s).iter().any(|r| r == "bye"), "{:#?}", rows(&s));
    s.wait(3000);

    // It is kept as what it is, and has no files to offer.
    drop(s);
    let mut s = boot(&disk);
    assert!(s.stage.sys.host_form(0).unwrap().telnet);
    s.stage.open(Id::Hosts, 0);
    s.stage.keys(&[Key::Command('F')]);
    s.wait(300);
    assert_eq!(s.stage.shell.screen(), Id::Hosts);
}

/// Some boxes say nothing about letters and only send text: then what is typed
/// is shown here.
#[test]
fn a_box_without_any_orders_shows_what_is_typed() {
    let port = play(|mut c| {
        c.write_all(b"Press Return\r\n").unwrap();
        while read(&mut c, 1) != *b"\r" {}
        c.write_all(b"OK\r\n").unwrap();
        // It is silent and does not read, until the owner has enough.
        std::thread::sleep(Duration::from_secs(60));
    });
    let mut s = boot(&Disk::new());
    enter_host(&mut s, port);
    s.stage.open(Id::Hosts, 0);
    s.stage.keys(&[Key::Enter]);
    until_row(&mut s, "Press Return");
    s.stage.type_text("abd");
    s.stage.keys(&[Key::Backspace]);
    s.stage.type_text("c");
    until_row(&mut s, "abc");
    s.stage.keys(&[Key::Enter]);
    until_row(&mut s, "OK");
    s.stage.sys.disconnect();
    s.wait(300);
    assert!(!s.stage.sys.session(0).is_some_and(|r| r.is_live));
}

/// More than the terminal takes at once, every byte of it in its place; and it
/// can be left in the middle.
#[test]
fn a_flood_arrives_whole_and_can_be_left() {
    let port = play(|mut c| {
        let all: Vec<u8> = (0..20_000).flat_map(|i| format!("line {i}\r\n").into_bytes()).collect();
        if c.write_all(&all).is_ok() {
            _ = c.write_all(b"done\r\n");
            std::thread::sleep(Duration::from_millis(300));
        }
    });
    let mut s = boot(&Disk::new());
    enter_host(&mut s, port);
    s.stage.open(Id::Hosts, 0);
    s.stage.keys(&[Key::Enter]);
    until_row(&mut s, "done");
    let all = rows(&s);
    let end = all.iter().position(|r| r == "done").unwrap();
    for (i, row) in all[..end].iter().rev().enumerate() {
        assert_eq!(*row, format!("line {}", 19_999 - i));
    }
    until(&mut s, "the end", |s| matches!(s.stage.sys.link(), Link::Closed(_)));
    s.stage.sys.reconnect();
    until(&mut s, "text", |s| rows(s).iter().filter(|r| r.starts_with("line ")).count() > 5);
    s.stage.sys.disconnect();
    s.wait(300);
    assert!(!s.stage.sys.session(0).is_some_and(|r| r.is_live));
}

/// Without a port it is the usual one of the way that was chosen, also after
/// another choice.
#[test]
fn the_usual_port_goes_with_the_way() {
    let mut s = boot(&Disk::new());
    s.stage.open(Id::HostEdit, 0);
    s.stage.keys(&[Key::Down]);
    s.stage.type_text("10.0.0.2");
    let now = |s: &Sim<Real>| s.stage.sys.host_form(0).map(|h| (h.telnet, h.port));
    assert_eq!(now(&s), Some((false, 22)));
    for (to, then) in [(Key::Down, (true, 23)), (Key::Up, (false, 22))] {
        s.stage.tap(150, 22 + 6 + 4 * 32 + 13);
        s.wait(300);
        s.stage.keys(&[to; 8]);
        s.stage.keys(&[Key::Enter]);
        s.wait(300);
        assert_eq!(now(&s), Some(then));
    }
}
