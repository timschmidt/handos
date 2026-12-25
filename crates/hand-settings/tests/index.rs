//! The index: smaller than the store, full, and through power cuts with many keys.

#[allow(dead_code)]
#[path = "../fuzz/src/lib.rs"]
mod bodies;

use std::collections::BTreeMap;

use bodies::{SECTORS, SimNor};
use embassy_futures::block_on;
use hand_settings::{Error, MAX_KEYS, MAX_VALUE, SECTOR, Store};

const EXTRA: u16 = 0x06F0;

/// One step of a small LCG (deterministic churn).
fn lcg(s: &mut u32) -> u32 {
    *s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    *s >> 8
}

fn erased() -> SimNor {
    SimNor { mem: vec![0xFF; SECTORS * SECTOR as usize], budget: None }
}

fn read_all<const K: usize>(s: &mut Store<SimNor, SECTORS, K>) -> BTreeMap<u16, Vec<u8>> {
    let keys: Vec<u16> = s.keys().collect();
    let mut m = BTreeMap::new();
    for k in keys {
        let mut b = [0u8; MAX_VALUE];
        let n = block_on(s.get(k, &mut b)).unwrap().unwrap();
        assert!(m.insert(k, b[..n].to_vec()).is_none(), "key {k:#06x} listed twice");
    }
    m
}

fn mount<const K: usize>(mem: Vec<u8>) -> Store<SimNor, SECTORS, K> {
    block_on(Store::<SimNor, SECTORS, K>::mount(SimNor { mem, budget: None })).unwrap()
}

/// A smaller index (128 keys) mounting a store written with more keys: the first 128 keys in log order read with their values, the
/// others are not seen, and its own writes and compactions leave those
/// 128 intact (the other keys are dropped by its first compaction).
#[test]
fn smaller_index_reads_a_bigger_store() {
    let mut s = mount::<MAX_KEYS>(erased().mem);
    let mut want = BTreeMap::new();
    for k in 0..180u16 {
        let v = (k * 3).to_le_bytes().to_vec();
        block_on(s.set(0x0100 + k, &v)).unwrap();
        want.insert(0x0100 + k, v);
    }
    let mut old = mount::<128>(s.into_inner().mem);
    let mut seen = read_all(&mut old);
    assert_eq!(seen.len(), 128);
    for (k, v) in &seen {
        assert_eq!(want.get(k), Some(v));
        assert!(*k < 0x0100 + 128, "the first 128 in log order");
    }
    for i in 0..400u16 {
        let k = 0x0100 + i % 128;
        block_on(old.set(k, &i.to_le_bytes())).unwrap();
        seen.insert(k, i.to_le_bytes().to_vec());
    }
    assert!(old.erases >= 2);
    assert_eq!(read_all(&mut mount::<MAX_KEYS>(old.into_inner().mem)), seen);
}

/// A full index (190 two-byte settings, one of 332 bytes and one of 6)
/// still leaves the sector room to compact: churn never meets
/// `Full`, and a 193rd key is refused without touching the others.
#[test]
fn full_index_before_full_sector() {
    let mut s = mount::<MAX_KEYS>(erased().mem);
    let mut want = BTreeMap::new();
    let n = (MAX_KEYS - 1) as u16;
    for k in 0..n {
        block_on(s.set(0x0100 + k, &k.to_le_bytes())).unwrap();
        want.insert(0x0100 + k, k.to_le_bytes().to_vec());
    }
    block_on(s.set(EXTRA, &[9; 6])).unwrap();
    want.insert(EXTRA, vec![9; 6]);
    assert_eq!(s.indexed(), MAX_KEYS);
    assert_eq!(block_on(s.set(0x7000, &[1, 2])), Err(Error::TooManyKeys));
    let big = 0x0107;
    let mut seed = 7u32;
    for i in 0..2000u32 {
        let r = lcg(&mut seed);
        let k = 0x0100 + (r % u32::from(n)) as u16;
        let v: Vec<u8> = if i % 25 == 0 {
            (0..332).map(|j| (j ^ r) as u8).collect()
        } else if k == big {
            continue;
        } else {
            (r as u16).to_le_bytes().to_vec()
        };
        let k = if i % 25 == 0 { big } else { k };
        block_on(s.set(k, &v)).unwrap();
        want.insert(k, v);
    }
    assert!(s.erases >= 20, "{} erases", s.erases);
    assert_eq!(read_all(&mut mount::<MAX_KEYS>(s.into_inner().mem)), want);
}

type Op = (u16, Option<Vec<u8>>);

fn apply(s: &mut Store<SimNor, SECTORS>, op: &Op) -> Result<(), Error<bodies::Cut>> {
    match &op.1 {
        Some(v) => block_on(s.set(op.0, v)),
        None => block_on(s.remove(op.0)),
    }
}

/// A power cut at every write step while a store of 180 keys takes new values, six new keys and removes
/// through compactions: after the remount every key holds its value
/// before or after the interrupted operation, and the store keeps
/// working. The NOR model also asserts nothing is programmed over bits
/// that are not erased.
#[test]
fn power_cut_at_every_step_with_many_keys() {
    let mut s = mount::<MAX_KEYS>(erased().mem);
    let mut base_model = BTreeMap::new();
    for k in 0..180u16 {
        let v = k.to_le_bytes().to_vec();
        block_on(s.set(0x0100 + k, &v)).unwrap();
        base_model.insert(0x0100 + k, v);
    }
    let base = s.into_inner().mem;
    let mut seed = 0x00C0_FFEEu32;
    let ops: Vec<Op> = (0..200u32)
        .map(|i| {
            let r = lcg(&mut seed);
            let k = 0x0100 + (r % 186) as u16;
            match i % 17 {
                0 => (k, None),
                1 => (k, Some(vec![(r >> 3) as u8; 1 + (r % 60) as usize])),
                _ => (k, Some((r as u16).to_le_bytes().to_vec())),
            }
        })
        .collect();
    let total = {
        let nor = SimNor { mem: base.clone(), budget: Some(u32::MAX) };
        let mut s = block_on(Store::<SimNor, SECTORS>::mount(nor)).unwrap();
        for op in &ops {
            apply(&mut s, op).unwrap();
        }
        assert!(s.erases >= 2, "the workload compacts ({} erases)", s.erases);
        u32::MAX - s.into_inner().budget.unwrap()
    };
    for cut in 0..total {
        let nor = SimNor { mem: base.clone(), budget: Some(cut) };
        let mut s = block_on(Store::<SimNor, SECTORS>::mount(nor)).unwrap();
        let mut model = base_model.clone();
        let mut pending = None;
        for op in &ops {
            match apply(&mut s, op) {
                Ok(()) => {
                    match &op.1 {
                        Some(v) => model.insert(op.0, v.clone()),
                        None => model.remove(&op.0),
                    };
                }
                Err(Error::Nor(bodies::Cut)) => {
                    pending = Some(op.clone());
                    break;
                }
                Err(e) => panic!("cut {cut}: {e:?}"),
            }
        }
        let pending = pending.unwrap_or_else(|| panic!("cut {cut} of {total} never hit"));
        let mut nor = s.into_inner();
        nor.budget = None;
        let mut s = block_on(Store::<SimNor, SECTORS>::mount(nor)).unwrap();
        let got = read_all(&mut s);
        let mut after = model.clone();
        match &pending.1 {
            Some(v) => after.insert(pending.0, v.clone()),
            None => after.remove(&pending.0),
        };
        assert!(got == model || got == after, "cut {cut}: key {:#06x} op {:?}", pending.0, pending.1);
        block_on(s.set(0x0F00, b"after")).unwrap();
        let mut s = mount::<MAX_KEYS>(s.into_inner().mem);
        assert_eq!(read_all(&mut s).get(&0x0F00).map(Vec::as_slice), Some(&b"after"[..]));
    }
}
