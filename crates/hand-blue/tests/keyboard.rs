//! A device and a keyboard, both with a real host stack, over a radio that is
//! none.

mod air;
mod made;

use air::Air;
use hand_blue::line::{Bonds, News, Order, Stroke, Trouble};
use made::{IRK, Made, PEER, TODAY, TOMORROW, WHEEL, bonds, play, play_in};
use trouble_host::prelude::IoCapabilities;

const A: u8 = 0x04;
const B: u8 = 0x05;

#[test]
fn paired_with_a_passkey_and_then_it_types() {
    let made = Made::new(IoCapabilities::KeyboardOnly);
    let bond = play(&made, Bonds::default(), async |o| {
        let bond = o.pair().await;
        assert!(bond.checked);
        assert_eq!((bond.address, bond.name.as_str()), (PEER, "Keys One"));
        made.press(2, &[A]);
        made.press(0, &[A, B]);
        made.press(0, &[]);
        let want = [(0xe1, true), (A, true), (0xe1, false), (B, true), (A, false), (B, false)];
        for w in want {
            assert_eq!(o.change().await, w);
        }
        assert!(o.air.is_encrypted());
        o.order(Order::Off).await;
        assert_eq!(o.stroke().await, Stroke::Release);
        o.until(|n| matches!(n, News::Off(true)).then_some(())).await;
        assert!(!o.air.is_linked() && !o.rest.is_running());
        bond
    });
    // The device has been off, and only knows the bond.
    play(&made, bonds(bond), async |o| {
        o.until(|n| matches!(n, News::Back(PEER)).then_some(())).await;
        made.press(0, &[B]);
        assert_eq!(o.change().await, (B, true));
        // The keyboard goes with a key held.
        o.air.end(air::TIMED_OUT);
        assert_eq!(o.stroke().await, Stroke::Release);
        o.until(|n| matches!(n, News::Lost).then_some(())).await;
        // It comes back by itself.
        o.until(|n| matches!(n, News::Back(PEER)).then_some(())).await;
        made.press(0, &[A]);
        assert_eq!(o.change().await, (A, true));
        // Forgotten while it is connected.
        o.order(Order::Bonds(Bonds::default())).await;
        assert_eq!(o.stroke().await, Stroke::Release);
        o.pause(100).await;
        assert!(!o.air.is_linked() && !o.air.is_scanning());
    });
}

#[test]
fn a_wrong_passkey() {
    let made = Made::new(IoCapabilities::KeyboardOnly);
    play(&made, Bonds::default(), async |o| {
        let f = o.find().await;
        o.order(Order::Pair(f)).await;
        let key = o.until(|n| if let News::Passkey(k) = n { Some(*k) } else { None }).await;
        made.typed.signal((key + 1) % 1_000_000);
        assert_eq!(o.trouble().await, Trouble::Passkey);
        made.press(0, &[A]);
        o.pause(50).await;
        assert!(!o.has_keys() && !o.air.is_linked());
    });
}

#[test]
fn it_rests_for_somebody_who_needs_its_memory() {
    let made = Made::new(IoCapabilities::KeyboardOnly);
    play(&made, Bonds::default(), async |o| {
        let bond = o.pair().await;
        o.order(Order::Bonds(bonds(bond))).await;
        made.press(0, &[A]);
        assert_eq!(o.change().await, (A, true));
        let resting = o.rest.ask().await;
        assert!(!o.air.is_linked() && !o.rest.is_running());
        assert_eq!(o.stroke().await, Stroke::Release, "before the memory is given away");
        o.until(|n| matches!(n, News::Lost).then_some(())).await;
        o.until(|n| matches!(n, News::Rests).then_some(())).await;
        o.pause(100).await;
        assert!(!o.air.is_scanning());
        // It is over, but somebody else has the memory now.
        o.memory.set(false);
        drop(resting);
        o.pause(100).await;
        assert!(!o.rest.is_running());
        o.memory.set(true);
        o.until(|n| matches!(n, News::Back(PEER)).then_some(())).await;
        made.press(0, &[B]);
        assert_eq!(o.change().await, (B, true));
        // Switched off while it rests.
        let _resting = o.rest.ask().await;
        o.order(Order::Off).await;
        o.until(|n| matches!(n, News::Off(true)).then_some(())).await;
    });
}

/// Without keys to type a number, nobody can tell who stands in between.
#[test]
fn just_works_only_after_a_yes() {
    for answer in [Some(true), Some(false), None] {
        let made = Made::new(IoCapabilities::NoInputNoOutput);
        play(&made, Bonds::default(), async |o| {
            let f = o.find().await;
            o.order(Order::Pair(f)).await;
            o.until(|n| {
                assert!(!matches!(n, News::Passkey(_) | News::Paired(_)));
                matches!(n, News::Unchecked).then_some(())
            })
            .await;
            made.press(0, &[A]);
            o.pause(50).await;
            assert!(!o.has_keys(), "not before the answer");
            if let Some(yes) = answer {
                o.order(Order::Answer(yes)).await;
            }
            if answer == Some(true) {
                let bond = o.until(|n| if let News::Paired(b) = n { Some(*b) } else { None }).await;
                assert!(!bond.checked);
                assert_eq!(o.change().await, (A, true));
            } else {
                assert_eq!(o.trouble().await, Trouble::Refused);
                o.pause(50).await;
                assert!(!o.has_keys() && !o.air.is_linked());
            }
        });
    }
}

#[test]
fn what_has_no_keys_is_no_keyboard() {
    let made = Made { map: WHEEL, ..Made::new(IoCapabilities::KeyboardOnly) };
    play(&made, Bonds::default(), async |o| {
        let f = o.find().await;
        o.order(Order::Pair(f)).await;
        made.typed.signal(o.until(|n| if let News::Passkey(k) = n { Some(*k) } else { None }).await);
        assert_eq!(o.trouble().await, Trouble::NoKeyboard);
    });
}

/// It sends keys as soon as it is connected, whether it may or not.
#[test]
fn keys_before_the_pairing_go_nowhere() {
    let made = Made { rushes: true, ..Made::new(IoCapabilities::KeyboardOnly) };
    play(&made, Bonds::default(), async |o| {
        (0..20).for_each(|_| made.press(0, &[A]));
        let f = o.find().await;
        o.order(Order::Pair(f)).await;
        let key = o.until(|n| if let News::Passkey(k) = n { Some(*k) } else { None }).await;
        o.pause(50).await;
        assert!(made.keys.is_empty(), "it has said them");
        made.press(0, &[A]);
        made.typed.signal(key + 1);
        assert_eq!(o.trouble().await, Trouble::Passkey);
        o.pause(50).await;
        assert!(!o.has_keys());
    });
}

/// Neither one that was reset, nor somebody at its address.
#[test]
fn a_paired_one_with_another_key_types_nothing() {
    let made = Made::new(IoCapabilities::KeyboardOnly);
    let bond = play(&made, Bonds::default(), async |o| o.pair().await);
    for reset in [true, false] {
        let mut other = bond;
        if reset {
            made.bonds.borrow_mut().clear();
        } else {
            other.key[0] ^= 1;
        }
        let rushes = Made { rushes: true, bonds: made.bonds.clone(), ..Made::new(IoCapabilities::KeyboardOnly) };
        play(&rushes, bonds(other), async |o| {
            (0..20).for_each(|_| rushes.press(0, &[A]));
            let why = o.until(|n| if let News::Unusable(PEER, t) = n { Some(*t) } else { None }).await;
            assert_eq!(why, Trouble::Forgotten);
            o.pause(200).await;
            assert!(!o.has_keys());
            assert!(!o.air.is_encrypted());
        });
    }
}

/// Seen on the device, too: a connection that the controller tells of, and that
/// ends before the other side has said a word. One tries again.
#[test]
fn a_connection_that_does_not_come_about_is_begun_again() {
    let made = Made::new(IoCapabilities::KeyboardOnly);
    play(&made, Bonds::default(), async |o| {
        o.air.miss(3);
        let bond = o.pair().await;
        o.order(Order::Bonds(bonds(bond))).await;
        assert_eq!(o.air.links(), 4);
        made.press(0, &[A]);
        assert_eq!(o.change().await, (A, true));
        o.air.end(air::TIMED_OUT);
        o.air.miss(3);
        o.until(|n| matches!(n, News::Back(PEER)).then_some(())).await;
        assert_eq!(o.air.links(), 8);
    });
    // But not for ever, if somebody waits for an answer.
    let made = Made::new(IoCapabilities::KeyboardOnly);
    play(&made, Bonds::default(), async |o| {
        let f = o.find().await;
        o.air.miss(4);
        o.order(Order::Pair(f)).await;
        let why = o.until(|n| if let News::Failed(t) = n { Some(*t) } else { None }).await;
        assert_eq!((why, o.air.links()), (Trouble::Gone, 4));
        o.pair().await;
    });
}

/// Seen on the device: the other side ended the connection while it was being
/// encrypted. That says nothing about the key, and nobody has to pair again.
#[test]
fn a_connection_that_ends_too_early_is_no_wrong_key() {
    let made = Made::new(IoCapabilities::KeyboardOnly);
    let bond = play(&made, Bonds::default(), async |o| o.pair().await);
    play(&made, bonds(bond), async |o| {
        o.air.hang_up(6);
        let bad = o
            .until(|n| match n {
                News::Back(PEER) => Some(None),
                News::Unusable(_, why) => Some(Some(*why)),
                _ => None,
            })
            .await;
        assert_eq!(bad, None);
        assert_eq!(o.air.links(), 7);
        made.press(0, &[A]);
        assert_eq!(o.change().await, (A, true));
    });
}

/// The connection breaks after each number of packets once. It always ends in a
/// word, nothing stays held, and the next try works.
#[test]
fn it_breaks_anywhere() {
    let made = Made::new(IoCapabilities::KeyboardOnly);
    let whole = {
        let air = Air::new(3);
        play_in(&air, &made, Bonds::default(), async |o| o.pair().await);
        air.passed()
    };
    assert!(whole > 40, "{whole}");
    let mut before = None;
    for n in 1..=whole {
        let made = Made::new(IoCapabilities::KeyboardOnly);
        let air = Air::new(n as u64);
        let bond = play_in(&air, &made, Bonds::default(), async |o| {
            let f = o.find().await;
            o.air.break_after(Some(n));
            o.order(Order::Pair(f)).await;
            let first = o
                .until(|n| match n {
                    News::Passkey(k) => {
                        made.typed.signal(*k);
                        None
                    }
                    News::Failed(_) => Some(None),
                    News::Paired(b) => Some(Some(*b)),
                    _ => None,
                })
                .await;
            // What was typed for the try that broke is no answer to the next.
            made.typed.reset();
            match first {
                Some(b) => b,
                None => o.pair().await,
            }
        });
        before = Some((made, bond));
    }
    // The same for one that comes back and types.
    let (made, bond) = before.unwrap();
    for n in 1..=40 {
        let air = Air::new(n as u64);
        play_in(&air, &made, bonds(bond), async |o| {
            o.air.break_after(Some(n));
            let mut held = false;
            for round in 0..6 {
                o.until(|n| matches!(n, News::Back(PEER)).then_some(())).await;
                made.press(0, &[A]);
                o.pause(5).await;
                while let Ok(s) = o.line.keys.try_receive() {
                    held = !matches!(s, Stroke::Release);
                }
                if round > 0 && held {
                    return;
                }
                // On a busy PC the key may still be on its way, and comes when the keyboard is back: then it is
                // held for good reason.
                let (mut stuck, links) = (held, o.air.links());
                o.air.end(air::TIMED_OUT);
                for _ in 0..100 {
                    o.pause(20).await;
                    while let Ok(s) = o.line.keys.try_receive() {
                        held = !matches!(s, Stroke::Release);
                        stuck = held && (stuck || o.air.links() == links);
                    }
                    if !stuck {
                        break;
                    }
                }
                assert!(!stuck, "{n}");
            }
        });
    }
}

/// The owner does something else in the middle of it.
#[test]
fn orders_come_at_any_time() {
    let made = Made::new(IoCapabilities::KeyboardOnly);
    for ms in 0..12 {
        for what in 0..4 {
            play(&made, Bonds::default(), async |o| {
                let f = o.find().await;
                o.order(Order::Pair(f)).await;
                o.pause(ms * ms).await;
                match what {
                    0 => o.order(Order::Cancel).await,
                    1 => o.order(Order::Look).await,
                    2 => o.order(Order::Off).await,
                    _ => drop(o.rest.ask().await),
                }
                if what == 2 {
                    o.until(|n| matches!(n, News::Off(true)).then_some(())).await;
                    assert!(!o.air.is_linked());
                    return;
                }
                o.pause(100).await;
                assert!(!o.air.is_linked() || what == 1, "{what}");
                while o.line.news.try_receive().is_ok() {}
                o.pair().await;
            });
        }
    }
}

/// It changes its address, and is known by the key that it gave away for that.
#[test]
fn one_with_a_private_address_comes_back() {
    let mut made = Made { private: Some(TODAY), ..Made::new(IoCapabilities::KeyboardOnly) };
    let bond = play(&made, Bonds::default(), async |o| o.pair().await);
    assert_eq!((bond.address, bond.identity), (PEER, Some(IRK)));
    made.private = Some(TOMORROW);
    play(&made, bonds(bond), async |o| {
        o.until(|n| matches!(n, News::Back(_)).then_some(())).await;
        made.press(0, &[A]);
        assert_eq!(o.change().await, (A, true));
    });
    // Not if somebody else has such an address.
    let mut other = bond;
    other.identity = Some([7; 16]);
    play(&made, bonds(other), async |o| {
        o.pause(300).await;
        assert!(!o.air.is_linked() && o.air.links() == 0);
    });
}
