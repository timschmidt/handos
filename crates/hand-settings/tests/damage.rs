//! One damaged byte anywhere in the region, before mounting or while the store is in use: no key loses more than its
//! last change.

#[allow(dead_code)]
#[path = "../fuzz/src/lib.rs"]
mod bodies;

use std::collections::BTreeMap;

use bodies::{SECTORS, SimNor};
use embassy_futures::block_on;
use hand_settings::{MAX_VALUE, SECTOR, Store};

type S = Store<SimNor, SECTORS>;
type Values = BTreeMap<u16, Option<Vec<u8>>>;

fn get(s: &mut S, k: u16) -> Option<Vec<u8>> {
    let mut b = [0u8; MAX_VALUE];
    block_on(s.get(k, &mut b)).unwrap().map(|n| b[..n].to_vec())
}

fn erased() -> S {
    block_on(S::mount(SimNor { mem: vec![0xFF; SECTORS * SECTOR as usize], budget: None })).unwrap()
}

/// `now` has every key at its newest value, but for at most one at the value before.
fn at_most_one_step_back(now: &Values, last: &Values, before: &Values, what: &str) {
    let back: Vec<_> = last.keys().filter(|k| now[*k] != last[*k]).collect();
    assert!(back.len() <= 1, "{what}: keys {back:?}");
    for k in back {
        assert_eq!(now[k], before[k], "{what}: key {k}");
    }
}

fn check(mem: &[u8], last: &Values, before: &Values) {
    let keys = || last.keys().copied();
    let mut fallbacks = 0;
    for at in 0..mem.len() {
        for value in [mem[at] ^ 0x10, 0x00, 0xFF] {
            if value == mem[at] {
                continue;
            }
            let what = format!("byte {at:#x} from {:#04x} to {value:#04x}", mem[at]);
            let mut hurt = mem.to_vec();
            hurt[at] = value;
            let mut s = block_on(S::mount(SimNor { mem: hurt.clone(), budget: None })).unwrap();
            let mounted: Values = keys().map(|k| (k, get(&mut s, k))).collect();
            at_most_one_step_back(&mounted, last, before, &what);
            fallbacks += usize::from(mounted != *last);

            // The same while the store is in use, seen by reads alone.
            let mut s = block_on(S::mount(SimNor { mem: mem.to_vec(), budget: None })).unwrap();
            s.nor_mut().mem = hurt;
            let running: Values = keys().map(|k| (k, get(&mut s, k))).collect();
            at_most_one_step_back(&running, last, before, &what);

            // The store goes on.
            block_on(s.set(500, b"new")).unwrap();
            let later: Values = keys().map(|k| (k, get(&mut s, k))).collect();
            at_most_one_step_back(&later, last, before, &what);
            let mut s = block_on(S::mount(s.into_inner())).unwrap();
            let later: Values = keys().map(|k| (k, get(&mut s, k))).collect();
            at_most_one_step_back(&later, last, before, &what);
            assert_eq!(get(&mut s, 500).as_deref(), Some(&b"new"[..]), "{what}");
        }
    }
    assert!(fallbacks > 50, "the damage was seen {fallbacks} times");
}

/// Every key written twice, one of them removed at the end.
#[test]
fn in_the_first_sector() {
    let mut s = erased();
    let (mut last, mut before) = (Values::new(), Values::new());
    for round in 0..2u8 {
        for k in 0..12u16 {
            let v = vec![round * 100 + k as u8; 1 + usize::from(k) * 5];
            block_on(s.set(k, &v)).unwrap();
            before.insert(k, last.insert(k, Some(v)).unwrap_or(None));
        }
    }
    block_on(s.remove(3)).unwrap();
    before.insert(3, last.insert(3, None).unwrap());
    assert_eq!(s.erases, 1);
    check(&s.into_inner().mem, &last, &before);
}

/// Shortly after a compaction: most keys have a single record in the active sector, the older ones are in the sector
/// before.
#[test]
fn after_a_compaction() {
    let mut s = erased();
    let (mut last, mut before) = (Values::new(), Values::new());
    let mut i = 0u32;
    let mut more = 4;
    while more > 0 {
        let k = (i * 7 % 15) as u16;
        let v = i.to_le_bytes().repeat(1 + i as usize % 9);
        let erases = s.erases;
        block_on(s.set(k, &v)).unwrap();
        before.insert(k, last.insert(k, Some(v)).unwrap_or(None));
        if s.erases >= 6 {
            // The record that did not fit is the first after the copies.
            more -= u32::from(erases == s.erases);
        }
        i += 1;
    }
    check(&s.into_inner().mem, &last, &before);
}
