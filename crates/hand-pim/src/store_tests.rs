//! The store against a plain map, against power cuts, damage and wear.

use crate::record::{Contact, Kind, Note};
use crate::store::*;
use crate::testing::*;
use std::collections::{BTreeMap, BTreeSet};

type S<'m, 'f> = Store<'m, &'f mut Flash>;
const KEY: [u8; 32] = [7; 32];

/// What must be in the store.
#[derive(Clone, Default, PartialEq, Debug)]
struct Model {
    live: BTreeMap<u32, (Class, Vec<u8>)>,
    dead: BTreeSet<u32>,
    /// Highest id and change counter ever confirmed: neither may be given out again.
    top_id: u32,
    change: u32,
}

#[derive(Clone, Debug)]
enum Op {
    Add(Class, Vec<u8>),
    Put(usize, Class, Vec<u8>),
    /// Position, bytes taken out, bytes put in.
    Edit(usize, usize, usize, Vec<u8>),
    Delete(usize),
    Category(usize, u8),
    Linked(Vec<u8>, usize, Vec<u8>),
    /// So many from this position on.
    DeleteAll(usize, usize),
    Tidy,
    Purge,
}

fn content(x: &mut Random) -> Vec<u8> {
    let n = match x.below(12) {
        0 => 0,
        1..=7 => x.below(200),
        8 | 9 => x.below(1300),
        _ => x.below(9000),
    };
    let mut v: Vec<u8> = (0..n).map(|_| b"abcdefgh ijk\n"[x.below(13)]).collect();
    if n > 0 {
        v[0] = 1;
    }
    v
}

fn op(x: &mut Random) -> Op {
    let class = |x: &mut Random| Class {
        kind: Kind(1 + x.below(5) as u8),
        category: x.below(4) as u8,
        private: x.below(4) == 0,
    };
    let any = x.below(10_000);
    match x.below(28) {
        0..=8 => Op::Add(class(x), content(x)),
        9..=12 => Op::Put(any, class(x), content(x)),
        13..=17 => {
            let n = x.below(30);
            Op::Edit(any, x.below(9000), x.below(20) * x.below(20), content(x).into_iter().take(n).collect())
        }
        18..=21 => Op::Delete(any),
        22 => Op::Category(any, x.below(4) as u8),
        23 => Op::Linked(content(x), any, content(x)),
        24 | 25 => Op::Tidy,
        26 => Op::DeleteAll(any, 2 + x.below(4)),
        _ => Op::Purge,
    }
}

fn several(m: &Model, i: usize, n: usize) -> Vec<u32> {
    m.live.keys().copied().cycle().skip(i % m.live.len().max(1)).take(n.min(m.live.len())).collect()
}

/// Do it to both. An error leaves the model as it was.
fn apply(s: &mut S, m: &mut Model, op: &Op, env: &mut TestEnv) -> Result<(), Error> {
    let pick = |m: &Model, i: usize| m.live.keys().nth(i % m.live.len().max(1)).copied();
    let class = |m: &Model, id: u32| m.live[&id].0;
    let mut next = m.clone();
    match op {
        Op::Add(c, v) => {
            let id = run(s.add(*c, v, env))?;
            assert!(id > m.top_id, "id given out twice");
            next.live.insert(id, (*c, v.clone()));
        }
        Op::Put(i, c, v) => {
            let Some(id) = pick(m, *i) else { return Ok(()) };
            run(s.put(id, *c, v, env))?;
            next.live.insert(id, (*c, v.clone()));
        }
        Op::Edit(i, at, out, put) => {
            let Some(id) = pick(m, *i) else { return Ok(()) };
            let (c, mut v) = m.live[&id].clone();
            let at = (*at).min(v.len());
            v.splice(at..(at + out).min(v.len()), put.iter().copied());
            run(s.put(id, c, &v, env))?;
            next.live.insert(id, (c, v));
        }
        Op::Delete(i) => {
            let Some(id) = pick(m, *i) else { return Ok(()) };
            run(s.delete(id, env))?;
            next.live.remove(&id);
            next.dead.insert(id);
        }
        Op::Category(i, c) => {
            let Some(id) = pick(m, *i) else { return Ok(()) };
            run(s.set_category(id, *c, env))?;
            next.live.get_mut(&id).unwrap().0.category = *c;
        }
        Op::Linked(v, i, w) => {
            let Some(id) = pick(m, *i) else { return Ok(()) };
            let mut w = w.clone();
            // Always a real change, as in the calendar.
            w.extend(s.change().to_le_bytes());
            let c = Class { category: 0, ..class(m, id) };
            let new = run(s.add_linked(c, v, id, &w, env))?;
            next.live.insert(new, (c, v.clone()));
            next.live.get_mut(&id).unwrap().1 = w;
        }
        Op::DeleteAll(i, n) => {
            let ids = several(m, *i, *n);
            run(s.delete_all(&ids, env))?;
            next.live.retain(|id, _| !ids.contains(id));
            next.dead.extend(ids);
        }
        Op::Tidy => {
            run(s.tidy())?;
        }
        Op::Purge => {
            run(s.purge(s.change()))?;
            next.dead.clear();
        }
    }
    next.top_id = next.live.keys().chain(&next.dead).copied().max().unwrap_or(0).max(m.top_id);
    next.change = s.change();
    *m = next;
    Ok(())
}

type Contents = (BTreeMap<u32, (Class, Vec<u8>)>, BTreeSet<u32>);

fn contents(s: &mut S) -> Contents {
    let (mut live, mut dead) = (BTreeMap::new(), BTreeSet::new());
    let mut b = vec![0; MAX_CONTENT];
    for e in (0..).map_while(|n| s.nth(n)).filter(|e| e.record).collect::<Vec<_>>() {
        if e.deleted {
            dead.insert(e.id);
        } else {
            let (m, v) = run(s.read(e.id, &mut b)).unwrap();
            assert_eq!(m.id, e.id);
            live.insert(e.id, (Class { kind: m.kind, category: m.category, private: m.private }, v.to_vec()));
        }
    }
    (live, dead)
}

fn check(s: &mut S, m: &Model) {
    let (live, dead) = contents(s);
    assert!(live == m.live, "{:?} instead of {:?}", live.keys(), m.live.keys());
    // Purged marks may linger, others must be there.
    assert!(m.dead.is_subset(&dead));
    assert!(s.change() >= m.change);
}

fn open<'m, 'f>(flash: &'f mut Flash, arena: &'m mut Small, env: &mut TestEnv) -> (S<'m, 'f>, Report) {
    let (mut s, r) = run(Store::mount(flash, arena.memory(), 1)).unwrap();
    run(s.unlock(&KEY, env)).unwrap();
    (s, r)
}

fn formatted(sectors: usize) -> Flash {
    let mut f = Flash::new(sectors);
    let mut work = Box::new(Work::NEW);
    assert_eq!(run(Store::mount(&mut f, small().memory(), 1)).err(), Some(Error::NotFormatted));
    run(Store::<&mut Flash>::format(&mut &mut f, &mut work)).unwrap();
    f
}

#[test]
fn like_a_map() {
    let (mut flash, mut arena, mut env) = (formatted(40), small(), TestEnv::new());
    let (mut x, mut m) = (Random(1), Model::default());
    let mut full = 0;
    for _ in 0..60 {
        let (mut s, r) = open(&mut flash, &mut arena, &mut env);
        assert_eq!((r.lost_parts, r.damaged_sectors), (0, 0));
        check(&mut s, &m);
        for _ in 0..200 {
            let mut o = op(&mut x);
            if s.usage().live * 10 > s.usage().limit * 9 && x.below(3) > 0 {
                o = Op::Delete(x.below(1000));
            }
            let r = apply(&mut s, &mut m, &o, &mut env);
            let (live, _) = contents(&mut s);
            if live != m.live {
                let ids: Vec<_> = live
                    .keys()
                    .filter(|k| !m.live.contains_key(k))
                    .chain(m.live.keys().filter(|k| !live.contains_key(k)))
                    .collect();
                panic!("{r:?} {ids:?} {} after {o:?}", s.usage().lost);
            }
            match r {
                Ok(()) => {}
                Err(Error::Full(_)) => full += 1,
                Err(e) => panic!("{e:?} at {o:?}"),
            }
        }
        check(&mut s, &m);
        assert_eq!((s.usage().lost, s.usage().bad_writes), (0, 0));
    }
    assert!(full > 2, "never full, {full}");
}

/// Cut the power at every single step of a long run of edits, in every way
/// the model knows, then again soon after the restart.
#[test]
fn power_cut_at_every_step() {
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let (mut x, mut m) = (Random(2), Model::default());
    let (mut cuts, mut kinds) = (0, [0; 2]);
    for round in 0..75 {
        // Small enough that collecting goes on all the time.
        let mut ops: Vec<Op> = (0..8)
            .map(|_| if m.live.len() > 25 && x.below(2) == 0 { Op::Delete(x.below(99)) } else { op(&mut x) })
            .collect();
        if round % 5 == 0 {
            // Deletion marks on their way out.
            ops = [Op::Delete(3), Op::Delete(5), Op::Purge].into_iter().chain((0..25).map(|_| Op::Tidy)).collect();
        }
        let (before, model) = (flash.clone(), m.clone());
        let start = flash.steps;
        {
            let (mut s, _) = open(&mut flash, &mut arena, &mut env);
            for o in &ops {
                match apply(&mut s, &mut m, o, &mut env) {
                    Ok(()) | Err(Error::Full(_)) => {}
                    Err(e) => panic!("{e:?}"),
                }
            }
        }
        for step in start + 1..=flash.steps {
            for tear in TEARS {
                cuts += 1;
                let (mut f, mut m) = (before.clone(), model.clone());
                f.cut = Some((step, tear));
                let mut env = TestEnv::new();
                env.0 += round;
                let mut going = None;
                if let Ok((mut s, _)) = run(Store::mount(&mut f, arena.memory(), 1))
                    && run(s.unlock(&KEY, &mut env)).is_ok()
                {
                    for o in &ops {
                        match apply(&mut s, &mut m, o, &mut env) {
                            Ok(()) | Err(Error::Full(_)) => {}
                            Err(_) => {
                                going = Some(o.clone());
                                break;
                            }
                        }
                    }
                }
                f.power_on();
                let (mut s, r) = open(&mut f, &mut arena, &mut env);
                assert_eq!(r.lost_parts, 0);
                // The edit in progress happened as a whole or not at all.
                let (live, _) = contents(&mut s);
                if live != m.live {
                    let o = going.unwrap_or_else(|| panic!("changed without an edit, step {step} {tear:?}"));
                    m.live = finished(&m, &o, &live).unwrap_or_else(|| panic!("half of {o:?}, step {step} {tear:?}"));
                    m.top_id = m.top_id.max(*m.live.keys().max().unwrap_or(&0));
                    m.dead.clear();
                    kinds[1] += 1;
                } else {
                    kinds[0] += 1;
                }
                check(&mut s, &m);
                // Life goes on, with another cut.
                f.cut = Some((f.steps + 1 + x.below(12) as u64, TEARS[x.below(4)]));
                let mut stopped = false;
                if let Ok((mut s, _)) = run(Store::mount(&mut f, arena.memory(), 1))
                    && run(s.unlock(&KEY, &mut env)).is_ok()
                {
                    for _ in 0..4 {
                        let v = vec![1, b'z', b'y'];
                        let o = Op::Add(Class::new(Kind::NOTE), v);
                        if apply(&mut s, &mut m, &o, &mut env).is_err_and(|e| !matches!(e, Error::Full(_))) {
                            stopped = true;
                            break;
                        }
                    }
                }
                f.power_on();
                let (mut s, _) = open(&mut f, &mut arena, &mut env);
                let (mut live, _) = contents(&mut s);
                if stopped {
                    live.retain(|id, v| m.live.contains_key(id) || v.1 != [1, b'z', b'y']);
                }
                assert!(live == m.live);
            }
        }
    }
    println!("{cuts} cuts, {kinds:?} without and with the edit in progress");
    assert!(cuts > 10_000 && kinds[1] > 500, "{cuts} {kinds:?}");
}

/// The state after `op`, if that is what `live` is.
fn finished(m: &Model, op: &Op, live: &BTreeMap<u32, (Class, Vec<u8>)>) -> Option<BTreeMap<u32, (Class, Vec<u8>)>> {
    let pick = |i: usize| m.live.keys().nth(i % m.live.len().max(1)).copied();
    let mut want = m.live.clone();
    let new = live.keys().copied().filter(|k| !m.live.contains_key(k)).collect::<Vec<_>>();
    assert!(new.len() <= 1 && new.iter().all(|id| *id > m.top_id));
    match op {
        Op::Add(c, v) => {
            want.insert(*new.first()?, (*c, v.clone()));
        }
        Op::Put(i, c, v) => {
            want.insert(pick(*i)?, (*c, v.clone()));
        }
        Op::Edit(i, at, out, put) => {
            let v = &mut want.get_mut(&pick(*i)?)?.1;
            let at = (*at).min(v.len());
            v.splice(at..(at + out).min(v.len()), put.iter().copied());
        }
        Op::Delete(i) => {
            want.remove(&pick(*i)?);
        }
        Op::Category(i, c) => want.get_mut(&pick(*i)?)?.0.category = *c,
        Op::Linked(v, i, w) => {
            let id = pick(*i)?;
            let e = want.get_mut(&id)?;
            let c = Class { category: 0, ..e.0 };
            // The four bytes at the end are the change counter of the moment.
            e.1 = live.get(&id)?.1.clone();
            if !e.1.starts_with(w) || e.1.len() != w.len() + 4 {
                return None;
            }
            want.insert(*new.first()?, (c, v.clone()));
        }
        Op::DeleteAll(i, n) => several(m, *i, *n).iter().for_each(|id| drop(want.remove(id))),
        Op::Tidy | Op::Purge => return None,
    }
    (want == *live).then_some(want)
}

/// Whatever happens to the bytes: no panic, no invented contents.
#[test]
fn random_damage() {
    let (mut flash, mut arena, mut env) = (formatted(20), small(), TestEnv::new());
    let (mut x, mut m) = (Random(3), Model::default());
    let mut ever: BTreeMap<u32, Vec<Vec<u8>>> = BTreeMap::new();
    {
        let (mut s, _) = open(&mut flash, &mut arena, &mut env);
        for _ in 0..400 {
            let _ = apply(&mut s, &mut m, &op(&mut x), &mut env);
            for (id, (_, v)) in &m.live {
                let e = ever.entry(*id).or_default();
                if e.last() != Some(v) {
                    e.push(v.clone());
                }
            }
        }
    }
    let mut b = vec![0; MAX_CONTENT];
    let (mut kept, mut gone) = (0, 0);
    for round in 0..1500 {
        let mut f = flash.clone();
        f.damaged = true;
        for _ in 0..=x.below(6) {
            let size = 1 << x.below(10);
            let (at, n) = (x.below(f.data.len()), 1 + x.below(size));
            let fill = x.below(3);
            for b in f.data.iter_mut().skip(at).take(n) {
                *b = [0, 0xff, x.next() as u8][fill];
            }
        }
        let Ok((mut s, _)) = run(Store::mount(&mut f, arena.memory(), 1)) else { continue };
        if run(s.unlock(&KEY, &mut env)).is_err() {
            continue;
        }
        for e in (0..).map_while(|n| s.nth(n)).filter(|e| e.record && !e.deleted).collect::<Vec<_>>() {
            match run(s.read(e.id, &mut b)) {
                Ok((_, v)) => {
                    assert!(ever[&e.id].iter().any(|w| w == v), "round {round}: contents nobody wrote");
                    kept += usize::from(m.live.get(&e.id).is_some_and(|w| w.1 == v));
                }
                Err(Error::Damaged) => gone += 1,
                Err(e) => panic!("{e:?}"),
            }
        }
        // It must still be possible to write.
        let id = run(s.add(Class::new(Kind::NOTE), b"\x01abc", &mut env)).unwrap();
        assert_eq!(run(s.read(id, &mut b)).unwrap().1, b"\x01abc");
        for _ in 0..20 {
            run(s.tidy()).unwrap();
        }
    }
    println!("{kept} records kept, {gone} lost with notice, {} each time", m.live.len());
    assert!(kept > 1000 * m.live.len());
}

#[test]
fn full_store() {
    let (mut flash, mut arena, mut env) = (formatted(40), small(), TestEnv::new());
    let (mut s, _) = open(&mut flash, &mut arena, &mut env);
    let mut x = Random(4);
    let class = Class::new(Kind::EVENT);
    let mut ids = Vec::new();
    loop {
        match run(s.add(class, &vec![b'x'; 60 + x.below(400)], &mut env)) {
            Ok(id) => ids.push(id),
            Err(Error::Full(_)) => break,
            Err(e) => panic!("{e:?}"),
        }
    }
    let u = s.usage();
    assert!(u.live + 600 > u.limit, "{u:?}");
    // The refusal says how much is missing: once that is gone, it fits.
    let big = vec![b'y'; 5000];
    let Err(Error::Full(missing)) = run(s.add(class, &big, &mut env)) else { panic!() };
    assert_eq!(s.fits(Room::of(class, &big)), Err(Error::Full(missing)));
    assert_eq!(s.usage().live, u.live);
    let mut freed = 0;
    while freed < missing.bytes {
        assert!(run(s.add(class, &big, &mut env)).is_err());
        let before = s.room().bytes;
        run(s.delete(ids.pop().unwrap(), &mut env)).unwrap();
        freed += s.room().bytes - before;
    }
    let left = s.room().bytes;
    let id = run(s.add(class, &big, &mut env)).unwrap();
    assert_eq!(left - s.room().bytes, Room::of(class, &big).bytes);
    run(s.delete(id, &mut env)).unwrap();
    while let Ok(id) = run(s.add(class, &[b'x'; 40], &mut env)) {
        ids.push(id);
    }
    // At the limit, with garbage spread out evenly: the most work for one edit.
    let mut worst = 0;
    for i in 0..4000 {
        let id = ids[x.below(ids.len())];
        let before = s.usage().collected;
        let len = run(s.pieces_len(id));
        run(s.put(id, class, &vec![b'a' + (i % 26) as u8; len], &mut env)).unwrap();
        worst = worst.max(s.usage().collected - before);
    }
    println!("worst: {worst} collecting steps in one edit at {} of {}", u.live, u.limit);
    assert!(worst <= 3, "{worst}");
    // With tidying in between there is none.
    while run(s.tidy()).unwrap() {}
    let before = s.usage().collected;
    run(s.put(ids[0], class, b"short", &mut env)).unwrap();
    assert_eq!(s.usage().collected, before);
    // Deleting works to the last record, and gives the space back.
    for id in &ids {
        run(s.delete(*id, &mut env)).unwrap();
    }
    run(s.add(class, &[b'n'; 30_000], &mut env)).unwrap();
    assert_eq!(s.count_of(Kind::EVENT), 1);
}

impl S<'_, '_> {
    async fn pieces_len(&mut self, id: u32) -> usize {
        let mut n = 0;
        self.pieces(id, |b| n += b.len()).await.unwrap();
        n
    }
}

#[test]
fn deletion_marks_go_and_nothing_comes_back() {
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let mut x = Random(5);
    let mut m = Model::default();
    for _ in 0..30 {
        let (mut s, _) = open(&mut flash, &mut arena, &mut env);
        for _ in 0..60 {
            let o = if m.live.len() > 40 { Op::Delete(x.below(99)) } else { op(&mut x) };
            let _ = apply(&mut s, &mut m, &o, &mut env);
        }
        let marks = s.change();
        run(s.purge(marks)).unwrap();
        m.dead.clear();
        let mut steps = 0;
        while run(s.tidy()).unwrap() {
            steps += 1;
            assert!(steps < 200, "tidying does not end");
        }
        check(&mut s, &m);
        let left = (0..).map_while(|n| s.nth(n)).filter(|e| e.deleted && e.record).count();
        // Only those in the sector still being written.
        assert!(left <= 40, "{left} marks left");
        assert!(run(s.meta(1)).is_err());
    }
}

/// A record and its deletion mark in one sector, and that sector's erase cut
/// so that the record survives and the mark does not.
#[test]
fn a_cut_erase_revives_nothing() {
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let gone = {
        let (mut s, _) = open(&mut flash, &mut arena, &mut env);
        let ids: Vec<u32> = (0..6).map(|_| run(s.add(Class::new(Kind::TASK), &[1; 90], &mut env)).unwrap()).collect();
        ids.iter().for_each(|id| run(s.delete(*id, &mut env)).unwrap());
        for _ in 0..8 {
            run(s.add(Class::new(Kind::NOTE), &[2; 900], &mut env)).unwrap();
        }
        run(s.purge(s.change())).unwrap();
        ids
    };
    let mut cut_erases = 0;
    for seed in 1..3000 {
        let mut f = flash.clone();
        f.random = Random(seed);
        f.cut = Some((f.steps + 20 + seed % 80, Tear::Scattered));
        for _ in 0..2 {
            if let Ok((mut s, _)) = run(Store::mount(&mut f, arena.memory(), 1)) {
                for _ in 0..60 {
                    if run(s.tidy()).is_err() {
                        cut_erases += 1;
                        break;
                    }
                }
            }
            f.power_on();
        }
        let (s, _) = open(&mut f, &mut arena, &mut env);
        assert!(
            !(0..).map_while(|n| s.nth(n)).any(|e| gone.contains(&e.id) && !e.deleted),
            "back from the dead, {seed}"
        );
        assert_eq!(s.count_of(Kind::NOTE), 8);
    }
    assert!(cut_erases > 1000);
}

/// A note may contain anything, also the image of a frame.
#[test]
fn a_frame_inside_a_note_is_only_text() {
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let class = Class::new(Kind::TASK);
    let id;
    {
        let (mut s, _) = open(&mut flash, &mut arena, &mut env);
        id = run(s.add(class, b"\x01old old old", &mut env)).unwrap();
    }
    let find = |f: &Flash, what: &[u8]| f.data.windows(what.len()).position(|w| w == what).unwrap();
    let at = find(&flash, b"\x01old old old") - FRAME_HEAD;
    let image = flash.data[at..at + FRAME_HEAD + 13].to_vec();
    let mut note = b"\x01HERE...".to_vec();
    note.extend(&image);
    {
        let (mut s, _) = open(&mut flash, &mut arena, &mut env);
        run(s.put(id, class, b"\x01new", &mut env)).unwrap();
        run(s.add(Class::new(Kind::NOTE), &note, &mut env)).unwrap();
    }
    // Break the note's own frame, so that the search goes through its text.
    let at = find(&flash, b"\x01HERE");
    flash.data[at] = 0;
    let (mut s, r) = open(&mut flash, &mut arena, &mut env);
    assert_eq!(r.damaged_sectors, 1);
    assert_eq!(run(s.read(id, &mut [0; 99])).unwrap().1, b"\x01new");
}

#[test]
fn wear_is_shared() {
    let (mut flash, mut arena, mut env) = (formatted(64), small(), TestEnv::new());
    {
        let (mut s, _) = open(&mut flash, &mut arena, &mut env);
        // Two thirds never change, one note is written all day.
        for _ in 0..600 {
            run(s.add(Class::new(Kind::CONTACT), &[1; 250], &mut env)).unwrap();
        }
        let id = run(s.add(Class::new(Kind::NOTE), &[1; 900], &mut env)).unwrap();
        for i in 0..60_000u32 {
            run(s.put(id, Class::new(Kind::NOTE), &[i as u8; 900], &mut env)).unwrap();
            if i % 4 == 0 {
                run(s.tidy()).unwrap();
            }
        }
    }
    let (low, high) = (flash.erases.iter().min().unwrap(), flash.erases.iter().max().unwrap());
    let sum: u32 = flash.erases.iter().sum();
    let ideal = 60_000 * 920 / 4076;
    println!("erases: {low} to {high}, {sum} in all, {ideal} for the data alone");
    assert!(high - low <= high / 4 && sum < ideal * 2, "{low} {high} {sum}");
}

/// Writing in a long note must not write the whole note each second.
#[test]
fn typing_in_a_long_note() {
    for private in [false, true] {
        let (mut flash, mut arena, mut env) = (formatted(64), small(), TestEnv::new());
        let mut b = vec![0; MAX_CONTENT];
        let class = Class { private, ..Class::new(Kind::NOTE) };
        let mut note: String = "All work and no play. ".repeat(1450);
        let mut x = Random(6);
        let (mut s, _) = open(&mut flash, &mut arena, &mut env);
        let id = run(s.add(class, Note { text: &note, uid: "" }.encode(&mut b).unwrap(), &mut env)).unwrap();
        let live = s.usage().live;
        drop(s);
        let before = flash.writes;
        let (mut s, _) = open(&mut flash, &mut arena, &mut env);
        for i in 0..3000 {
            // A few letters each second, at one place for a while, then elsewhere.
            let at = if i % 100 < 90 { note.len() / 2 } else { x.below(note.len()) };
            if i % 10 < 8 {
                note.insert_str(at, "abcd")
            } else {
                note.replace_range(at..(at + 32).min(note.len()), "")
            }
            let content = Note { text: &note, uid: "" }.encode(&mut b).unwrap().to_vec();
            run(s.put(id, class, &content, &mut env)).unwrap();
            let mut c = vec![0; MAX_CONTENT];
            assert_eq!(run(s.read(id, &mut c)).unwrap().1, content);
        }
        assert!(s.usage().live < live * 3 / 2);
        let pages = (flash.writes - before) as f32 / 3000.0;
        println!("private {private}: {pages} pages a second instead of {}", note.len() / 256);
        assert!(pages < 14.0);
    }
}

#[test]
fn a_bad_write_is_repeated_elsewhere() {
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let mut m = Model::default();
    let mut x = Random(8);
    for i in 0..300 {
        flash.bad_write = Some(i % 9);
        let (mut s, _) = open(&mut flash, &mut arena, &mut env);
        for _ in 0..3 {
            let o = if m.live.len() > 20 { Op::Delete(x.below(20)) } else { op(&mut x) };
            match apply(&mut s, &mut m, &o, &mut env) {
                Ok(()) | Err(Error::Full(_)) => {}
                Err(e) => panic!("{e:?}"),
            }
        }
        check(&mut s, &m);
    }
}

#[test]
fn private_records() {
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let mut b = vec![0; MAX_CONTENT];
    let secret = Class { private: true, ..Class::new(Kind::CONTACT) };
    let long = "Long secret. ".repeat(200);
    let c = Contact { family: "Hidden", notes: &long, ..Contact::default() };
    let content = c.encode(&mut b).unwrap().to_vec();
    let id;
    {
        let (mut s, _) = run(Store::mount(&mut flash, arena.memory(), 1)).unwrap();
        assert_eq!(run(s.add(secret, &content, &mut env)), Err(Error::Locked));
        run(s.unlock(&KEY, &mut env)).unwrap();
        id = run(s.add(secret, &content, &mut env)).unwrap();
        s.lock();
        assert_eq!(run(s.read(id, &mut b)).err(), Some(Error::Locked));
        assert_eq!(run(s.unlock(&[8; 32], &mut env)), Err(Error::WrongKey));
        assert!(s.is_locked());
        // Moving it needs no key.
        run(s.set_category(id, 3, &mut env)).unwrap();
        assert_eq!(run(s.meta(id)).unwrap().category, 3);
        run(s.unlock(&KEY, &mut env)).unwrap();
        assert_eq!(run(s.read(id, &mut b)).unwrap().1, content);
        s.lock();
    }
    let seen = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).any(|w| w == needle);
    assert!(!seen(&flash.data, b"secret") && !seen(&flash.data, b"Hidden"));
    let m = arena.memory();
    assert!(!seen(m.names, b"hidden"), "the name is still in memory");
    // A part of an older version in place of the present one is noticed.
    let (mut s, _) = run(Store::mount(&mut flash, m, 1)).unwrap();
    run(s.unlock(&KEY, &mut env)).unwrap();
    assert_eq!(run(s.read(id, &mut b)).unwrap().0.category, 3);
    run(s.delete(id, &mut env)).unwrap();
    assert_eq!(run(s.read(id, &mut b)).err(), Some(Error::NotFound));
}

#[test]
fn categories() {
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let mut b = [0; BODY];
    let (mut s, _) = open(&mut flash, &mut arena, &mut env);
    run(s.set_category_name(3, "Friends", &mut env)).unwrap();
    assert_eq!(run(s.category_name(3, &mut b)), Ok("Friends"));
    run(s.set_category_name(3, "", &mut env)).unwrap();
    assert_eq!(run(s.category_name(3, &mut b)), Err(Error::NotFound));
    assert_eq!(run(s.add(Class::new(Kind::NOTE), &[0; MAX_CONTENT + 1], &mut env)), Err(Error::TooLong));
}

/// An erase that was cut can leave a sector that says it is free with old
/// bytes behind its header.
#[test]
fn a_free_sector_is_not_trusted() {
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    while run(open(&mut flash, &mut arena, &mut env).0.tidy()).unwrap() {}
    // The model stops the test if a bit would have to go from 0 to 1.
    for s in 2..16 {
        flash.data[s * SECTOR + 3000] = 0;
    }
    let (mut s, _) = open(&mut flash, &mut arena, &mut env);
    for i in 0..200u32 {
        let id = run(s.add(Class::new(Kind::NOTE), &[i as u8; 300], &mut env)).unwrap();
        run(s.delete(id, &mut env)).unwrap();
    }
    assert_eq!(s.usage().bad_writes, 0);
}

/// Too few places in the index are refused in the same way, for each kind
/// of place, and never half way through a long record.
#[test]
fn a_full_index_is_refused() {
    type Tiny = Arena<40, 64, 64, 600>;
    let (mut flash, mut arena, mut env) = (formatted(64), Box::new(Tiny::new()), TestEnv::new());
    let (mut s, _) = run(Store::mount(&mut flash, arena.memory(), 1)).unwrap();
    let note = Class::new(Kind::NOTE);
    let mut n = 0;
    while run(s.add(note, b"\x01", &mut env)).is_ok() {
        n += 1;
        if s.room().records == 4 {
            let long = vec![1; 6000];
            assert_eq!(run(s.add(note, &long, &mut env)), Err(Error::Full(Room { records: 5, ..Room::default() })));
            assert_eq!((s.room().records, s.count_of(Kind::NOTE)), (4, n));
        }
    }
    assert_eq!((n, s.room().records), (37, 0));
    // The places kept back are enough to delete, to change two at once, and to purge.
    let id = s.nth(0).unwrap().id;
    let r = run(s.add_linked(note, b"\x01a", id, b"\x01b", &mut env));
    assert_eq!(r, Err(Error::Full(Room { records: 1, ..Room::default() })));
    let ids: Vec<u32> = (0..8).map(|i| s.nth(i).unwrap().id).collect();
    run(s.delete_all(&ids, &mut env)).unwrap();
    run(s.purge(s.change())).unwrap();
    // Marks go once they lie in the oldest sector.
    for i in 0..300 {
        run(s.put(id + 20, note, &[i as u8; 300], &mut env)).unwrap();
        while run(s.tidy()).unwrap() {}
    }
    assert_eq!(s.room().records, 7);
    // Names of contacts have room of their own.
    let mut b = [0; 200];
    let c = Contact {
        family: "Aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ..Contact::default()
    };
    let class = Class::new(Kind::CONTACT);
    let missing = loop {
        match run(s.add(class, c.encode(&mut b).unwrap(), &mut env)) {
            Ok(_) => {}
            Err(Error::Full(r)) => break r,
            Err(e) => panic!("{e:?}"),
        }
    };
    assert_eq!((missing.bytes, missing.records), (0, 0));
    assert_eq!(missing.names, Room::of(class, c.encode(&mut b).unwrap()).names - s.room().names);
}

/// A sector whose erase fails still has a good header. If deletion marks
/// went meanwhile, the next start would find the deleted record in it.
#[test]
fn a_failed_erase_keeps_deletion_marks() {
    let class = Class::new(Kind::NOTE);
    let mut tried = 0;
    for bad in 0..14 {
        let (mut flash, mut arena, mut env) = (formatted(14), small(), TestEnv::new());
        let ids: Vec<u32>;
        {
            let (mut s, _) = open(&mut flash, &mut arena, &mut env);
            ids = (0..60).map(|i| run(s.add(class, &[1, i, 0, 0], &mut env)).unwrap()).collect();
            // The marks lie in a later sector than the records.
            for _ in 0..8 {
                run(s.add(class, &[3; 900], &mut env)).unwrap();
            }
            // From here on this sector cannot be erased.
            s.flash_mut().stuck = Some(bad);
            for id in &ids {
                run(s.delete(*id, &mut env)).unwrap();
            }
            run(s.purge(s.change())).unwrap();
            // Work without a pause: nothing but collecting for room.
            let id = loop {
                if let Ok(id) = run(s.add(class, &[2; 900], &mut env)) {
                    break id;
                }
            };
            for i in 0..400 {
                let _ = run(s.put(id, class, &[i as u8; 900], &mut env));
            }
            tried += u32::from(s.flash().stuck_erases > 0);
        }
        flash.stuck = None;
        let (s, _) = open(&mut flash, &mut arena, &mut env);
        assert!(ids.iter().all(|id| s.slot(*id).is_err()), "deleted records are back, sector {bad}");
    }
    assert!(tried > 5, "{tried}");
}

/// Earlier versions of a contact, deleted ones and records whose slot moved
/// count as well, not only what the index still shows.
#[test]
fn locking_leaves_no_names() {
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let (mut s, _) = run(Store::mount(&mut flash, arena.memory(), 1)).unwrap();
    run(s.unlock(&KEY, &mut env)).unwrap();
    let private = Class { private: true, ..Class::new(Kind::CONTACT) };
    let contact = |given: &str| Contact { given, ..Contact::default() }.encode(&mut [0; 200]).unwrap().to_vec();
    let open = run(s.add(Class::new(Kind::CONTACT), &contact("wombat"), &mut env)).unwrap();
    let edited = run(s.add(private, &contact("quokka"), &mut env)).unwrap();
    let deleted = run(s.add(private, &contact("numbat"), &mut env)).unwrap();
    let kept = run(s.add(private, &contact("bilby"), &mut env)).unwrap();
    run(s.put(edited, private, &contact("potoroo"), &mut env)).unwrap();
    run(s.delete(deleted, &mut env)).unwrap();
    s.lock();
    // Names of others are still there, and those that are back after unlocking.
    let find = |s: &S, id| s.index.name(s.index.head(id).unwrap()).to_vec();
    assert_eq!([find(&s, open), find(&s, edited), find(&s, kept)], [&b"wombat"[..], b"", b""]);
    run(s.unlock(&KEY, &mut env)).unwrap();
    assert_eq!([find(&s, open), find(&s, edited), find(&s, kept)], [&b"wombat"[..], b"potoroo", b"bilby"]);
    s.lock();
    drop(s);
    let names = arena.memory().names;
    for word in ["quokka", "potoroo", "numbat", "bilby"] {
        assert!(!names.windows(word.len()).any(|w| w == word.as_bytes()), "{word} is still in memory");
    }
    let used = names.iter().rposition(|b| *b != 0).unwrap() + 1;
    assert!(names[..used].ends_with(b"wombat"));
    assert_eq!(used, 6 + 6, "only the one that is not private, and its front");
}
