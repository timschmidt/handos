//! A network that leads to a web page first, as in hotels: what the page Wi-Fi
//! says once the owner tests it. A server on 127.0.0.1 plays what answers.

use hand_apps::Id;
use hand_apps::services::Radios as _;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::script;
use hand_sim::wifi::{NETWORKS, Wifi, server};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::time::Duration;

/// What answers in the place of the page, and how often it was asked.
#[derive(Default)]
struct Outside {
    plays: AtomicUsize,
    asked: AtomicUsize,
}

const PORTAL: usize = 0;
const PAGE: usize = 1;
const INTERNET: usize = 2;
const NOBODY: usize = 3;

fn outside() -> (u16, Arc<Outside>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let all = Arc::new(Outside::default());
    let o = all.clone();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let mut s = BufReader::new(s);
            let mut line = String::new();
            while s.read_line(&mut line).is_ok_and(|n| n > 2) {
                line.clear();
            }
            o.asked.fetch_add(1, SeqCst);
            let html = "<html>Pay here</html>";
            _ = match o.plays.load(SeqCst) {
                PORTAL => write!(s.get_mut(), "HTTP/1.1 302 Found\r\nLocation: http://10.0.0.1/hello\r\n\r\n"),
                PAGE => write!(s.get_mut(), "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{html}", html.len()),
                INTERNET => {
                    write!(s.get_mut(), "HTTP/1.1 301 Moved\r\nLocation: https://127.0.0.1/handos/\r\n\r\n")
                }
                _ => Ok(()),
            };
        }
    });
    (port, all)
}

fn play(s: &mut Sim<Real>, script: &str) {
    script::run(s, script, 1).unwrap();
}

#[track_caller]
fn until(s: &mut Sim<Real>, what: &str, f: impl Fn(&Sim<Real>) -> bool) {
    for _ in 0..1500 {
        s.wait(50);
        if f(s) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("no {what}: {:?}", s.stage.sys.network(0));
}

fn state(s: &Sim<Real>) -> String {
    (0..NETWORKS.len()).filter_map(|i| s.stage.sys.network(i)).find(|n| n.connected).unwrap().state.as_str().into()
}

#[test]
fn a_network_is_tested_when_its_owner_wants_to_know() {
    let (port, o) = outside();
    let disk = Disk::new();
    let mut all = start(disk.clone(), Vec::new()).unwrap();
    let wifi = Wifi::new(server([1; 32], [2; 32], [3; 32]), 0).unwrap();
    wifi.open(&mut all.0, disk.networks.clone()).unwrap();
    all.1.wifi = Some(wifi);
    all.1.allow_net(&[]).unwrap();
    all.0.set_test_page(format!("http://127.0.0.1:{port}/handos/").leak());
    all.0.set_wifi_address([0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]);
    let mut s = Sim::new(all);
    s.started();
    play(&mut s, "open wifi; wait 300");
    until(&mut s, "list", |s| s.stage.sys.networks() == NETWORKS.len());
    play(&mut s, "tap 80 104");
    until(&mut s, "network", |s| s.stage.sys.network(0).is_some_and(|n| n.connected));
    // Everybody can join it, so the page proposes a test. It makes none itself.
    s.wait(20_000);
    assert_eq!((state(&s).as_str(), o.asked.load(SeqCst)), ("Connected, test?", 0));

    play(&mut s, "tap 80 104");
    until(&mut s, "answer", |s| state(s) == "Wants a sign-in");
    s.wait(300);
    assert!(s.stage.says("AA:BB:CC:DD:EE:FF."), "what somebody may have to let in");
    // Enter alone closes it; the button asks once more.
    play(&mut s, "key enter; wait 300");
    assert!(!s.stage.says("AA:BB:CC:DD:EE:FF."));
    assert_eq!(o.asked.load(SeqCst), 1);

    // A page that comes at once, without leading elsewhere. By keys.
    o.plays.store(PAGE, SeqCst);
    play(&mut s, "key menu; type n; wait 300");
    until(&mut s, "question", |s| o.asked.load(SeqCst) == 2 && state(s) == "Wants a sign-in");
    s.wait(300);
    // Somebody let the device in.
    o.plays.store(INTERNET, SeqCst);
    play(&mut s, "key right; key enter");
    until(&mut s, "way", |s| state(s) == "Internet works");
    assert!(!s.stage.says("AA:BB:CC:DD:EE:FF."));
    o.plays.store(NOBODY, SeqCst);
    play(&mut s, "tap 80 104");
    until(&mut s, "end", |s| state(s) == "No Internet");
    assert_eq!(s.stage.shell.screen(), Id::Wifi);

    // Of another network nothing is known.
    play(&mut s, "tap 80 137");
    until(&mut s, "other", |s| s.stage.sys.network(1).is_some_and(|n| n.connected));
    assert_eq!(state(&s), "Connected, test?");
}
