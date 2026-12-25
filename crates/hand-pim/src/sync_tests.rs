//! Two sides, random edits, breaks anywhere: equal in the end, nothing lost.

use crate::record::Kind;
use crate::store::*;
use crate::sync::*;
use crate::testing::*;
use std::collections::BTreeMap;

/// Change counter, and the record unless it is deleted.
type Kept = (u32, Option<(Class, Vec<u8>)>);

/// The slow and obvious side: a map with a counter.
#[derive(Clone, Default)]
struct Files {
    records: BTreeMap<u32, Kept>,
    change: u32,
    next: u32,
    /// Fails after this many calls.
    left: Option<u32>,
}

impl Files {
    fn set(&mut self, id: u32, v: Option<(Class, Vec<u8>)>) -> u32 {
        if let Some((change, old)) = self.records.get(&id)
            && *old == v
        {
            return *change;
        }
        self.change += 1;
        self.records.insert(id, (self.change, v));
        self.change
    }

    fn call(&mut self) -> Result<(), ()> {
        match &mut self.left {
            Some(0) => return Err(()),
            Some(n) => *n -= 1,
            None => {}
        }
        Ok(())
    }

    fn entries(&self) -> Vec<Entry> {
        let one = |(id, (change, v)): (&u32, &Kept)| Entry {
            id: *id,
            change: *change,
            deleted: v.is_none(),
            digest: v.as_ref().map_or(0, |(c, v)| Digest::of(*c, v)),
        };
        self.records.iter().map(one).collect()
    }

    fn alive(&self) -> BTreeMap<u32, (Class, Vec<u8>)> {
        self.records.iter().filter_map(|(id, r)| Some((*id, r.1.clone()?))).collect()
    }
}

impl Side for Files {
    type Error = ();

    async fn get<'b>(&mut self, id: u32, buf: &'b mut [u8]) -> Result<Option<Version<'b>>, ()> {
        self.call()?;
        let Some((change, Some((c, v)))) = self.records.get(&id) else { return Ok(None) };
        buf[..v.len()].copy_from_slice(v);
        Ok(Some((*c, *change, &buf[..v.len()])))
    }

    async fn put(&mut self, id: u32, over: Option<u32>, class: Class, content: &[u8]) -> Result<Option<u32>, ()> {
        self.call()?;
        let now = self.records.get(&id).map_or(0, |r| r.0);
        Ok(over.is_none_or(|o| o == now).then(|| self.set(id, Some((class, content.to_vec())))))
    }

    async fn delete(&mut self, id: u32, over: u32) -> Result<Option<u32>, ()> {
        self.call()?;
        let now = self.records.get(&id).map_or(0, |r| r.0);
        Ok((over == now).then(|| self.set(id, None)))
    }
}

/// Returns the text that the edit replaced or deleted.
fn edit(f: &mut Files, x: &mut Random, n: &mut u32, latest: &mut BTreeMap<u32, Option<Vec<u8>>>) -> Option<Vec<u8>> {
    let class = Class { category: x.below(3) as u8, ..Class::new(Kind(1 + x.below(4) as u8)) };
    let alive: Vec<u32> = f.alive().into_keys().collect();
    *n += 1;
    // Sometimes the same text, so that both sides make the same change.
    let text = if x.below(6) == 0 { b"same".to_vec() } else { n.to_string().into_bytes() };
    let pick = |x: &mut Random| alive[x.below(alive.len())];
    let (id, v) = match x.below(5) {
        0 | 1 => {
            f.next += 1;
            (f.next, Some(text))
        }
        _ if alive.is_empty() => return None,
        2 | 3 => (pick(x), Some(text)),
        _ => (pick(x), None),
    };
    let old = f.alive().remove(&id).map(|v| v.1);
    let before = f.change;
    let class = if id < FIRST_ID { Class::new(Kind::SYSTEM) } else { class };
    f.set(id, v.clone().map(|v| (class, v)));
    // The same contents again are no edit.
    if f.change != before {
        latest.insert(id, v);
    }
    old
}

fn save(base: &mut Vec<Base>, u: Update) {
    let id = match u {
        Update::Set(b) => b.id,
        Update::Remove(id) => id,
    };
    let at = base.binary_search_by_key(&id, |b| b.id);
    match (u, at) {
        (Update::Set(b), Ok(i)) => base[i] = b,
        (Update::Set(b), Err(i)) => base.insert(i, b),
        (_, Ok(i)) => drop(base.remove(i)),
        _ => {}
    }
}

#[test]
fn ends_equal_and_loses_nothing() {
    let mut x = Random(31);
    let mut buf = [0; 64];
    let (mut kept_both, mut broken) = (0, 0);
    for _ in 0..1500 {
        let mut sides = [Files { next: 1 << 24, ..Files::default() }, Files { next: 2 << 24, ..Files::default() }];
        let (mut base, mut n) = (Vec::new(), 0);
        for _ in 0..4 {
            // Each side's own last word on the records it touched.
            let mut latest = [BTreeMap::new(), BTreeMap::new()];
            let (known, mut notes_lost, mut touched) = (sides[0].alive(), false, [Vec::new(), Vec::new()]);
            for (f, l) in sides.iter_mut().zip(&mut latest) {
                for _ in 0..x.below(12) {
                    edit(f, &mut x, &mut n, l);
                }
            }
            loop {
                let [a, b] = &mut sides;
                let (ea, eb) = (a.entries(), b.entries());
                let old = base.clone();
                (a.left, b.left) = (None, None);
                if x.below(2) == 0 {
                    a.left = Some(x.below(20) as u32);
                    b.left = Some(x.below(20) as u32);
                }
                let mut whole = true;
                for (i, step) in Plan::new(&ea, &eb, &old).enumerate() {
                    kept_both += u32::from(matches!(step.action, Action::KeepBoth { .. }));
                    let lose_note = x.below(30) == 0;
                    notes_lost |= lose_note;
                    if x.below(40) == 0 && i > 0 {
                        // The owner goes on working during the sync.
                        let seen = edit(a, &mut x, &mut n, &mut latest[0]);
                        touched[1].extend(latest[1].keys().copied());
                        // What came from the other side and was then changed here is not lost.
                        latest[1].retain(|_, v| v.is_none() || *v != seen);
                    }
                    match run(apply(step, a, b, &mut buf, |u| {
                        if !lose_note {
                            save(&mut base, u)
                        }
                    })) {
                        Ok(()) if !lose_note => {}
                        Ok(()) | Err(Failed::Moved) => whole = false,
                        Err(_) => {
                            whole = false;
                            broken += 1;
                            break;
                        }
                    }
                }
                let quiet = Plan::new(&a.entries(), &b.entries(), &base).next().is_none();
                if whole && quiet {
                    break;
                }
            }
            let [a, b] = &sides;
            assert_eq!(a.alive(), b.alive());
            let all: Vec<Vec<u8>> = a.alive().into_values().map(|v| v.1).collect();
            for v in latest.iter().flat_map(|l| l.values()).flatten() {
                assert!(all.contains(v), "an edit is lost");
            }
            // Deleted on one side and not touched on the other: gone. With a
            // note lost, a change that came over and was deleted here at once
            // counts as an edit there, and may come back.
            for (one, other) in [(0, 1), (1, 0)] {
                touched[other].extend(latest[other].keys().copied());
                for id in latest[one].iter().filter(|l| l.1.is_none()).map(|l| l.0) {
                    let excused = latest[other].contains_key(id)
                        || (notes_lost && (touched[other].contains(id) || !known.contains_key(id)));
                    assert!(excused || !a.alive().contains_key(id), "{id} is back");
                }
            }
        }
    }
    assert!(kept_both > 1000 && broken > 1000, "{kept_both} {broken}");
}

#[test]
fn special_cases() {
    let e = |id, change, deleted, digest| Entry { id, change, deleted, digest };
    let b = |id, ours, theirs| Base { id, ours, theirs };
    let plan = |o: &[Entry], t: &[Entry], b: &[Base]| Plan::new(o, t, b).map(|t| t.action).collect::<Vec<_>>();
    // Never synced, the same on both sides.
    assert_eq!(plan(&[e(1, 5, false, 9)], &[e(1, 7, false, 9)], &[]), [Action::Note(b(1, 5, 7))]);
    // An edit beats a deletion, whichever side.
    assert_eq!(plan(&[e(1, 6, false, 9)], &[e(1, 8, true, 0)], &[b(1, 5, 7)]), [Action::Send(1)]);
    assert_eq!(plan(&[e(1, 6, true, 0)], &[e(1, 8, false, 9)], &[b(1, 5, 7)]), [Action::Get(1)]);
    assert_eq!(plan(&[e(1, 6, true, 0)], &[e(1, 7, false, 0)], &[b(1, 5, 7)]), [Action::DeleteTheirs(1)]);
    // A file removed by hand; a mark purged on both sides.
    assert_eq!(plan(&[e(1, 5, false, 0)], &[], &[b(1, 5, 7)]), [Action::DeleteOurs(1)]);
    assert_eq!(plan(&[], &[], &[b(1, 5, 7)]), [Action::Forget(1)]);
    assert_eq!(plan(&[e(1, 5, true, 0)], &[], &[]), []);
    // Everything missing is an accident, not a wish.
    let all: Vec<Entry> = (0..50).map(|i| e(i, 5, false, 0)).collect();
    let base: Vec<Base> = (0..50).map(|i| b(i, 5, 5)).collect();
    assert!(!Plan::new(&all, &all, &base).looks_wiped());
    assert!(Plan::new(&all, &all[..20], &base).looks_wiped() && Plan::new(&[], &all, &base).looks_wiped());
    assert!(Plan::new(&[e(3, 1, false, 0)], &all, &base[3..4]).looks_wiped());
}

/// The real store as one side.
#[test]
fn store_and_files() {
    let mut x = Random(32);
    let (mut arena, mut env) = (small(), TestEnv::new());
    let mut flash = Flash::new(64);
    run(Store::<Flash>::format(&mut flash, &mut Box::new(Work::NEW))).unwrap();
    let (mut store, _) = run(Store::mount(flash, arena.memory(), 1)).unwrap();
    run(store.unlock(&[1; 32], &mut env)).unwrap();
    let mut files = Files { next: 2 << 24, ..Files::default() };
    let (mut base, mut n) = (Vec::new(), 0);
    let (mut list, mut buf) = (vec![Entry { id: 0, change: 0, deleted: false, digest: 0 }; 1000], vec![0; MAX_CONTENT]);
    for round in 0..40 {
        for _ in 0..10 {
            edit(&mut files, &mut x, &mut n, &mut BTreeMap::new());
            let ids: Vec<u32> =
                (0..).map_while(|i| store.nth(i)).filter(|e| e.record && !e.deleted).map(|e| e.id).collect();
            n += 1;
            let text = n.to_string().repeat(1 + x.below(400));
            let class = Class { private: x.below(3) == 0, ..Class::new(Kind::NOTE) };
            match (x.below(4), ids.is_empty()) {
                (0, false) if x.below(2) == 0 => run(store.trash(ids[x.below(ids.len())], &[], &mut env)).unwrap(),
                (0, false) => run(store.delete(ids[x.below(ids.len())], &mut env)).unwrap(),
                (3, _) if store.trash_size().records > 3 => {
                    // Back again, or gone for good.
                    let list = (0..).map_while(|i| store.nth(i)).filter(|e| e.trashed).map(|e| e.id);
                    let ids: Vec<u32> = list.collect();
                    run(store.restore(ids[0], &mut env)).unwrap();
                    run(store.delete(ids[1], &mut env)).unwrap();
                }
                (1, false) => {
                    let id = ids[x.below(ids.len())];
                    let class = if id < FIRST_ID { Class::new(Kind::SYSTEM) } else { class };
                    run(store.put(id, class, text.as_bytes(), &mut env)).unwrap();
                }
                _ => run(store.add(class, text.as_bytes(), &mut env)).map(drop).unwrap(),
            }
        }
        run(store.set_category_name(1 + round % 9, &n.to_string(), &mut env)).unwrap();
        for last in [false, true] {
            let (ours, skipped) = run(entries(&mut store, &base, &mut list)).unwrap();
            assert_eq!(skipped, 0);
            let (theirs, old) = (files.entries(), base.clone());
            assert!(!Plan::new(ours, &theirs, &old).looks_wiped());
            for step in Plan::new(ours, &theirs, &old) {
                assert!(!last, "{step:?}");
                let mut side = StoreSide { store: &mut store, env: &mut env };
                run(apply(step, &mut side, &mut files, &mut buf, |u| save(&mut base, u))).unwrap();
            }
        }
        for (id, (class, v)) in files.alive() {
            let (m, c) = run(store.read(id, &mut buf)).unwrap();
            assert_eq!((Class { kind: m.kind, category: m.category, private: m.private }, c), (class, &v[..]));
        }
        assert_eq!((0..).map_while(|i| store.nth(i)).filter(|e| e.record && !e.deleted).count(), files.alive().len());
        if round % 10 == 9 {
            run(store.purge(store.change())).unwrap();
            while run(store.tidy()).unwrap() {}
        }
    }
}

/// What the other side has deleted can be brought back, and is sent again.
/// What belongs to the vault takes no part.
#[test]
fn deleted_there_is_in_the_trash_here() {
    let (mut arena, mut env, mut buf) = (small(), TestEnv::new(), vec![0; MAX_CONTENT]);
    let mut flash = Flash::new(16);
    run(Store::<Flash>::format(&mut flash, &mut Box::new(Work::NEW))).unwrap();
    let (mut store, _) = run(Store::mount(flash, arena.memory(), 1)).unwrap();
    let mut files = Files { next: 2 << 24, ..Files::default() };
    let mut base = Vec::new();
    let mut list = [Entry { id: 0, change: 0, deleted: false, digest: 0 }; 20];
    let id = run(store.add(Class::new(Kind::NOTE), b"\x01wombat", &mut env)).unwrap();
    let password = run(store.add(Class::new(Kind(5)), b"\x01sealed", &mut env)).unwrap();
    run(store.set_category_name(1, "Work", &mut env)).unwrap();
    let mut sync = |store: &mut Store<Flash>, files: &mut Files, env: &mut TestEnv| {
        let (ours, _) = run(entries(store, &base, &mut list)).unwrap();
        let (theirs, old, mut steps) = (files.entries(), base.clone(), 0);
        for step in Plan::new(ours, &theirs, &old) {
            let mut side = StoreSide { store: &mut *store, env: &mut *env };
            run(apply(step, &mut side, files, &mut buf, |u| save(&mut base, u))).unwrap();
            steps += 1;
        }
        steps
    };
    assert_eq!(sync(&mut store, &mut files, &mut env), 2);
    for id in [id, 1] {
        files.set(id, None);
    }
    assert_eq!((sync(&mut store, &mut files, &mut env), sync(&mut store, &mut files, &mut env)), (2, 0));
    assert!(run(store.read(password, &mut [0; 20])).is_ok());
    assert_eq!((store.trash_size().records, store.trashed(id).is_ok()), (1, true));
    run(store.restore(id, &mut env)).unwrap();
    assert_eq!(sync(&mut store, &mut files, &mut env), 1);
    assert_eq!(files.alive()[&id].1, b"\x01wombat");
    // Thrown away here is deleted there; leaving the trash changes nothing more.
    run(store.trash(id, &[], &mut env)).unwrap();
    sync(&mut store, &mut files, &mut env);
    assert!(files.alive().is_empty());
    run(store.empty_trash(u32::MAX, &mut env)).unwrap();
    sync(&mut store, &mut files, &mut env);
    assert!(files.alive().is_empty() && sync(&mut store, &mut files, &mut env) == 0);
}

/// Whose a program is and what it may do does not come from outside, and a
/// sync neither shows nor deletes one.
#[test]
fn programs_stay_out_of_it() {
    let (mut arena, mut env, mut buf) = (small(), TestEnv::new(), vec![0; MAX_CONTENT]);
    let mut flash = Flash::new(16);
    run(Store::<Flash>::format(&mut flash, &mut Box::new(Work::NEW))).unwrap();
    let (mut store, _) = run(Store::mount(flash, arena.memory(), 1)).unwrap();
    let program = Class::new(Kind::PROGRAM);
    let id = run(store.add(program, b"mine", &mut env)).unwrap();
    let gone = run(store.add(program, b"old", &mut env)).unwrap();
    run(store.delete(gone, &mut env)).unwrap();
    let mut list = [Entry { id: 0, change: 0, deleted: false, digest: 0 }; 4];
    assert!(run(entries(&mut store, &[], &mut list)).unwrap().0.is_empty());

    let change = run(store.meta(id)).unwrap().change;
    let mut side = StoreSide { store: &mut store, env: &mut env };
    assert_eq!(run(side.get(id, &mut buf)), Ok(None));
    assert_eq!(run(side.delete(id, change)), Ok(None));
    // Over this one, as another kind, or as a new one.
    for (id, class) in [(id, program), (id, Class::new(Kind::NOTE)), (2 << 24, program)] {
        for over in [None, Some(change), Some(0)] {
            assert_eq!(run(side.put(id, over, class, b"theirs")), Err(Error::Malformed));
        }
    }
    assert_eq!(run(store.read(id, &mut buf)).unwrap().1, b"mine");
    assert_eq!((0..).map_while(|i| store.nth(i)).filter(|e| !e.deleted).count(), 1);
}
