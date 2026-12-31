//! What the vault borrows is wiped, however the borrowing ends. The bytes are
//! looked at, not the calls.
use super::*;
use crate::finish;
use crate::keeper::{self, Keeper};
use core::convert::Infallible;
use core::fmt::Write;
use core::future::{pending, poll_fn};
use core::sync::atomic::{AtomicU32, Ordering};
use core::task::Poll;
use hand_apps::services::{Lock, NotKept, Piece, SecretKind};
use hand_apps::strings::EN;
use hand_sim::flash::Flash;
use hand_vault::kdf::Cost;
use std::boxed::Box;
use std::string::String;
use std::vec::Vec;

const PLAIN: &[u8] = b"correct horse battery staple";
/// As long as a sealed entry with that in it, or longer.
const SEALED_LEN: usize = 200;

/// Memory that no stack has to hold, given up for the length of the test.
fn keep<T: Send + 'static>(make: impl FnOnce() -> T + Send + 'static) -> &'static mut T {
    let make = std::thread::Builder::new().stack_size(32 << 20).spawn(move || Box::new(make()));
    Box::leak(make.unwrap().join().unwrap())
}

fn dice(out: &mut [u8]) {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    out.fill_with(|| (NEXT.fetch_add(1, Ordering::Relaxed).wrapping_mul(2_654_435_761) >> 24) as u8);
}

fn organiser() -> Organiser<'static, Flash> {
    let mut flash = Flash::new(0x10_0000);
    Organiser::format(&mut flash, &mut { StoreWork::NEW }).unwrap();
    Organiser::mount(flash, keep(Full::new), dice, &EN).unwrap().0
}

fn entry(o: &mut Organiser<'static, Flash>) -> u32 {
    let put = |out: &mut [u8]| {
        out[..SEALED_LEN].fill(0x55);
        Some(SEALED_LEN)
    };
    o.put_sealed(0, put).unwrap()
}

/// Whether somebody could find the text in what was lent.
fn is_left(o: &Organiser<'static, Flash>, text: &[u8]) -> bool {
    let s = &*o.0.borrow();
    [&s.scratch.read, &s.scratch.other, &s.scratch.write].iter().any(|b| b.windows(text.len()).any(|w| w == text))
}

fn is_clean(o: &Organiser<'static, Flash>) -> bool {
    let s = &*o.0.borrow();
    s.scratch.read.iter().chain(&s.scratch.other).all(|b| *b == 0)
}

fn fill(room: &mut [u8]) {
    room[..PLAIN.len()].copy_from_slice(PLAIN);
    // The last bytes count as well.
    *room.last_mut().unwrap() = 1;
}

#[test]
fn after_reading() {
    let mut o = organiser();
    let id = entry(&mut o);
    // To the end, and out of it early.
    for early in [false, true] {
        let done = o.open_sealed(id, |record, room| {
            assert_eq!((record.len(), room.len()), (SEALED_LEN, SEALED_LEN));
            fill(room);
            (!early).then_some(())?;
            Some(room[0])
        });
        assert_eq!(done, Some((!early).then_some(PLAIN[0])));
        assert!(is_clean(&o), "early: {early}");
    }
    assert!(o.open_sealed(id + 1, |_, _| ()).is_none());
}

#[test]
fn after_writing() {
    let mut o = organiser();
    let id = entry(&mut o);
    let failed = o.rewrite_sealed(id, |r| {
        assert_eq!(r.new.len(), MAX_ENTRY);
        fill(r.old);
        fill(r.new);
        r.was.filter(|w| w.len() > SEALED_LEN).ok_or("early")?;
        Ok(1)
    });
    assert_eq!(failed, Err("early"));
    assert!(is_clean(&o));
    // Nothing has changed.
    assert!(o.sealed(id, |record| record == [0x55; SEALED_LEN]).unwrap());

    let done = o.rewrite_sealed(id, |r| {
        fill(r.old);
        fill(r.new);
        r.out[..3].copy_from_slice(b"new");
        Ok::<_, Infallible>(3)
    });
    assert_eq!(done, Ok(Some(id)));
    assert!(is_clean(&o));
    assert_eq!(o.sealed(id, <[u8]>::to_vec).unwrap(), b"new");
}

/// Nobody waits with one today. If somebody ever does and is dropped there, it
/// is wiped as well.
#[test]
fn after_a_future_that_never_ends() {
    let mut room = [0; 64];
    {
        let mut work = Box::pin(async {
            let lent = Lent(&mut room);
            fill(lent.0);
            pending::<()>().await;
            drop(lent);
        });
        finish(poll_fn(|cx| {
            assert!(work.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        }));
    }
    assert_eq!(room, [0; 64]);
}

/// The vault itself: a form that is refused, one that is stored, looking at
/// it, and then the lock.
#[test]
fn after_the_vault() {
    let mut o = organiser();
    let lock = Flash::new(keeper::LOCK);
    let cost = Cost { kib: 64, passes: 1 };
    let mut k = Keeper::mount(lock, keep(keeper::Safe::new), dice, cost, &mut o).unwrap_or_else(|e| panic!("{e:?}"));
    let secret = core::str::from_utf8(PLAIN).unwrap();
    let typed = |k: &mut Keeper<'static, Flash>, what, text: &str| {
        let to = k.secret_draft(what).unwrap();
        to.splice(0..to.text().len(), text);
    };

    k.edit_secret(&o, 0, SecretKind::Login, false);
    typed(&mut k, Piece::Password, secret);
    assert_eq!(k.keep_draft(&mut o, false), Err(NotKept::NoTitle));
    assert!(is_clean(&o));
    typed(&mut k, Piece::Title, "Stable");
    typed(&mut k, Piece::Otp, "no code");
    assert_eq!(k.keep_draft(&mut o, false), Err(NotKept::BadOtp));
    assert!(is_clean(&o));
    typed(&mut k, Piece::Otp, "");
    let id = k.keep_draft(&mut o, false).unwrap();
    assert!(is_clean(&o) && !is_left(&o, PLAIN));
    assert_eq!(k.secret_by_id(id).unwrap().title.as_str(), "Stable");

    // Again, with the entry that is there.
    k.edit_secret(&o, id, SecretKind::Login, false);
    typed(&mut k, Piece::User, "horse");
    assert_eq!(k.keep_draft(&mut o, false), Ok(id));
    assert!(is_clean(&o) && !is_left(&o, PLAIN));
    let mut out = String::new();
    k.reveal(&o, id, Piece::Password, &mut out);
    assert_eq!(out, secret);
    // Whoever reads it stops in the middle.
    struct Tired;
    impl Write for Tired {
        fn write_str(&mut self, _: &str) -> core::fmt::Result {
            Err(core::fmt::Error)
        }
    }
    k.reveal(&o, id, Piece::Password, &mut Tired);
    assert!(is_clean(&o));

    k.edit_secret(&o, id, SecretKind::Login, false);
    k.close(Lock::Vault);
    o.lock();
    let all: Vec<bool> = [PLAIN, b"horse"].iter().map(|t| is_left(&o, t)).collect();
    assert_eq!(all, [false, false]);
    assert!(is_clean(&o));
}
