use hand_net::wifi::*;
use hand_vault::kdf::Cost;
use hand_vault::keys::{Keys, Purpose};
use hand_vault::lock::{Lock, NewCode, PARTITION, Style};
use hand_vault::{Block, NoRandom, Random};

use crate::flash::Flash;
use crate::net::run;

struct Count(u64);
impl Random for Count {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), NoRandom> {
        out.fill_with(|| {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (self.0 >> 56) as u8
        });
        Ok(())
    }
}

fn keys(seed: u64) -> Keys {
    let mut keys = Keys::new();
    let mut code = NewCode::new(Style::Pin, Cost { kib: 8, passes: 1 }, &mut Count(seed)).unwrap();
    code.derive(b"123456", b"", &mut [Block::new(); 8]).unwrap();
    let flash = Flash::new(PARTITION as usize);
    run(Lock::create(flash, &mut code, &mut Count(seed + 1), 0, &mut keys)).unwrap();
    keys
}

fn ssid(s: &str) -> Ssid {
    Ssid::new(s.as_bytes()).unwrap()
}

fn network(keys: &Keys, name: &str, p: Protection) -> Network {
    let password = (p != Protection::None).then_some("correct horse");
    let mut n = Network::new(ssid(name), p, password, &keys.sealer(Purpose::Wifi).unwrap(), &mut Count(9)).unwrap();
    n.auto = true;
    n
}

#[test]
fn records() {
    let mut keys = keys(1);
    let mut n = network(&keys, "Home", Protection::Wpa2);
    (n.rank, n.used, n.hidden) = (-3, 20_800, true);
    let b = n.encode();
    assert!(!b.windows(7).any(|w| w == b"correct"));
    assert!(Network::decode(&b).unwrap() == n);
    // The screen is locked: the network must still work.
    keys.lock();
    let sealer = keys.sealer(Purpose::Wifi).unwrap();
    assert_eq!(n.password(&sealer).unwrap().unwrap().as_str(), "correct horse");
    assert!(network(&keys, "Cafe", Protection::None).password(&sealer).unwrap().is_none());
    // Every changed byte of name, protection and password is found.
    for i in [2, 4].into_iter().chain(9..13).chain(9 + MAX_SSID..RECORD) {
        let mut bad = b;
        bad[i] ^= 3;
        let opened = Network::decode(&bad).and_then(|n| n.password(&sealer).map(|p| p.is_some()));
        assert!(opened.is_err(), "byte {i}");
    }
    let other = self::keys(5);
    assert!(n.password(&other.sealer(Purpose::Wifi).unwrap()).is_err());
    assert!(Network::decode(&b[1..]).is_err() && Network::decode(&[0; RECORD]).is_err());
    const { assert!(RECORD <= 1024) };
}

#[test]
fn random_records() {
    let mut r = Count(77);
    for _ in 0..20_000 {
        let mut b = [0; RECORD];
        r.fill(&mut b).unwrap();
        (b[0], b[1], b[2], b[4]) = (1, b[1] & 3, b[2] & 3, b[4] & 63);
        if let Ok(n) = Network::decode(&b) {
            assert!(!n.ssid.bytes().is_empty() && Network::decode(&n.encode()).unwrap() == n);
        }
    }
}

#[test]
fn passwords() {
    let keys = keys(1);
    let sealer = keys.sealer(Purpose::Wifi).unwrap();
    let new = |p, password: Option<&str>| Network::new(ssid("x"), p, password, &sealer, &mut Count(3)).map(|_| ());
    for good in ["12345678", &"x".repeat(63), &"0aF9".repeat(16)] {
        assert_eq!(new(Protection::Wpa3, Some(good)), Ok(()));
    }
    for bad in ["", "1234567", &"x".repeat(64), &"a".repeat(65), "pässword", "tab\ttab1"] {
        assert_eq!(new(Protection::Wpa2, Some(bad)), Err(Error::Password), "{bad}");
    }
    assert_eq!(new(Protection::Wpa2, None), Err(Error::Password));
    assert_eq!(new(Protection::None, Some("12345678")), Err(Error::Password));
    assert_eq!(Ssid::new(b"").unwrap_err(), Error::Name);
    assert_eq!(Ssid::new(&[b'a'; 33]).unwrap_err(), Error::Name);
}

fn seen(name: &str, offers: Offers, signal: i8) -> Seen {
    Seen { ssid: ssid(name), offers, signal }
}

fn join(place: usize, seen: usize) -> Choice {
    Choice::Join { place, seen }
}

#[test]
fn never_weaker_than_saved() {
    let keys = keys(1);
    let mut saved = Saved::new();
    saved.put(network(&keys, "Home", Protection::Wpa2)).unwrap();
    saved.put(network(&keys, "Work", Protection::Wpa3)).unwrap();
    let c = |s: Seen| saved.choose(&[s], None, 0);
    for bad in [Offers::Open, Offers::Broken, Offers::Enterprise] {
        assert_eq!(c(seen("Home", bad, -30)), Choice::Stay, "{bad:?}");
    }
    for good in [Offers::Wpa2, Offers::Wpa2Wpa3, Offers::Wpa3] {
        assert_eq!(c(seen("Home", good, -30)), join(0, 0));
    }
    assert_eq!(c(seen("Work", Offers::Wpa2, -30)), Choice::Stay);
    assert_eq!(c(seen("Work", Offers::Wpa2Wpa3, -30)), join(1, 0));
    // A stronger liar beside the right one.
    let all = [seen("Home", Offers::Open, -20), seen("Home", Offers::Wpa2, -70)];
    assert_eq!(saved.choose(&all, None, 0), join(0, 1));
    assert_eq!(c(seen("Unknown", Offers::Open, -30)), Choice::Stay);

    // Open networks wait for the owner's word.
    let mut open = network(&keys, "Cafe", Protection::None);
    open.auto = false;
    let place = saved.put(open).unwrap();
    assert_eq!(saved.choose(&[seen("Cafe", Offers::Open, -30)], None, 0), Choice::Stay);
    open.auto = true;
    assert_eq!(saved.put(open).unwrap(), place);
    assert_eq!(saved.choose(&[seen("Cafe", Offers::Open, -30)], None, 0), join(place, 0));
    // Saved open, now with a password.
    assert_eq!(saved.choose(&[seen("Cafe", Offers::Wpa2, -30)], None, 0), Choice::Stay);
}

#[test]
fn the_best_and_not_to_and_fro() {
    let keys = keys(1);
    let mut saved = Saved::new();
    for name in ["A", "B", "C"] {
        let mut n = network(&keys, name, Protection::Wpa2);
        n.rank = i8::from(name == "C");
        saved.put(n).unwrap();
    }
    let w = |name, signal| seen(name, Offers::Wpa2, signal);
    assert_eq!(saved.choose(&[w("A", -80), w("B", -60)], None, 0), join(1, 1));
    assert_eq!(saved.choose(&[w("A", -60), w("B", -50), w("C", -80)], None, 0), join(2, 2));
    assert_eq!(saved.choose(&[w("A", -89)], None, 0), Choice::Stay);
    // Both good: the last used.
    assert!(saved.joined(0, 20_800) && !saved.joined(0, 20_800));
    assert_eq!(saved.choose(&[w("A", -65), w("B", -40)], None, 0), join(0, 0));

    let on = |place, signal| Some(Present { place, signal, busy: false });
    let c = |all: &[Seen], present| saved.choose(all, present, 0);
    assert_eq!(c(&[w("A", -65), w("B", -40)], on(0, -65)), Choice::Stay);
    assert_eq!(c(&[w("A", -78), w("B", -70)], on(0, -78)), Choice::Stay);
    assert_eq!(c(&[w("A", -84), w("B", -70)], on(0, -84)), join(1, 1));
    // The favourite only when it works well.
    assert_eq!(c(&[w("C", -75)], on(0, -60)), Choice::Stay);
    assert_eq!(c(&[w("C", -65)], on(0, -60)), join(2, 0));
    // Never down from the favourite as long as it holds.
    assert_eq!(c(&[w("A", -40)], on(2, -80)), Choice::Stay);
    assert_eq!(c(&[w("A", -40)], on(2, -85)), join(0, 0));
    // Not while something depends on it.
    assert_eq!(c(&[w("B", -40)], Some(Present { place: 0, signal: -87, busy: true })), Choice::Stay);
}

#[test]
fn failures() {
    let keys = keys(1);
    let mut saved = Saved::new();
    let home = network(&keys, "Home", Protection::Wpa2);
    saved.put(home).unwrap();
    let at = |s: &Saved, now| s.choose(&[seen("Home", Offers::Wpa2, -50)], None, now) == join(0, 0);
    saved.failed(0, Failure::Other, 100);
    assert!(!at(&saved, 109) && at(&saved, 110));
    for _ in 0..200 {
        saved.failed(0, Failure::Other, 1000);
    }
    assert!(!at(&saved, 1599) && at(&saved, 1600));
    saved.joined(0, 1);
    assert!(at(&saved, 0));
    saved.failed(0, Failure::WrongPassword, 0);
    assert!(at(&saved, 10) && !saved.needs_password(0));
    saved.failed(0, Failure::WrongPassword, 10);
    assert!(!at(&saved, u64::MAX) && saved.needs_password(0));
    saved.put(home).unwrap();
    assert!(at(&saved, 0));
    saved.remove(0);
    assert!(!at(&saved, 0) && saved.iter().count() == 0);
}

#[test]
fn places_and_hidden_ones() {
    let keys = keys(1);
    let mut saved = Saved::new();
    for i in 0..MAX_SAVED {
        assert_eq!(saved.put(network(&keys, &format!("n{i}"), Protection::Wpa2)), Ok(i));
    }
    assert_eq!(saved.put(network(&keys, "more", Protection::Wpa2)), Err(Error::Full));
    let mut hidden = network(&keys, "n5", Protection::Wpa2);
    hidden.hidden = true;
    assert_eq!(saved.put(hidden), Ok(5));
    assert_eq!(saved.to_call().collect::<Vec<_>>(), [&ssid("n5")]);
    let mut again = Saved::new();
    for (i, n) in saved.iter() {
        again.restore(i, &n.encode()).unwrap();
    }
    assert!(again.iter().eq(saved.iter()));
    assert_eq!(again.restore(MAX_SAVED, &hidden.encode()), Err(Error::Full));
}
