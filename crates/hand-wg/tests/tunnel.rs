//! Two of our own sides against each other, with a clock that is moved by hand.
//! `tests/kernel.rs` has the kernel's in place of one of them.

mod common;
use common::*;
use hand_wg::tunnel::{Stamps, State};
use hand_wg::{Endpoint, Tunnel};

#[test]
fn packets_go_both_ways() {
    for shared in [[0; 32], [9; 32]] {
        let (mut a, mut b) = pair(shared);
        assert_eq!((a.t.state(0), a.t.is_ready(0)), (State::Trying, false));
        // Beginning, answer, and an empty one that shows that we have the keys.
        assert_eq!(talk(0, &mut a, &mut b), 3);
        assert_eq!((a.t.state(0), b.t.state(0)), (State::Up, State::Up));
        for n in [0, 1, 11, 12, 13, 700, 1387, 1400] {
            let (there, back) = (packet(IP_A, IP_B, n), packet(IP_B, IP_A, n));
            let m = a.send(5, &there).unwrap();
            // Padded, but never beyond what the way carries.
            assert!(m.len() <= 1420 + 32 && (m.len() % 16 == 0 || m.len() == 1420 + 32));
            assert!(m.windows(20).all(|w| w != &there[..20]));
            b.take(5, A, &m);
            assert_eq!(b.got.pop(), Some(there));
            let m = b.send(5, &back).unwrap();
            a.take(5, B, &m);
            assert_eq!(a.got.pop(), Some(back));
        }
        // Longer than the tunnel carries.
        assert!(a.send(5, &packet(IP_A, IP_B, 1401)).is_none());
    }
}

#[test]
fn another_preshared_key_gives_nothing() {
    let (mut a, _) = pair([1; 32]);
    let (_, mut b) = pair([2; 32]);
    talk(0, &mut a, &mut b);
    assert!(!a.t.is_ready(0) && !b.t.is_ready(0));
}

#[test]
fn only_what_belongs_there_goes_in_and_comes_out() {
    let (mut a, mut b) = pair([0; 32]);
    talk(0, &mut a, &mut b);
    assert!(a.send(1, &packet(IP_A, [10, 9, 0, 9], 8)).is_none());
    // From an address that the other side has no right to.
    let mut free = conf([2; 32], [1; 32], [0; 32], IP_B, IP_A);
    free.add_net(hand_wg::Net::ALL);
    let mut b = Side::new(&free, B, None, 3);
    a.t.moved(6_000, B);
    talk(6_000, &mut a, &mut b);
    let m = b.send(6_001, &packet([10, 9, 0, 7], IP_A, 8)).unwrap();
    a.take(6_001, B, &m);
    assert!(a.got.is_empty());
    // A length that lies.
    let mut p = packet(IP_B, IP_A, 8);
    p[3] = 200;
    assert!(b.send(6_002, &p).is_none());
}

#[test]
fn nothing_counts_twice() {
    let (mut a, mut b) = pair([0; 32]);
    let first = a.out(0).remove(0);
    let answer = b.take(0, A, &first).unwrap();
    // The same beginning again, from somebody else.
    let thief = Endpoint { ip: [203, 0, 113, 6], port: 6 };
    assert!(b.take(1, thief, &first).is_none());
    a.take(1, B, &answer);
    assert!(a.t.is_ready(1));
    a.take(1, thief, &answer);
    assert_eq!(a.t.endpoint(), Some(B));
    let confirm = a.out(1).remove(0);
    b.take(1, A, &confirm);
    let m = a.send(2, &packet(IP_A, IP_B, 8)).unwrap();
    b.take(2, A, &m);
    b.take(2, thief, &m);
    assert_eq!((b.got.len(), b.t.endpoint()), (1, Some(A)));
}

#[test]
fn any_damage_is_noticed() {
    let (mut a, mut b) = pair([3; 32]);
    let first = a.out(0).remove(0);
    let spoilt = |m: &[u8], i: usize| {
        let mut m = m.to_vec();
        m[i] ^= 1 << (i % 8);
        m
    };
    // The second seal, the last 16 bytes, only counts when there are too many.
    for i in 0..first.len() - 16 {
        assert!(b.take(1_100 * i as u64, A, &spoilt(&first, i)).is_none(), "byte {i} of the beginning");
    }
    let now = 200_000;
    let answer = b.take(now, A, &first).unwrap();
    for i in 0..answer.len() - 16 {
        // Its number for its own key is under the seal as well.
        a.take(now, B, &spoilt(&answer, i));
        assert!(!a.t.is_ready(now), "byte {i} of the answer");
    }
    a.take(now, B, &answer);
    b.take(now, A, &a.out(now)[0].clone());
    let m = a.send(now, &packet(IP_A, IP_B, 30)).unwrap();
    // The three bytes behind the kind are zero, or it is no such message.
    for i in 0..m.len() {
        b.take(now, A, &spoilt(&m, i));
        assert!(b.got.is_empty(), "byte {i} of the data");
    }
    for n in 0..m.len() {
        b.take(now, A, &m[..n]);
    }
    b.take(now, A, &m);
    assert_eq!(b.got.len(), 1);
}

/// Tries every five seconds and a bit, for a minute and a half.
#[test]
fn nobody_there() {
    let (mut a, _) = pair([0; 32]);
    let (mut now, mut at) = (0, Vec::new());
    while let Some(due) = a.t.due(now) {
        now = now.max(due);
        at.extend(a.out(now).iter().map(|_| now));
        assert_eq!(a.t.state(now), if now < 12_000 { State::Trying } else { State::Silent });
        assert!(a.t.due(now).is_none_or(|t| t > now), "it would never sleep");
    }
    assert!((17..=18).contains(&at.len()), "{at:?}");
    assert!(at.windows(2).all(|w| (5_000..=5_333).contains(&(w[1] - w[0]))));
    assert!((90_000..91_000).contains(&now));
    // Until somebody wants something again.
    assert!(a.out(500_000).is_empty());
    a.t.want(500_000);
    assert_eq!(a.out(500_000).len(), 1);
    assert_eq!(a.t.state(500_000), State::Silent);
}

/// Runs both sides by what they say is due, with a packet each `every` ms.
fn run(a: &mut Side, b: &mut Side, from: u64, to: u64, every: u64) -> (usize, usize) {
    let (mut now, mut datagrams, mut lost) = (from, 0, 0);
    let mut next = from;
    while now < to {
        datagrams += talk(now, a, b);
        if every > 0 && now >= next {
            next += every;
            match a.send(now, &packet(IP_A, IP_B, 8)) {
                Some(m) => {
                    datagrams += 1;
                    b.take(now, A, &m);
                }
                None => {
                    a.t.want(now);
                    lost += 1;
                }
            }
        }
        let due = [a.t.due(now), b.t.due(now), (every > 0).then_some(next)].into_iter().flatten().min();
        now = due.unwrap_or(to).max(now + 1);
    }
    (datagrams, lost)
}

/// New keys in time: a talk of an hour never waits.
#[test]
fn an_hour_of_talk() {
    let (mut a, mut b) = pair([0; 32]);
    talk(0, &mut a, &mut b);
    let (_, lost) = run(&mut a, &mut b, 0, 3_600_000, 1_000);
    assert_eq!((lost, b.got.len()), (0, 3_600));
}

/// Without anything to say nobody says anything, and the keys go.
#[test]
fn silence_costs_nothing() {
    let (mut a, mut b) = pair([0; 32]);
    talk(0, &mut a, &mut b);
    let (datagrams, _) = run(&mut a, &mut b, 0, 3_600_000, 0);
    // Whoever was only confirmed says once that it has heard that.
    assert!(datagrams <= 2, "{datagrams}");
    assert_eq!((a.t.state(3_600_000), a.t.is_ready(3_600_000)), (State::Idle, false));
    assert_eq!(a.t.due(3_600_000), None);
}

#[test]
fn the_persistent_keepalive() {
    let mut c = conf([1; 32], [2; 32], [0; 32], IP_A, IP_B);
    c.keepalive = 25;
    let mut a = Side::new(&c, A, Some(B), 1);
    let (_, mut b) = pair([0; 32]);
    talk(0, &mut a, &mut b);
    let (datagrams, _) = run(&mut a, &mut b, 0, 1_000_000, 0);
    // 40 of them, and new keys every two minutes, three datagrams each.
    assert!((55..=70).contains(&datagrams), "{datagrams}");
    assert!(b.t.is_ready(1_000_000 - 1) && b.t.state(1_000_000) == State::Up);
    // Nobody there any more: it says so, and does not run in circles.
    let mut now = 1_000_000;
    let mut count = 0;
    while now < 2_000_000 {
        count += a.out(now).len();
        let due = a.t.due(now).unwrap();
        assert!(due > now, "it would never sleep");
        now = due;
    }
    assert_eq!(a.t.state(now), State::Silent);
    assert!((100..200).contains(&count), "{count}");
}

/// Something came and we had nothing to say: after ten seconds an empty one.
/// Something went and nothing came: after fifteen a new handshake.
#[test]
fn both_sides_notice_when_the_other_is_gone() {
    let (mut a, mut b) = pair([0; 32]);
    talk(0, &mut a, &mut b);
    let m = b.send(1_000, &packet(IP_B, IP_A, 8)).unwrap();
    a.take(1_000, B, &m);
    assert!(a.out(10_999).is_empty());
    assert_eq!(a.t.due(1_000), Some(11_000));
    assert_eq!(a.out(11_000)[0].len(), 32);
    a.send(20_000, &packet(IP_A, IP_B, 8)).unwrap();
    assert!(a.out(34_999).is_empty());
    assert_eq!(a.out(35_000)[0].len(), 148);
}

/// The other side begins: a server that has something for us after its key has
/// run out.
#[test]
fn the_other_side_may_begin() {
    let (mut a, mut b) = pair([4; 32]);
    talk(0, &mut a, &mut b);
    b.t.want(400_000);
    assert_eq!(talk(400_000, &mut a, &mut b), 3);
    assert!(a.t.is_ready(400_000) && b.t.is_ready(400_000));
    let m = a.send(400_001, &packet(IP_A, IP_B, 8)).unwrap();
    b.take(400_001, A, &m);
    assert_eq!(b.got.len(), 1);
    // Both at the same moment.
    a.t.want(900_000);
    b.t.want(900_000);
    let (x, y) = (a.out(900_000).remove(0), b.out(900_000).remove(0));
    let (rx, ry) = (b.take(900_000, A, &x).unwrap(), a.take(900_000, B, &y).unwrap());
    a.take(900_000, B, &rx);
    b.take(900_000, A, &ry);
    talk(900_000, &mut a, &mut b);
    for i in 0..5 {
        let m = a.send(900_001 + i, &packet(IP_A, IP_B, 8)).unwrap();
        b.take(900_001 + i, A, &m);
        let m = b.send(900_001 + i, &packet(IP_B, IP_A, 8)).unwrap();
        a.take(900_001 + i, B, &m);
    }
    assert_eq!((b.got.len(), a.got.len()), (6, 5));
}

/// Another network: the same keys go on, and the other side answers to where
/// we are now.
#[test]
fn both_sides_may_move() {
    let (mut a, mut b) = pair([0; 32]);
    talk(0, &mut a, &mut b);
    a.t.lost();
    assert!(!a.t.is_ready(1_000) && a.out(1_000).is_empty());
    a.at = Endpoint { ip: [198, 51, 100, 7], port: 4_000 };
    a.t.moved(2_000, B);
    // Before any new handshake is through.
    let m = a.send(2_000, &packet(IP_A, IP_B, 8)).unwrap();
    b.take(2_000, a.at, &m);
    assert_eq!((b.got.len(), b.t.endpoint()), (1, Some(a.at)));
    assert_eq!(talk(2_000, &mut a, &mut b), 3);
    // And the other one.
    let new = Endpoint { ip: [192, 0, 2, 99], port: 1 };
    let m = b.send(2_001, &packet(IP_B, IP_A, 8)).unwrap();
    a.take(2_001, new, &m);
    assert_eq!(a.t.endpoint(), Some(new));
}

/// After a restart nothing is known but the end of the last stretch of times.
#[test]
fn a_flat_battery_does_not_lock_us_out() {
    let (mut a, mut b) = pair([0; 32]);
    talk(0, &mut a, &mut b);
    let c = conf([1; 32], [2; 32], [0; 32], IP_A, IP_B);
    let again = |stamps, b: &mut Side, now| {
        let mut a = Side::new(&c, A, None, now);
        a.t = Tunnel::new(&c, stamps).unwrap();
        a.t.moved(now, B);
        talk(now, &mut a, b);
        a.t.is_ready(now)
    };
    // It believes that it is 1970: what nobody wrote down is refused.
    assert!(!again(Stamps::new(3, 0), &mut b, 10_000));
    let mut end = Stamps::new(1_800_000_000, 0).end();
    for (i, clock) in [3, 1_800_000_100, 0, 4_000_000_000, 5, u64::MAX].into_iter().enumerate() {
        let stamps = Stamps::new(clock, end);
        assert!(stamps.end() > end);
        end = stamps.end();
        assert!(again(stamps, &mut b, 20_000 + 2_000 * i as u64), "{clock}");
    }
}

/// Too many beginnings in a second: whoever wants an answer has to show where
/// it is. And we do so when the other side asks us.
#[test]
fn cookies_under_load() {
    let c = conf([1; 32], [2; 32], [0; 32], IP_A, IP_B);
    let (_, mut b) = pair([0; 32]);
    let mut replies = Vec::new();
    // Beginnings that are true, but from anywhere.
    for i in 0..40 {
        let mut a = Side::new(&c, A, None, 100 + i);
        a.t = Tunnel::new(&c, Stamps::new(1_800_000_000 + 100_000 * i, 0)).unwrap();
        a.t.moved(0, B);
        let from = Endpoint { ip: [203, 0, 113, i as u8], port: 9 };
        replies.push(b.take(500, from, &a.out(0)[0]).unwrap().len());
    }
    assert_eq!(replies[..4], [92; 4]);
    assert!(replies[4..].iter().all(|n| *n == 64));
    // One of them, in the same second.
    let mut a = Side::new(&c, A, None, 7);
    a.t = Tunnel::new(&c, Stamps::new(1_900_000_000, 0)).unwrap();
    a.t.moved(0, B);
    let (_, mut b) = pair([0; 32]);
    for i in 0..4 {
        let mut o = Side::new(&c, A, Some(B), i);
        b.take(500, A, &o.out(0)[0]);
    }
    let cookie = b.take(500, A, &a.out(0)[0]).unwrap();
    assert_eq!(cookie.len(), 64);
    a.take(100, B, &cookie);
    assert!(a.out(100).is_empty(), "a cookie is no reason to hurry");
    let second = a.out(6_000).remove(0);
    // From where the cookie was made for, and nowhere else.
    assert_eq!(b.take(600, Endpoint { port: 1, ..A }, &second).unwrap().len(), 64);
    let answer = b.take(700, A, &second).unwrap();
    assert_eq!(answer.len(), 92);
    a.take(6_000, B, &answer);
    assert!(a.t.is_ready(6_000));
}
