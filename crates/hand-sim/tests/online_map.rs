//! The map from the network, where no file on the card has one: through the
//! page, with a server on 127.0.0.1 that draws what it is asked for.

mod web;

use hand_apps::Id;
use hand_apps::services::*;
use hand_fs::FsKind;
use hand_fs::host::blank;
use hand_sim::card::Card;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::{pixels, save_png, script, village};
use std::collections::HashMap;
use std::sync::atomic::Ordering::SeqCst;
use std::time::Duration;
use web::{NEVER, Server};

/// The entry of the page's menu, and the question's button that says yes.
const SWITCH: &str = "open maps; wait 300; key menu; type i; wait 300";
const YES: &str = "key right; key enter; wait 300";
const CREDIT: &str = "© OpenStreetMap contributors";

/// A made-up land with the colours of openstreetmap.org: a lake, a wood, houses
/// and roads, without a seam between two tiles.
fn land(x: i64, y: i64) -> [u8; 3] {
    let (u, v) = (x.rem_euclid(900), y.rem_euclid(700));
    let bend = ((u as f64 / 90.0).sin() * 24.0) as i64;
    let off = (v - 300 - bend).abs();
    let lane = (u - 420 + v / 5).abs();
    match () {
        () if off < 8 => [0xF7, 0xFA, 0xBF],
        () if off < 10 => [0x90, 0x80, 0x40],
        () if lane < 4 => [255; 3],
        () if lane < 6 => [0xB0; 3],
        () if (u - 200).pow(2) + 2 * (v - 130).pow(2) < 15_000 => [0xAA, 0xD3, 0xDF],
        () if u > 560 && v < 260 => [0xAD, 0xD1, 0x9E],
        () if u > 450 && v > 360 && u % 40 < 24 && v % 50 < 20 => [0xD9, 0xD0, 0xC9],
        () => [0xF2, 0xEF, 0xE9],
    }
}

/// Tile `zoom/x/y.png`, in a palette as theirs are.
fn tile(path: &str) -> Option<Vec<u8>> {
    let mut parts = path.strip_suffix(".png")?.split('/').map(|p| p.parse::<i64>().ok());
    let (_, x, y) = (parts.next()??, parts.next()??, parts.next()??);
    let (mut palette, mut pixels) = (Vec::new(), Vec::new());
    for i in 0..256 * 256 {
        let c = land(x * 256 + i % 256, y * 256 + i / 256);
        let n = palette.iter().position(|p| *p == c).unwrap_or_else(|| {
            palette.push(c);
            palette.len() - 1
        });
        pixels.push(n as u8);
    }
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, 256, 256);
    e.set_color(png::ColorType::Indexed);
    e.set_palette(palette.concat());
    e.write_header().unwrap().write_image_data(&pixels).unwrap();
    Some(out)
}

fn boot(server: &Server, maps: Vec<Vec<u8>>) -> Sim<Real> {
    let mut all = start(Disk::new(), maps).unwrap();
    let card = Card::Memory(blank(FsKind::ExFat, 8, 64 << 11));
    all.1.insert(&mut all.0, Some(card)).unwrap();
    all.1.allow_net(&[]).unwrap();
    let source = format!("http://127.0.0.1:{}/{{z}}/{{x}}/{{y}}.png", server.port);
    all.0.map.set_online_source(source.leak());
    let mut s = Sim::new(all);
    s.started();
    s
}

fn play(s: &mut Sim<Real>, script: &str) {
    script::run(s, script, 1).unwrap();
}

/// How often each tile was asked for.
fn asked(server: &Server) -> HashMap<String, usize> {
    let mut all = HashMap::new();
    server.seen.lock().unwrap().iter().for_each(|r| *all.entry(r.0.clone()).or_default() += 1);
    all
}

/// Until the server has been left alone for a while.
fn settle(s: &mut Sim<Real>, server: &Server) {
    let (mut last, mut calm) = (0, 0);
    while calm < 60 {
        s.wait(50);
        std::thread::sleep(Duration::from_millis(3));
        let n = server.seen.lock().unwrap().len();
        calm = if n == last { calm + 1 } else { 0 };
        last = n;
    }
}

/// The map, without what lies over it at the top and on the right.
fn picture(s: &mut Sim<Real>) -> Vec<bool> {
    let all: Vec<bool> = pixels(s.stage.frame()).collect();
    (120..250).flat_map(|y| &all[y * 240..][..200]).copied().collect()
}

/// Nobody hears where the owner looks before they said yes to it, and after
/// they said no again nothing tells it either.
#[test]
fn the_owner_is_asked_first() {
    let server = Server::with(Vec::new(), tile);
    let mut s = boot(&server, Vec::new());
    play(&mut s, "open maps; wait 2000");
    settle(&mut s, &server);
    play(&mut s, SWITCH);
    // Enter alone says no.
    play(&mut s, "key enter; wait 2000");
    settle(&mut s, &server);
    assert_eq!((s.stage.sys.pref(Pref::OnlineMap), asked(&server).len()), (0, 0));
    let empty = picture(&mut s);

    play(&mut s, SWITCH);
    play(&mut s, YES);
    settle(&mut s, &server);
    let first = asked(&server);
    // What can be seen, and nothing around it.
    assert!((2..=6).contains(&first.len()) && first.values().all(|n| *n == 1), "{first:?}");
    assert_eq!(&*s.stage.sys.map_credit(), CREDIT);
    assert!(picture(&mut s) != empty);
    assert_eq!(s.helpers.names("/Maps"), ["online.tiles"]);

    play(&mut s, SWITCH);
    settle(&mut s, &server);
    assert_eq!(s.stage.sys.pref(Pref::OnlineMap), 0);
    assert!(s.helpers.names("/Maps").is_empty(), "the card still tells where they looked");
    assert!(picture(&mut s) == empty || s.stage.shell.screen() == Id::Maps);
    assert_eq!(asked(&server), first);
}

/// What was seen once is seen without a network, also after a restart, and the
/// server is not asked for it twice within a week; then it is.
#[test]
fn what_was_seen_stays_on_the_card_for_a_week() {
    let server = Server::with(Vec::new(), tile);
    let mut s = boot(&server, Vec::new());
    play(&mut s, SWITCH);
    play(&mut s, YES);
    settle(&mut s, &server);
    let (first, seen) = (asked(&server), picture(&mut s));
    play(&mut s, "open launcher; wait 300");
    // The pictures in memory go with the card.
    let card = s.helpers.eject(&mut s.stage.sys).unwrap();
    play(&mut s, "open maps; wait 500");
    assert!(picture(&mut s) != seen);
    play(&mut s, "open launcher; wait 300");
    s.helpers.insert(&mut s.stage.sys, Some(card)).unwrap();
    play(&mut s, "open maps; wait 500");
    settle(&mut s, &server);
    assert!(picture(&mut s) == seen);
    assert_eq!(asked(&server), first);

    for (days, times) in [(6, 1), (2, 2)] {
        play(&mut s, "open launcher; wait 300");
        let card = s.helpers.eject(&mut s.stage.sys).unwrap();
        s.skip(days * 86_400);
        s.helpers.insert(&mut s.stage.sys, Some(card)).unwrap();
        play(&mut s, "wait 500; press side; wait 600; press enter; wait 600; open maps; wait 500");
        settle(&mut s, &server);
        assert!(asked(&server).values().all(|n| *n == times), "{days}: {:?}", asked(&server));
    }
}

/// The names in these pictures have one size. So with large text the same ones
/// are shown, and nobody asks for them again.
#[test]
fn large_text_shows_the_same_pictures() {
    let server = Server::with(Vec::new(), tile);
    let mut s = boot(&server, Vec::new());
    play(&mut s, SWITCH);
    play(&mut s, YES);
    settle(&mut s, &server);
    let (first, seen) = (asked(&server), picture(&mut s));
    s.stage.sys.set_pref(Pref::RowSize, 1);
    play(&mut s, "wait 500; open launcher; wait 300; open maps; wait 500");
    settle(&mut s, &server);
    assert!(picture(&mut s) == seen);
    assert_eq!(asked(&server), first);
    // Further on, where nothing is on the card yet.
    play(&mut s, "type o; wait 100");
    settle(&mut s, &server);
    let second = asked(&server);
    assert!(second.len() > first.len() && second.values().all(|n| *n == 1), "{second:?}");
    assert!(picture(&mut s) != seen);
}

/// Whoever moves on quickly does not order what they pass.
#[test]
fn only_a_map_that_lies_still_is_asked_for() {
    let server = Server::with(Vec::new(), tile);
    let mut s = boot(&server, Vec::new());
    play(&mut s, SWITCH);
    play(&mut s, YES);
    settle(&mut s, &server);
    let first = asked(&server).len();
    let zoom = |path: &String| path[1..].split('/').next().unwrap().parse::<u8>().unwrap();
    let before = zoom(asked(&server).keys().next().unwrap());
    play(&mut s, "type o; wait 100; type o; wait 100; type o; wait 100");
    settle(&mut s, &server);
    if let Ok(path) = std::env::var("ONLINE_MAP_PICTURE") {
        save_png(s.stage.frame(), 1, path.as_ref()).unwrap();
    }
    let all = asked(&server);
    let between = all.keys().filter(|p| zoom(p) != before && zoom(p) != before + 3).count();
    assert!(between == 0 && all.len() > first, "{all:?}");
    // Nor does anybody who has left the page.
    play(&mut s, "type i; wait 50; open launcher; wait 300");
    settle(&mut s, &server);
    assert_eq!(asked(&server).len(), all.len());
}

/// A map on the card always goes first, and the server hears nothing of it.
#[test]
fn a_map_on_the_card_is_not_asked_for() {
    let server = Server::with(Vec::new(), tile);
    let mut s = boot(&server, vec![village::build()]);
    // So near that nothing else is on the screen.
    play(&mut s, "open maps; type oo; wait 500");
    let offline = picture(&mut s);
    play(&mut s, SWITCH);
    play(&mut s, YES);
    settle(&mut s, &server);
    assert!(picture(&mut s) == offline);
    assert_eq!(asked(&server).len(), 0, "{:?}", asked(&server));
}

/// A server that has nothing, sends nonsense, or breaks off: the page says so,
/// and does not press it.
#[test]
fn a_server_in_trouble_is_left_in_peace() {
    let nonsense = |p: &str| tile(p).map(|t| t[..t.len() / 2].to_vec());
    for (name, make, cut) in [
        ("nothing", (|_| None) as fn(&str) -> Option<Vec<u8>>, NEVER),
        ("half a picture", nonsense, NEVER),
        ("too much", |_| Some(vec![0; 200_000]), NEVER),
        ("breaks off", tile, 100),
    ] {
        let server = Server::with(Vec::new(), make);
        server.cut.store(cut, SeqCst);
        let mut s = boot(&server, Vec::new());
        play(&mut s, SWITCH);
        play(&mut s, YES);
        settle(&mut s, &server);
        assert!(!s.stage.sys.map_trouble().is_empty(), "{name}");
        let most = asked(&server).values().copied().max().unwrap();
        s.wait(60_000);
        play(&mut s, "press side; wait 600; press enter; wait 600; open maps");
        settle(&mut s, &server);
        let now = asked(&server);
        assert!(now.values().all(|n| *n <= most + 5), "{name}: {now:?}");
        assert!(s.stage.sys.pref(Pref::OnlineMap) == 1);
        if name == "breaks off" {
            // It comes back by itself.
            server.cut.store(NEVER, SeqCst);
            for _ in 0..40 {
                s.wait(20_000);
                play(&mut s, "press side; wait 600; press enter; wait 600; open maps");
                settle(&mut s, &server);
                if s.stage.sys.map_trouble().is_empty() {
                    break;
                }
            }
            assert_eq!(s.stage.sys.map_trouble(), "");
        }
    }
}
