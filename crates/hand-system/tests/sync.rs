//! What the session with a computer does at its limits. How it works with the
//! real tool is in `hand-sim`.

mod device;
#[allow(dead_code, reason = "shared with hand-pim")]
#[path = "../../hand-pim/src/testing.rs"]
mod flash;
#[allow(dead_code, reason = "shared with hand-sync")]
#[path = "../../hand-sync/src/testing.rs"]
mod testing;

// What both find in their own crates.
use hand_pim::store;
use hand_sync::{Changes, Consent, Host, Item, Job, Names, Offer, Pairing, Partner, Question, Reason};

use device::{Parts, Session, Unit};
use embassy_time::Duration;
use hand_apps::Id;
use hand_apps::services::{self, Computers as _};
use hand_sync::{Client, Done, Error, Key as Secret, Memory, Name, New, pair};
use hand_system::Work;
use hand_ui::Key;
use std::pin::{Pin, pin};
use std::task::{Context, Poll, Waker};
use testing::{Cable, End};

const NOW: i64 = 20_811 * 86_400 + 641 * 60;
const SHORT: Duration = Duration::from_millis(80);

fn me() -> New {
    New { computer: [7; 16], name: Name::new("workbench"), replica: 0 }
}

fn poll<T>(f: Pin<&mut impl Future<Output = T>>) -> Option<T> {
    match f.poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(t) => Some(t),
        Poll::Pending => None,
    }
}

/// Both sides go on until the device's has ended.
fn finish<T>(device: Pin<&mut impl Future<Output = T>>, mut computer: Pin<&mut impl Future>) -> T {
    let (mut device, mut gone) = (device, false);
    for _ in 0..5000 {
        gone = gone || poll(computer.as_mut()).is_some();
        if let Some(t) = poll(device.as_mut()) {
            // The computer has yet to read the last answer.
            _ = gone || poll(computer.as_mut()).is_some();
            return t;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("no end");
}

/// A device, and the key of a computer that it knows.
fn paired() -> (Unit, Session, Secret) {
    let (mut u, mut session) = Unit::with_sync(&Parts::new(), Some(NOW));
    u.stage.open(Id::Pair, 0);
    u.wait(1);
    let services::Pairing::Code(code) = u.stage.sys.pairing() else { panic!("no code") };
    let cable = Cable::new(4000);
    let (there, here) = cable.ends();
    let (mut memory, mut own) = (Box::new(Memory::NEW), Box::new(Memory::NEW));
    let (me, mut key) = (me(), None);
    let done = {
        let computer = async { key = pair(there, &code, &me, &[3; 112], &mut own).await.ok().map(|p| p.key) };
        finish(pin!(session.serve(here, &mut memory)), pin!(computer))
    };
    assert_eq!(done, Ok(Done::Paired(me.name)));
    u.stage.home();
    u.wait(1);
    let key = key.unwrap_or_else(|| panic!("no key"));
    (u, session, key)
}

async fn open(end: End, key: &Secret, memory: &mut Memory) -> Option<Error> {
    Client::open(end, key, &me(), false, &[9; 32], memory).await.err()
}

#[test]
fn a_silent_computer_is_left() {
    let (_, mut session) = Unit::with_sync(&Parts::new(), Some(NOW));
    session.patience = SHORT;
    let cable = Cable::new(4000);
    let (_there, here) = cable.ends();
    let mut memory = Box::new(Memory::NEW);
    let end = finish(pin!(session.serve(here, &mut memory)), pin!(std::future::pending::<()>()));
    assert_eq!(end, Err(Error::Late));
}

#[test]
fn no_answer_is_a_no() {
    let (mut u, mut session, key) = paired();
    session.question = SHORT;
    let cable = Cable::new(4000);
    let (there, here) = cable.ends();
    let (mut memory, mut own) = (Box::new(Memory::NEW), Box::new(Memory::NEW));
    let end = finish(pin!(session.serve(here, &mut memory)), pin!(open(there, &key, &mut own)));
    assert_eq!(end, Err(Error::Ended(Reason::NoAnswer)));
    assert_eq!((u.stage.sys.asked(), u.stage.sys.sync_news()), (None, None));
}

/// Until the owner is asked; then `act`, and what the session says to it.
fn at_the_question(act: impl FnOnce(&mut Unit)) -> (Unit, Option<Result<Done, Error>>) {
    let (mut u, mut session, key) = paired();
    let cable = Cable::new(4000);
    let (there, here) = cable.ends();
    let (mut memory, mut own) = (Box::new(Memory::NEW), Box::new(Memory::NEW));
    let end = {
        let mut serve = pin!(session.serve(here, &mut memory));
        let mut computer = pin!(open(there, &key, &mut own));
        for _ in 0..100 {
            assert!(poll(computer.as_mut()).is_none() && poll(serve.as_mut()).is_none());
        }
        u.wait(1);
        assert_eq!(u.stage.shell.sheet(), Some(Id::ComputerAsks));
        act(&mut u);
        poll(serve.as_mut())
    };
    (u, end)
}

/// Also on a device without a code, where a lock closes nothing else.
#[test]
fn every_lock_ends_the_session() {
    let (mut u, end) = at_the_question(|u| u.stage.keys(&[Key::Lock]));
    assert_eq!(end, Some(Err(Error::Ended(Reason::Locked))));
    assert_eq!((u.stage.sys.asked(), u.stage.shell.screen()), (None, Id::Lock));
    // Nothing comes back when it is unlocked.
    u.stage.keys(&[Key::Char(' ')]);
    u.wait(200);
    assert_eq!((u.stage.shell.sheet(), u.stage.sys.sync_news()), (None, None));
}

/// A session that is dropped takes its question along.
#[test]
fn a_pulled_cable_takes_the_question_away() {
    let (mut u, end) = at_the_question(|_| {});
    assert_eq!((end, u.stage.sys.asked()), (None, None));
    u.stage.shell.notify(&mut u.stage.sys, hand_apps::Notice::Changed, u.stage.now);
    assert_eq!(u.stage.shell.sheet(), None);
}

/// An answer counts only for the question that was on the screen.
#[test]
fn an_answer_to_another_question_is_none() {
    let (_, end) = at_the_question(|u| {
        let number = u.stage.sys.asked().unwrap().number;
        u.stage.sys.answer_computer(number.wrapping_sub(1), true, true);
        assert!(u.stage.sys.asked().is_some());
    });
    assert_eq!(end, None);
}

/// Without the sync no screen speaks of it.
#[test]
fn a_device_without_it_does_not_offer_it() {
    let mut u = Unit::start(&Parts::new(), Some(NOW));
    let sys = &mut u.stage.sys;
    sys.show_pairing(true);
    assert!(!sys.has_sync() && sys.pairing() == services::Pairing::Off && sys.asked().is_none());
    assert!(sys.computer(0).is_none() && sys.sync_news().is_none());
    while sys.work() != Work::Idle {}
}
