//! Numbers that a screen shows and another crate defines, and the memory that
//! the services take.

use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use hand_apps::fake::Fake;
use hand_apps::services::{Check, Lock, Vault};
use hand_apps::strings::EN;
use hand_sim::flash::Flash;
use hand_system::dictaphone::{Dictaphone, Takes, Tape, params};
use hand_system::folder::{Folder, Rows};
use hand_system::gallery::{Darkroom, Gallery, Roll};
use hand_system::keeper::{Keeper, Safe};
use hand_system::listing::{SLOTS, Slot};
use hand_system::map::{Easel, Map, Pictures, Shelf};
use hand_system::organiser::Full;
use hand_system::post;
use hand_system::reader::{Desk, Reader};
use hand_system::remote::{Paper, Remote};
use hand_system::ssh::{Buffers, Line};
use hand_system::talk::{Bag, Letters, Mail, Talk};

#[test]
fn recordings_take_as_much_as_is_said() {
    for (choice, text) in (0..).zip(EN.record_sizes) {
        let said: f64 = text.split(' ').rev().nth(3).unwrap().parse().unwrap();
        let real = f64::from(params(choice).bytes_per_second()) * 3600. / 1e6;
        assert!((said / real - 1.).abs() < 0.03, "{text}: {real}");
    }
}

#[test]
fn the_invented_pin_waits_like_the_real_one() {
    let mut s = Fake::new();
    for wrong in 1..=9 {
        s.try_code(Lock::Vault, "0000");
        assert_eq!(s.check(), Check::Wrong);
        let t = s.tries();
        assert_eq!((t.wrong, u64::from(t.wait) * 1000), (wrong, hand_vault::lock::delay(wrong)));
        s.pass(t.wait * 10);
    }
}

/// These are what the documentation says; see also `docs/PLAN.md`.
#[test]
fn memory_is_as_stated() {
    let all = [
        ("organiser", size_of::<Full>(), 1400),
        ("map pictures", size_of::<Pictures>(), 200),
        ("tracks and places", size_of::<Shelf>(), 66),
        ("map easel", size_of::<Easel>(), 64),
        ("terminal", size_of::<Paper>(), 112),
        ("messages", size_of::<Letters>(), if hand_system::talk::NUMBERS > 0 { 193 } else { 169 }),
        ("their store", size_of::<Bag>(), 156),
        ("vault", size_of::<Safe>(), 211),
        ("SSH", size_of::<Buffers>(), 21),
        ("Line", size_of::<Line<NoopRawMutex>>(), 11),
        ("Reticulum", size_of::<post::Buffers>(), 63),
        ("its line", size_of::<post::Line<NoopRawMutex>>(), 16),
        #[cfg(feature = "cellular")]
        ("telephone", size_of::<hand_system::cell::Line<NoopRawMutex>>() + size_of::<hand_system::cell::Work>(), 17),
        ("Keeper", size_of::<Keeper<'_, Flash>>(), 3),
        ("files", size_of::<Rows>(), 97),
        ("the next list", size_of::<[Slot; SLOTS]>(), 80),
        ("books", size_of::<Desk>(), 61),
        ("pictures", size_of::<Roll>(), 95),
        ("Darkroom", size_of::<Darkroom>(), 465),
        ("recordings", size_of::<Takes>(), 38),
        ("Tape", size_of::<Tape<'_>>(), 3),
        ("Gallery", size_of::<Gallery<'_>>(), 2),
        ("Dictaphone", size_of::<Dictaphone<'_>>(), 2),
        ("Folder", size_of::<Folder<'_>>(), 5),
        ("Reader", size_of::<Reader<'_>>(), 1),
        ("Map", size_of::<Map<'_>>(), 20),
        ("Remote", size_of::<Remote<'_>>(), 25),
        ("files of a host", size_of::<hand_system::far::Line>(), 6),
        ("Talk", size_of::<Talk<'_>>(), 40),
        ("Mail", size_of::<Mail<'_, Flash>>(), 3),
        ("Bare", size_of::<hand_system::Bare>(), 5),
    ];
    for (name, bytes, _) in all {
        println!("{name}: {bytes}");
    }
    for (name, bytes, kb) in all {
        assert!(bytes <= kb * 1024, "{name}: {bytes} bytes");
    }
}

/// Whatever a host or a neighbour sends: nothing breaks, and nothing is
/// answered to a host that floods.
#[test]
fn noise_does_no_harm() {
    use hand_apps::services::{Console, Host, Link, Messages};
    use hand_meshcore::Identity;
    use hand_meshcore::model::Signal;
    let mut seed = 9u64;
    let mut random = move || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as u8
    };
    let mut paper = Box::new(Paper::new());
    let mut r = Remote::new(&mut paper);
    r.set_plain([Host::default()]);
    r.connect(0);
    r.set_link(Link::Open);
    for i in 0..400 {
        let mut bytes: Vec<u8> = (0..300).map(|_| random()).collect();
        // Mostly what looks like control sequences, and questions.
        bytes.iter_mut().filter(|b| **b > 200).for_each(|b| *b = 0x1b);
        bytes.extend(b"\x1b[c\x1b[6n");
        r.feed(&bytes);
        r.set_wide(i % 7 < 3, i % 5 < 2);
        r.scroll_console(i % 50 - 25);
        assert!(r.outgoing().len() <= 4096);
    }
    // Large letters are fewer, in the same picture.
    for (wide, large, size) in
        [(false, false, (40, 21)), (false, true, (30, 15)), (true, false, (80, 28)), (true, true, (53, 18))]
    {
        r.set_wide(wide, large);
        assert_eq!(r.console_size(), size);
    }
    r.sent(usize::MAX);
    assert_eq!(r.outgoing(), b"");

    let mut letters = Box::new(Letters::new());
    let timing = hand_meshcore::Timing { empty_us: 60_000, full_us: 1_000_000 };
    let me = Identity::from_seed(&[1; 32]).unwrap();
    let mut t = Talk::new(&mut letters, "Heron", timing, 7, |out| out.fill(7));
    t.begin(me);
    t.set_silent(false);
    for i in 0..3000 {
        t.set_time(1_800_000_000 + i, hand_pim::zone::Zone::Floating, i as u64 * 1000);
        let raw: Vec<u8> = (0..random()).map(|_| random()).collect();
        t.receive(&raw, Signal { rssi_dbm: -100, snr_quarter_db: 0 });
        while t.tick().is_some() {}
    }
    assert_eq!(t.unread(), 0);
}

/// The only way on after a changed key is the key itself.
#[test]
fn a_changed_key_is_replaced_by_its_own_letters_only() {
    use hand_apps::services::{Console, Host, Link};
    use hand_system::remote::Wish;
    let mut paper = Box::new(Paper::new());
    let mut r = Remote::new(&mut paper);
    r.set_plain([Host::default()]);
    r.connect(0);
    assert_eq!(r.take_wish(), Some(Wish::Open(0)));
    let link = Link::ChangedKey { kind: "ED25519".into(), print: "q7Yw2mXc0PZ5tB9dLkVhR1sGf8uNa3JeTi6WoQx4EbK".into() };
    r.set_link(link);
    r.trust_key();
    r.answer_host("yes");
    for wrong in ["", "x4EbK", "qx4ebk", "WoQx4EbK", "q7Yw2m"] {
        assert!(!r.replace_key(wrong));
    }
    assert_eq!((r.link(), r.take_wish()), (link, None));
    assert!(r.replace_key("Qx4EbK"));
    assert_eq!(r.take_wish(), Some(Wish::Replace));
}
