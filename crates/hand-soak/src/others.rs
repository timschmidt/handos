//! Sync, the file that helps the GPS receiver, and what a chip says to the page that installs HandOS.
use crate::Target;
use hand_board::gps::{Date, Decoder, Message, assist, frame};
use hand_install::io::{Answer, Ask};
use hand_install::session::{Task, Way};
use hand_install::sim::{Sim, image};
use hand_install::slip;
use hand_install::{Session, Stop};
use hand_sync::damage;

pub fn targets() -> Vec<Target> {
    vec![
        Target {
            name: "sync-messages",
            samples: damage::messages,
            most: 8 << 10,
            words: &[b"\0", b"\x01\0\x02", b"\xff\xff\xff\xff", b"/", b"..", b"\x01\0\x0b", b"\x09\0\x07"],
            run: damage::message,
        },
        Target {
            name: "sync-line",
            samples: damage::lines,
            most: 16 << 10,
            words: &[b"\xf5", b"\xf5\x01", b"HandOS"],
            run: damage::line,
        },
        Target { name: "gps-help", samples: orbits, most: 4 << 10, words: &[b"\xb5\x62\x13\x20\x4c\0"], run: orbit },
        Target {
            name: "install-chip",
            samples: || vec![talk(Way::Lines, 1), talk(Way::Hand, 1), talk(Way::Lines, 0)],
            most: 64 << 10,
            words: &[b"\xc0", b"\xdb\xdc", b"\xdb\xdd", b"\xc0\x01\x08\x04\0", b"\xc0\x01\x0a\x04\0", b"OHAI"],
            run: chip,
        },
    ]
}

// -- Orbits for the GPS receiver

fn ubx(class: u8, id: u8, payload: &[u8]) -> Vec<u8> {
    frame(class, id, payload, &mut [0; 800]).expect("room").to_vec()
}

fn orbits() -> Vec<Vec<u8>> {
    let day = |d: u8| {
        let mut p = vec![0; 76];
        p[2..7].copy_from_slice(&[5, 0, 30, 6, d]);
        ubx(0x13, 0x20, &p)
    };
    let setting = ubx(0x06, 0x8A, &[0, 7, 0, 0, 1, 0, 0x74, 0x10, 0]);
    vec![[day(1), day(2), setting, day(3)].concat(), day(2).repeat(30)]
}

/// Nothing but orbits of these days goes on to the receiver, whatever the file holds.
fn orbit(data: &[u8]) {
    let today = Date::new(2030, 6, 2).expect("a day");
    let mut n = 0;
    Decoder::new().take(data, |m| {
        if assist::for_today(&m, today, 1) {
            let Message::Other { class: 0x13, id: 0x20, payload } = m else { panic!("{m:?}") };
            assert!(payload.len() == 76 && payload[4..6] == [30, 6] && (1..=3).contains(&payload[6]));
            n += 1;
        }
    });
    assert!(n * 84 <= data.len());
}

// -- A chip

/// What a chip says while the page looks at it, after a byte for the way to its loader.
fn talk(way: Way, slot: usize) -> Vec<u8> {
    let mut flash = vec![0xFF; 16 << 20];
    let firmware = image("handos-fw", "0.9", &[], 20_000);
    let at = hand_install::map::SLOTS[slot].at as usize;
    flash[at..at + firmware.len()].copy_from_slice(&firmware);
    let table = hand_install::map::table();
    flash[0x8000..0x8000 + table.len()].copy_from_slice(&table);
    let mut sim = Sim::new(flash);
    if way == Way::Hand {
        sim.reset_with_boot_key();
    }
    let mut heard = vec![u8::from(way == Way::Hand)];
    let r = Session::new(&[]).run(way, Task::Look, |ask| {
        let a = sim.answer(ask);
        if let Answer::Bytes(b) = &a {
            heard.extend(b);
        }
        (a, sim.now)
    });
    assert!(r.is_ok(), "{r:?}");
    heard
}

/// It is only looked at, so nothing that it says may make the page change its flash.
fn chip(data: &[u8]) {
    let Some((way, mut rest)) = data.split_first() else { return };
    let way = if way.is_multiple_of(2) { Way::Lines } else { Way::Hand };
    let (mut now, mut asked) = (0.0, 0u32);
    let mut out = slip::Decoder::default();
    let piece = 1 + data.len() % 90;
    let r = Session::new(&[]).run(way, Task::Look, |ask| {
        asked += 1;
        assert!(asked < 200_000, "it asks without an end");
        let a = match ask {
            Ask::Sleep { ms } => {
                now += f64::from(*ms);
                Answer::Done
            }
            Ask::Write(b) => {
                for packet in b.iter().filter_map(|b| out.push(*b)) {
                    // The commands that write, erase, or run something: of the loader's table in `rom`.
                    assert!(!matches!(packet.get(1), Some(0x02..=0x07 | 0x10..=0x12 | 0xD0 | 0xD1)), "{packet:?}");
                }
                Answer::Done
            }
            Ask::Read { ms } => {
                let (b, later) = rest.split_at(piece.min(rest.len()));
                rest = later;
                now += if b.is_empty() { f64::from(*ms) } else { 1.0 };
                Answer::Bytes(b.into())
            }
            _ => Answer::Done,
        };
        (a, now)
    });
    let text = hand_install::report::outcome(&r);
    assert!(serde_json::from_str::<serde_json::Value>(&text).is_ok(), "{text}");
    assert!(!matches!(r, Err(Stop::Order)));
}
