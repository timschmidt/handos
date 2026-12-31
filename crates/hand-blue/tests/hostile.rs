//! Peers that are no keyboards, and wish the device no good. Between them and
//! the interface is all that is on the device but the radio.

mod air;
mod made;

use air::Air;
use hand_blue::Bond;
use hand_blue::line::{Bonds, News, Order, Trouble};
use made::{Owner, PEER, TELLS, bonds, play_raw};
use std::pin::pin;

const ATT: u16 = 4;
const SIGNALS: u16 = 5;
const PAIRING: u16 = 6;

struct Dice(u64);

impl Dice {
    fn next(&mut self) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize
    }

    fn bytes(&mut self, most: usize) -> Vec<u8> {
        (0..self.next() % (most + 1)).map(|_| self.next() as u8).collect()
    }
}

async fn call(o: &Owner<'_>) {
    o.air.tell(TELLS);
    let f = o.find().await;
    o.order(Order::Pair(f)).await;
    while !o.air.is_linked() {
        o.pause(1).await;
    }
}

/// Answers the request to pair like this.
fn answers(answer: [u8; 6]) -> (Trouble, bool) {
    play_raw(&Air::new(5), Bonds::default(), async |o| {
        call(&o).await;
        loop {
            let (channel, m) = o.air.hear().await;
            if channel == PAIRING {
                // Secure Connections, somebody in between is a danger, and a
                // key of full length.
                assert_eq!((m[0], m[3] & 0x0d, m[4]), (1, 0x0d, 16), "{m:x?}");
                break;
            }
        }
        let [a, b, c, d, e, f] = answer;
        o.air.say(PAIRING, &[2, a, b, c, d, e, f]);
        let why = o.trouble().await;
        (why, o.has_keys())
    })
}

#[test]
fn the_old_way_to_pair_is_not_taken() {
    // With and without a passkey, and Secure Connections with a short key.
    assert_eq!(answers([2, 0, 0x05, 16, 0, 1]), (Trouble::TooOld, false));
    assert_eq!(answers([3, 0, 0x01, 16, 0, 1]), (Trouble::TooOld, false));
    assert_eq!(answers([2, 0, 0x0d, 7, 0, 1]), (Trouble::TooOld, false));
}

/// It says anything at all while the owner pairs.
#[test]
fn noise_while_pairing() {
    let mut dice = Dice(1);
    for round in 0..300 {
        let air = Air::new(round);
        play_raw(&air, Bonds::default(), async |o| {
            call(&o).await;
            for _ in 0..30 {
                noise(&o, &mut dice);
                o.pause(0).await;
            }
            o.air.end(air::ENDED);
            o.pause(5).await;
            assert!(!o.has_keys());
            while let Ok(n) = o.line.news.try_receive() {
                assert!(!matches!(n, News::Paired(_) | News::Off(_) | News::Back(_)), "{n:?}");
            }
            // And it still works.
            o.order(Order::Off).await;
            o.until(|n| {
                assert!(!matches!(n, News::Off(false)));
                matches!(n, News::Off(true)).then_some(())
            })
            .await;
        });
    }
}

fn noise(o: &Owner<'_>, dice: &mut Dice) {
    let channel = [ATT, ATT, SIGNALS, PAIRING, PAIRING, dice.next() as u16][dice.next() % 6];
    match dice.next() % 6 {
        // A length that does not fit, or half a message.
        0 => {
            let mut p = (dice.next() as u16 % 300).to_le_bytes().to_vec();
            p.extend_from_slice(&channel.to_le_bytes());
            p.extend_from_slice(&dice.bytes(30));
            o.air.piece(!dice.next().is_multiple_of(3), &p);
        }
        1 => o.air.piece(false, &dice.bytes(40)),
        2 => o.air.piece(true, &dice.bytes(3)),
        _ => {
            let mut m = dice.bytes(68);
            if let Some(first) = m.first_mut() {
                *first %= 0x20;
            }
            o.air.say(channel, &m);
        }
    }
}

fn paired() -> Bonds {
    bonds(Bond { name: "Keys".into(), address: PEER, identity: None, key: [9; 16], checked: true })
}

/// It has the key, but lies about what it is. Every search comes to an end, and
/// nothing falls over.
#[test]
fn lies_about_its_places() {
    let mut dice = Dice(2);
    let mut most = 0;
    for round in 0..400 {
        let air = Air::new(round);
        air.tell(TELLS);
        play_raw(&air, paired(), async |o| {
            while o.air.key_of_central().is_none() {
                o.pause(1).await;
            }
            assert_eq!(o.air.key_of_central(), Some([9; 16]));
            o.air.secure(true);
            let mut asked = 0;
            let answers = async {
                loop {
                    let (channel, m) = o.air.hear().await;
                    if channel != ATT {
                        continue;
                    }
                    asked += 1;
                    o.air.say(ATT, &answer(&m, &mut dice, round % 4 == 0));
                }
            };
            let ended = async {
                while o.air.is_linked() && !matches!(o.line.news.try_receive(), Ok(News::Back(_) | News::Unusable(..)))
                {
                    o.pause(1).await;
                }
            };
            embassy_futures::select::select(pin!(answers), pin!(ended)).await;
            most = most.max(asked);
        });
    }
    // 4 services, 16 places in each, and the pieces of a map.
    assert!(most < 400, "{most} questions");
    assert!(most > 20, "{most} questions: it never came far");
}

/// To a question of the attribute protocol, something that begins as an answer
/// should. `wild`: and nothing more than that.
fn answer(m: &[u8], dice: &mut Dice, wild: bool) -> Vec<u8> {
    let at = u16::from_le_bytes([m.get(1).copied().unwrap_or(0), m.get(2).copied().unwrap_or(0)]);
    if wild || dice.next().is_multiple_of(24) {
        let mut a = dice.bytes(60);
        a.insert(0, m[0] + 1);
        return a;
    }
    let near = |dice: &mut Dice| at.saturating_add((dice.next() % 5) as u16);
    match m[0] {
        0x06 => {
            let mut a = vec![7];
            for _ in 0..=dice.next() % 4 {
                let from = near(dice);
                a.extend_from_slice(&from.to_le_bytes());
                a.extend_from_slice(&from.saturating_add((dice.next() % 90) as u16).to_le_bytes());
            }
            a
        }
        0x08 => {
            let mut a = vec![9, 7];
            let mut place = at;
            for _ in 0..=dice.next() % 3 {
                a.extend_from_slice(&place.to_le_bytes());
                a.push([0x10, 0x12, 0x02][dice.next() % 3]);
                a.extend_from_slice(&place.saturating_add(1).to_le_bytes());
                a.extend_from_slice([&[0x4d, 0x2a], &[0x4b, 0x2a]][dice.next() % 2]);
                place = place.saturating_add(2);
            }
            a
        }
        0x04 => {
            let mut a = vec![5, 1];
            for i in 0..=(dice.next() % 3) as u16 {
                a.extend_from_slice(&at.saturating_add(i).to_le_bytes());
                a.extend_from_slice([&[0x02, 0x29], &[0x08, 0x29]][dice.next() % 2]);
            }
            a
        }
        0x0a if dice.next().is_multiple_of(2) => vec![0x0b, 1, 1],
        0x0a => {
            let mut a = vec![0x0b];
            a.extend_from_slice(&made::MAP[..22]);
            a
        }
        0x0c => {
            let from = usize::from(u16::from_le_bytes([m[3], m[4]]));
            let mut a = vec![0x0d];
            a.extend_from_slice(made::MAP.get(from..).map_or(&[][..], |r| &r[..r.len().min(22)]));
            a
        }
        0x02 => vec![3, 23, 0],
        what => vec![what + 1],
    }
}

/// A paired keyboard never ends the search for its map.
#[test]
fn a_map_without_an_end() {
    let air = Air::new(1);
    air.tell(TELLS);
    play_raw(&air, paired(), async |o| {
        while o.air.key_of_central().is_none() {
            o.pause(1).await;
        }
        o.air.secure(true);
        let answers = async {
            loop {
                let (_, m) = o.air.hear().await;
                let at = [m[1], m[2]];
                o.air.say(
                    ATT,
                    &match m[0] {
                        0x06 => vec![7, at[0], at[1], 0xff, 0xff],
                        0x08 => vec![9, 7, at[0], at[1], 2, at[0].wrapping_add(1), at[1], 0x4b, 0x2a],
                        0x0a | 0x0c => vec![m[0] + 1; 23],
                        _ => vec![1, m[0], at[0], at[1], 0x0a],
                    },
                );
            }
        };
        let why = o.until(|n| if let News::Unusable(_, t) = n { Some(*t) } else { None });
        match embassy_futures::select::select(pin!(answers), pin!(why)).await {
            embassy_futures::select::Either::Second(_) => {}
            embassy_futures::select::Either::First(never) => never,
        }
        assert!(!o.has_keys());
    });
}
