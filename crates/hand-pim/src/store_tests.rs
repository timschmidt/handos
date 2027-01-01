//! The store against a plain map, against power cuts, damage and wear.

use crate::record::{Contact, Kind, Note};
use crate::store::*;
use crate::testing::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

type S<'m, 'f> = Store<'m, &'f mut Flash>;
const KEY: [u8; 32] = [7; 32];

type Records = BTreeMap<u32, (Class, Vec<u8>)>;

/// What must be in the store.
#[derive(Clone, Default, PartialEq, Debug)]
struct Model {
    live: Records,
    trash: Records,
    /// Since when, and along with which.
    since: BTreeMap<u32, (u32, u32)>,
    dead: BTreeSet<u32>,
    /// Highest id and change counter ever confirmed: neither may be given out again.
    top_id: u32,
    change: u32,
    /// The records that a piece of text was ever to be written for, see
    /// [`marks`]. One list for all copies of the model.
    texts: Rc<RefCell<HashMap<u64, Vec<u32>>>>,
}

#[derive(Clone, Debug)]
enum Op {
    Add(Class, Vec<u8>),
    Put(usize, Class, Vec<u8>),
    /// Position, bytes taken out, bytes put in.
    Edit(usize, usize, usize, Vec<u8>),
    /// Make private, or open.
    Turn(usize),
    Delete(usize),
    Category(usize, u8),
    Linked(Vec<u8>, usize, Vec<u8>),
    /// So many from this position on.
    DeleteAll(usize, usize),
    /// The first with the others.
    Trash(usize, usize),
    Restore(usize),
    /// Write to one in the trash.
    Revive(usize, Class, Vec<u8>),
    DeleteTrashed(usize),
    /// All, or older than the one at this position.
    Empty(Option<usize>),
    Tidy,
    Wipe,
    Purge,
}

/// Text in which any piece can be told from all others: `<abcdefg>`.
fn content(x: &mut Random) -> Vec<u8> {
    let n = match x.below(12) {
        0 => 0,
        1..=7 => x.below(200),
        8 | 9 => x.below(1300),
        _ => x.below(9000),
    };
    let mut v = vec![1];
    while v.len() < n {
        v.push(b'<');
        v.extend((0..7).map(|_| b'a' + x.below(26) as u8));
        v.push(b'>');
    }
    v.truncate(n);
    v
}

/// The pieces of such text that are in there somewhere.
fn marks(b: &[u8]) -> impl Iterator<Item = u64> {
    let mark = |w: &[u8]| {
        let m = u64::from_be_bytes([0, w[1], w[2], w[3], w[4], w[5], w[6], w[7]]);
        (w[0] == b'<' && w[8] == b'>' && w[1..8].iter().all(u8::is_ascii_lowercase)).then_some(m)
    };
    b.windows(9).filter_map(mark)
}

fn op(x: &mut Random) -> Op {
    let class = |x: &mut Random| Class {
        kind: Kind(1 + x.below(5) as u8),
        category: x.below(4) as u8,
        private: x.below(4) == 0,
    };
    let any = x.below(10_000);
    match x.below(48) {
        0..=8 | 40.. => Op::Add(class(x), content(x)),
        9..=12 => Op::Put(any, class(x), content(x)),
        13..=17 => {
            let n = x.below(30);
            Op::Edit(any, x.below(9000), x.below(20) * x.below(20), content(x).into_iter().take(n).collect())
        }
        18..=20 => Op::Delete(any),
        21 => Op::Category(any, x.below(4) as u8),
        22 => Op::Linked(content(x), any, content(x)),
        23 | 24 => Op::Tidy,
        25 => Op::DeleteAll(any, 2 + x.below(4)),
        26 => Op::Purge,
        27 | 28 => Op::Turn(any),
        29..=31 => Op::Trash(any, 1),
        32 => Op::Trash(any, 2 + x.below(4)),
        33 | 34 => Op::Restore(any),
        35 => Op::Revive(any, class(x), content(x)),
        36 => Op::DeleteTrashed(any),
        37 => Op::Empty(if x.below(4) == 0 { None } else { Some(any) }),
        38 | 39 => Op::Wipe,
    }
}

fn pick(m: &Records, i: usize) -> Option<u32> {
    m.keys().nth(i % m.len().max(1)).copied()
}

fn several(m: &Model, i: usize, n: usize) -> Vec<u32> {
    m.live.keys().copied().cycle().skip(i % m.live.len().max(1)).take(n.min(m.live.len())).collect()
}

impl Model {
    fn edited(&self, i: usize, at: usize, out: usize, put: &[u8]) -> Option<(u32, Class, Vec<u8>)> {
        let id = pick(&self.live, i)?;
        let (c, mut v) = self.live[&id].clone();
        let at = at.min(v.len());
        v.splice(at..(at + out).min(v.len()), put.iter().copied());
        Some((id, c, v))
    }

    fn turned(&self, i: usize) -> Option<(u32, Class, Vec<u8>)> {
        let id = pick(&self.live, i)?;
        let (c, v) = self.live[&id].clone();
        Some((id, Class { private: !c.private, ..c }, v))
    }

    /// Those that a record in the trash takes along, and itself.
    fn group(&self, id: u32) -> Vec<u32> {
        self.since.iter().filter(|(i, s)| **i == id || s.1 == id).map(|(i, _)| *i).collect()
    }

    /// The state after an operation. `new` is the id of what is added, `now`
    /// the time that things in the trash get.
    fn after(&self, op: &Op, new: Option<u32>, now: u32) -> Model {
        let mut m = self.clone();
        match op {
            Op::Add(c, v) => drop(m.live.insert(new.unwrap(), (*c, v.clone()))),
            Op::Put(i, c, v) => {
                if let Some(id) = pick(&self.live, *i) {
                    m.live.insert(id, (*c, v.clone()));
                }
            }
            Op::Edit(i, at, out, put) => {
                if let Some((id, c, v)) = self.edited(*i, *at, *out, put) {
                    m.live.insert(id, (c, v));
                }
            }
            Op::Turn(i) => {
                if let Some((id, c, v)) = self.turned(*i) {
                    m.live.insert(id, (c, v));
                }
            }
            Op::Delete(i) => {
                if let Some(id) = pick(&self.live, *i) {
                    m.live.remove(&id);
                    m.dead.insert(id);
                }
            }
            Op::Category(i, c) => {
                if let Some(id) = pick(&self.live, *i) {
                    m.live.get_mut(&id).unwrap().0.category = *c;
                }
            }
            Op::Linked(v, i, w) => {
                if let Some(id) = pick(&self.live, *i) {
                    let e = m.live.get_mut(&id).unwrap();
                    let mut w = w.clone();
                    // Always a real change, as in the calendar.
                    w.extend(self.change.to_le_bytes());
                    e.1 = w;
                    let c = Class { category: 0, ..e.0 };
                    m.live.insert(new.unwrap(), (c, v.clone()));
                }
            }
            Op::DeleteAll(i, n) => {
                for id in several(self, *i, *n) {
                    m.live.remove(&id);
                    m.dead.insert(id);
                }
            }
            Op::Trash(i, n) => {
                let ids = several(self, *i, *n);
                for id in &ids {
                    m.trash.insert(*id, m.live.remove(id).unwrap());
                    m.since.insert(*id, (now, if *id == ids[0] { 0 } else { ids[0] }));
                }
            }
            Op::Restore(i) => {
                for id in pick(&self.trash, *i).map(|id| self.group(id)).unwrap_or_default() {
                    m.live.insert(id, m.trash.remove(&id).unwrap());
                    m.since.remove(&id);
                }
            }
            Op::Revive(i, c, v) => {
                if let Some(id) = pick(&self.trash, *i) {
                    m.trash.remove(&id);
                    m.since.remove(&id);
                    m.live.insert(id, (*c, v.clone()));
                }
            }
            Op::DeleteTrashed(i) => {
                for id in pick(&self.trash, *i).map(|id| self.group(id)).unwrap_or_default() {
                    m.bury(id);
                }
            }
            Op::Empty(i) => {
                let before = self.before(*i);
                for id in self.trash.keys().filter(|id| before == u32::MAX || self.since[id].0 < before) {
                    m.bury(*id);
                }
            }
            Op::Purge => m.dead.clear(),
            Op::Tidy | Op::Wipe => {}
        }
        m
    }

    fn bury(&mut self, id: u32) {
        self.trash.remove(&id);
        self.since.remove(&id);
        self.dead.insert(id);
    }

    /// Returns the operation with the position that its record has then.
    fn drop_oldest(&mut self, gone: &[u32], op: &Op) -> Op {
        let revived = if let Op::Revive(i, ..) = op { pick(&self.trash, *i) } else { None };
        let latest = gone.iter().map(|id| self.since[id].0).max();
        gone.iter().for_each(|id| self.bury(*id));
        let mut others = self.since.iter().filter(|(id, _)| Some(**id) != revived);
        // The index knows the time to two seconds.
        assert!(others.all(|(_, t)| Some(t.0 | 1) >= latest), "a later one was dropped first");
        match (op, revived) {
            (Op::Revive(_, c, v), Some(id)) => {
                Op::Revive(self.trash.keys().position(|k| *k == id).unwrap(), *c, v.clone())
            }
            _ => op.clone(),
        }
    }

    fn before(&self, i: Option<usize>) -> u32 {
        i.and_then(|i| pick(&self.trash, i)).map_or(u32::MAX, |id| self.since[&id].0 & !1)
    }

    /// Remember what is going to be written.
    fn note(&self, id: Option<u32>, text: &[u8]) {
        let mut texts = self.texts.borrow_mut();
        for (id, m) in id.into_iter().flat_map(|id| marks(text).map(move |m| (id, m))) {
            let ids = texts.entry(m).or_default();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }

    fn note_op(&self, op: &Op) {
        match op {
            Op::Put(i, _, v) => self.note(pick(&self.live, *i), v),
            Op::Edit(i, at, out, put) => {
                if let Some((id, _, v)) = self.edited(*i, *at, *out, put) {
                    self.note(Some(id), &v);
                }
            }
            Op::Linked(_, i, w) => self.note(pick(&self.live, *i), w),
            Op::Revive(i, _, v) => self.note(pick(&self.trash, *i), v),
            _ => {}
        }
    }

    /// No text of what is private or gone is in flash, if the store says so.
    fn check_image(&self, s: &S) {
        if s.remains() != Remains::Gone {
            return;
        }
        let texts = self.texts.borrow();
        let open = |id: &u32| self.live.get(id).or(self.trash.get(id)).is_some_and(|r| !r.0.private);
        for m in marks(&s.flash().data) {
            let ids = texts.get(&m).map_or(&[][..], |v| v);
            assert!(ids.iter().any(open), "{:?} of {ids:x?} is still in flash", m.to_be_bytes().map(char::from));
        }
    }
}

/// Do it to both. An error leaves the model as it was.
fn apply(s: &mut S, m: &mut Model, op: &Op, env: &mut TestEnv) -> Result<(), Error> {
    m.note_op(op);
    let done = act(s, m, op, env);
    let mut op = op.clone();
    if s.dropped_so_far() > 0 && !s.flash().off {
        // The oldest had to go; what the model has of the others stays.
        let gone: Vec<u32> =
            m.trash.keys().copied().filter(|id| s.trashed(*id).is_err() && s.slot(*id).is_err()).collect();
        // One that comes back may have been in the same group.
        assert!((0..=1).contains(&(s.dropped() - gone.len() as u32)));
        op = m.drop_oldest(&gone, &op);
    }
    let new = done?;
    let now = env.0;
    *m = m.after(&op, new, now);
    if let Some(id) = new {
        m.note(new, &m.live[&id].1);
    }
    m.top_id = m.live.keys().chain(&m.dead).copied().max().unwrap_or(0).max(m.top_id);
    m.change = s.change();
    Ok(())
}

/// Only to the store.
fn act(s: &mut S, m: &Model, op: &Op, env: &mut TestEnv) -> Result<Option<u32>, Error> {
    let live = |i: &usize| pick(&m.live, *i);
    let trashed = |i: &usize| pick(&m.trash, *i);
    match op {
        Op::Add(c, v) => {
            let id = run(s.add(*c, v, env))?;
            assert!(id > m.top_id, "id given out twice");
            return Ok(Some(id));
        }
        Op::Put(i, c, v) => live(i).map_or(Ok(()), |id| run(s.put(id, *c, v, env))),
        Op::Edit(i, at, out, put) => {
            m.edited(*i, *at, *out, put).map_or(Ok(()), |(id, c, v)| run(s.put(id, c, &v, env)))
        }
        Op::Turn(i) => m.turned(*i).map_or(Ok(()), |(id, c, v)| run(s.put(id, c, &v, env))),
        Op::Delete(i) => live(i).map_or(Ok(()), |id| run(s.delete(id, env))),
        Op::Category(i, c) => live(i).map_or(Ok(()), |id| run(s.set_category(id, *c, env))),
        Op::Linked(v, i, w) => {
            let Some(id) = live(i) else { return Ok(None) };
            let mut w = w.clone();
            w.extend(m.change.to_le_bytes());
            let c = Class { category: 0, ..m.live[&id].0 };
            return run(s.add_linked(c, v, id, &w, env)).map(Some);
        }
        Op::DeleteAll(i, n) => run(s.delete_all(&several(m, *i, *n), env)),
        Op::Trash(i, n) => match several(m, *i, *n)[..] {
            [first, ref others @ ..] => run(s.trash(first, others, env)),
            [] => Ok(()),
        },
        Op::Restore(i) => trashed(i).map_or(Ok(()), |id| run(s.restore(id, env))),
        Op::Revive(i, c, v) => trashed(i).map_or(Ok(()), |id| run(s.put(id, *c, v, env))),
        Op::DeleteTrashed(i) => trashed(i).map_or(Ok(()), |id| run(s.delete(id, env))),
        Op::Empty(i) => run(s.empty_trash(m.before(*i), env)).map(|more| assert!(!more)),
        Op::Tidy => run(s.tidy()).map(drop),
        Op::Wipe => run(s.wipe()).map(drop),
        Op::Purge => run(s.purge(s.change())),
    }
    .map(|()| None)
}

type Contents = (Records, Records, BTreeSet<u32>);

/// What is there, what is in the trash, what is a mark.
fn contents(s: &mut S) -> Contents {
    let (mut live, mut trash, mut dead) = (BTreeMap::new(), BTreeMap::new(), BTreeSet::new());
    let mut b = vec![0; MAX_CONTENT];
    for e in (0..).map_while(|n| s.nth(n)).filter(|e| e.record).collect::<Vec<_>>() {
        if e.deleted && !e.trashed {
            dead.insert(e.id);
            continue;
        }
        let (to, r) = match e.trashed {
            true => (&mut trash, run(s.read_trash(e.id, &mut b))),
            false => (&mut live, run(s.read(e.id, &mut b))),
        };
        let (m, v) = r.unwrap();
        assert_eq!((m.id, m.trashed.is_some()), (e.id, e.trashed));
        to.insert(e.id, (Class { kind: m.kind, category: m.category, private: m.private }, v.to_vec()));
    }
    (live, trash, dead)
}

fn check(s: &mut S, m: &Model) {
    let (live, trash, dead) = contents(s);
    let differs = |id: &u32| live.get(id) != m.live.get(id);
    let wrong: BTreeSet<&u32> = live.keys().chain(m.live.keys()).filter(|id| differs(id)).collect();
    assert!(wrong.is_empty(), "wrong: {wrong:?}");
    assert!(trash == m.trash, "trash: {:?} instead of {:?}", trash.keys(), m.trash.keys());
    for (id, since) in &m.since {
        assert_eq!(run(s.meta(*id)).unwrap().trashed, Some(since.0));
    }
    assert_eq!(s.trash_size().records as usize, trash.len());
    // Purged marks may linger, others must be there.
    assert!(m.dead.is_subset(&dead));
    assert!(s.change() >= m.change);
    m.check_image(s);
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
    let used = against_model(Again::Works, 60);
    println!("{used:?}");
    assert!(used.full > 2 && used.gone > 1000, "{used:?}");
}

/// Flash that takes no second write, with an error or without: the sectors
/// are erased instead.
#[test]
fn flash_that_takes_no_zeros() {
    for again in [Again::Error, Again::Nothing] {
        let used = against_model(again, 8);
        println!("{used:?}");
        assert!(used.gone > 50, "{used:?}");
    }
}

#[derive(Debug, Default)]
struct Used {
    /// How often it did not fit, how often the trash made room.
    full: u32,
    dropped: usize,
    /// How often the store said that no old text is left.
    gone: u32,
}

fn against_model(again: Again, rounds: u32) -> Used {
    let (mut flash, mut arena, mut env) = (formatted(40), small(), TestEnv::new());
    flash.again = again;
    let (mut x, mut m) = (Random(1), Model::default());
    let mut used = Used::default();
    for _ in 0..rounds {
        let (mut s, r) = open(&mut flash, &mut arena, &mut env);
        assert_eq!((r.lost_parts, r.damaged_sectors), (0, 0));
        check(&mut s, &m);
        for _ in 0..200 {
            let mut o = op(&mut x);
            if s.usage().live * 10 > s.usage().limit * 9 && x.below(3) > 0 {
                o = Op::Delete(x.below(1000));
            }
            let before = m.trash.len();
            let r = apply(&mut s, &mut m, &o, &mut env);
            if matches!(o, Op::Add(..) | Op::Put(..) | Op::Edit(..)) {
                used.dropped += before - m.trash.len();
            }
            if x.below(8) == 0 {
                while run(s.wipe()).unwrap() {}
            }
            used.gone += u32::from(s.remains() == Remains::Gone);
            let (live, trash, _) = contents(&mut s);
            assert!(trash == m.trash, "trash after {o:?}");
            m.check_image(&s);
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
                Err(Error::Full(_)) => used.full += 1,
                Err(e) => panic!("{e:?} at {o:?}"),
            }
        }
        check(&mut s, &m);
        assert_eq!((s.usage().lost, s.usage().bad_writes), (0, 0));
    }
    used
}

/// Cut the power at every single step of a long run of edits, in every way
/// the model knows, then again soon after the restart.
fn power_cuts(seed: u64) {
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let (mut x, mut m) = (Random(seed), Model::default());
    let (mut cuts, mut kinds) = (0, [0; 2]);
    for round in 0..15 {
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
                assert_ne!(s.remains(), Remains::Gone, "a promise without a look");
                // The edit in progress happened as a whole or not at all.
                let (live, trash, _) = contents(&mut s);
                if live != m.live || trash != m.trash {
                    let o = going.unwrap_or_else(|| panic!("changed without an edit, step {step} {tear:?}"));
                    m = finished(&m, &o, &mut s).unwrap_or_else(|| panic!("half of {o:?}, step {step} {tear:?}"));
                    kinds[1] += 1;
                } else {
                    kinds[0] += 1;
                }
                check(&mut s, &m);
                if x.below(2) == 0 {
                    while run(s.wipe()).unwrap() {}
                    assert_eq!(s.remains(), Remains::Gone);
                    check(&mut s, &m);
                }
                // Life goes on, with another cut.
                f.cut = Some((f.steps + 1 + x.below(12) as u64, TEARS[x.below(4)]));
                let mut stopped = false;
                if let Ok((mut s, _)) = run(Store::mount(&mut f, arena.memory(), 1))
                    && run(s.unlock(&KEY, &mut env)).is_ok()
                {
                    let mut wiped = x.below(2) == 0;
                    while wiped && !stopped {
                        match run(s.wipe()) {
                            Ok(more) => wiped = more,
                            Err(_) => stopped = true,
                        }
                    }
                    for _ in 0..4 {
                        if stopped {
                            break;
                        }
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
                while run(s.wipe()).unwrap() {}
                let (mut live, trash, _) = contents(&mut s);
                if stopped {
                    live.retain(|id, v| m.live.contains_key(id) || v.1 != [1, b'z', b'y']);
                }
                assert!(live == m.live && trash == m.trash);
                m.check_image(&s);
            }
        }
    }
    println!("{cuts} cuts, {kinds:?} without and with the edit in progress");
    assert!(cuts > 1500 && kinds[1] > 100, "{cuts} {kinds:?}");
}

/// Cuts that follow one another while sectors are collected used to take one free sector each, until there was none
/// to go on with: a store with a third of its room in use took nothing any more.
#[test]
fn cuts_one_after_another_do_not_block_the_store() {
    let (mut flash, mut arena, mut env, mut x) = (formatted(12), small(), TestEnv::new(), Random(7));
    let class = Class::new(Kind::NOTE);
    let text = |x: &mut Random| vec![1, x.next() as u8 | 0x80].repeat(20 + x.below(300));
    let ids: Vec<u32> = {
        let (mut s, _) = open(&mut flash, &mut arena, &mut env);
        (0..30).map(|_| run(s.add(class, &text(&mut x), &mut env)).unwrap()).collect()
    };
    let mut blocked = 0;
    for _ in 0..600 {
        for _ in 0..x.below(6) {
            flash.cut = Some((flash.steps + 1 + x.below(9) as u64, TEARS[x.below(4)]));
            if let Ok((mut s, _)) = run(Store::mount(&mut flash, arena.memory(), 1)) {
                while run(s.put(ids[x.below(30)], class, &text(&mut x), &mut env)).is_ok() {}
            }
            flash.power_on();
        }
        let (mut s, r) = open(&mut flash, &mut arena, &mut env);
        assert_eq!((r.lost_parts, s.count_of(Kind::NOTE)), (0, 30));
        blocked += u32::from(run(s.put(ids[x.below(30)], class, &text(&mut x), &mut env)).is_err());
    }
    assert_eq!(blocked, 0);
}

/// In five tests, so that they run side by side.
#[test]
fn power_cut_at_every_step_1() {
    power_cuts(2);
}

#[test]
fn power_cut_at_every_step_2() {
    power_cuts(20);
}

#[test]
fn power_cut_at_every_step_3() {
    power_cuts(200);
}

#[test]
fn power_cut_at_every_step_4() {
    power_cuts(2000);
}

#[test]
fn power_cut_at_every_step_5() {
    power_cuts(20_000);
}

/// The state after `op`, if that is what the store has now.
fn finished(m: &Model, op: &Op, s: &mut S) -> Option<Model> {
    let (live, trash, _) = contents(s);
    let new = live.keys().copied().filter(|k| !m.live.contains_key(k) && !m.trash.contains_key(k)).collect::<Vec<_>>();
    assert!(new.len() <= 1 && new.iter().all(|id| *id > m.top_id));
    // The trash may have made room for it, before or without the rest.
    let (mut m, mut op) = (m.clone(), op.clone());
    if matches!(op, Op::Add(..) | Op::Put(..) | Op::Edit(..) | Op::Turn(..) | Op::Linked(..) | Op::Revive(..)) {
        let revived = if let Op::Revive(i, ..) = op { pick(&m.trash, i) } else { None };
        let gone: Vec<u32> =
            m.trash.keys().copied().filter(|id| !trash.contains_key(id) && Some(*id) != revived).collect();
        op = m.drop_oldest(&gone, &op);
        if live == m.live && trash == m.trash {
            return Some(m);
        }
    }
    if new.is_empty() && matches!(op, Op::Add(..) | Op::Linked(..)) {
        return None;
    }
    let mut want = m.after(&op, new.first().copied(), 0);
    if want.live != live || want.trash != trash {
        return None;
    }
    for (id, since) in want.since.iter_mut().filter(|(_, s)| s.0 == 0) {
        since.0 = run(s.meta(*id)).unwrap().trashed.unwrap();
    }
    want.top_id = m.top_id.max(*live.keys().max().unwrap_or(&0));
    want.dead.clear();
    new.iter().for_each(|id| want.note(Some(*id), &live[id].1));
    Some(want)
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
    fn dropped_so_far(&self) -> u32 {
        self.dropped
    }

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
    for seed in 1..4000 {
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
    assert!(cut_erases > 1000, "{cut_erases}");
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
    {
        let (mut s, _) = open(&mut flash, &mut arena, &mut env);
        while run(s.tidy()).unwrap() {}
    }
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
    assert_eq!((n, s.room().records), (35, 0));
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

fn seen(f: &Flash, what: &str) -> usize {
    f.data.windows(what.len()).filter(|w| *w == what.as_bytes()).count()
}

use self::open as start;

/// The case that matters: written openly many times, then made private.
#[test]
fn made_private_or_deleted_leaves_nothing() {
    let (mut flash, mut arena, mut env) = (formatted(40), small(), TestEnv::new());
    let mut x = Random(9);
    let (mut s, _) = open(&mut flash, &mut arena, &mut env);
    while run(s.wipe()).unwrap() {}
    let open = Class::new(Kind::NOTE);
    let private = Class { private: true, ..open };
    let long = |n: usize| format!("\x01{}", "WOMBAT and other animals. ".repeat(n));
    let a = run(s.add(open, long(1).as_bytes(), &mut env)).unwrap();
    let b = run(s.add(open, long(200).as_bytes(), &mut env)).unwrap();
    let other = run(s.add(open, b"\x01quokka", &mut env)).unwrap();
    for i in 0..60 {
        run(s.put(a, open, long(1 + i % 9).as_bytes(), &mut env)).unwrap();
        let mut v = long(200).into_bytes();
        v[x.below(4000) + 1] = b'#';
        run(s.put(b, open, &v, &mut env)).unwrap();
    }
    assert!(seen(s.flash(), "WOMBAT") > 1000);
    assert_eq!(s.remains(), Remains::Gone);
    let erases = |s: &S| s.flash().erases.iter().sum::<u32>();
    let (_, v) = run(s.read(b, &mut vec![0; MAX_CONTENT])).map(|(m, v)| (m, v.to_vec())).unwrap();
    run(s.put(b, private, &v, &mut env)).unwrap();
    assert_eq!(s.remains(), Remains::Left);
    run(s.delete(a, &mut env)).unwrap();
    assert!(seen(s.flash(), "WOMBAT") > 0, "the test shows nothing");
    let before = erases(&s);
    while run(s.wipe()).unwrap() {
        assert_eq!(s.remains(), Remains::Left);
    }
    assert_eq!((s.remains(), seen(s.flash(), "WOMBAT")), (Remains::Gone, 0));
    // Without one erase, and no harm to what is open.
    assert_eq!((erases(&s), s.usage().lost), (before, 0));
    assert!(seen(s.flash(), "quokka") == 1 && run(s.meta(other)).is_ok());
    // From here on nothing is left at any time.
    run(s.put(b, private, &v[..3000], &mut env)).unwrap();
    run(s.delete(b, &mut env)).unwrap();
    assert_eq!(s.remains(), Remains::Gone);
    // A start does not know yet; a look at everything finds nothing to do.
    drop(s);
    let (mut s, _) = start(&mut flash, &mut arena, &mut env);
    assert_eq!(s.remains(), Remains::Unchecked);
    let writes = s.flash().writes;
    while run(s.wipe()).unwrap() {}
    assert_eq!((s.remains(), s.flash().writes), (Remains::Gone, writes));
}

/// A sector full of old copies is overwritten in pieces: no step keeps the
/// device busy for long, and whatever piece the power is cut at, the rest is
/// overwritten after the next start.
#[test]
fn old_copies_go_piece_by_piece() {
    let (mut before, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let class = |private| Class { private, ..Class::new(Kind::NOTE) };
    let text = |i: usize| format!("\x01{}", "WOMBAT ".repeat(1 + i * 37 % 120));
    let (ids, kept) = {
        let (mut s, _) = open(&mut before, &mut arena, &mut env);
        while run(s.wipe()).unwrap() {}
        let ids = [0, 1].map(|_| run(s.add(class(false), b"\x01", &mut env)).unwrap());
        let mut kept = Vec::new();
        for i in 0..60 {
            run(s.put(ids[i % 2], class(false), text(i).as_bytes(), &mut env)).unwrap();
            // Something that counts in between.
            if i % 7 == 0 {
                kept.push(run(s.add(class(false), format!("\x01quokka {i}").as_bytes(), &mut env)).unwrap());
            }
        }
        for id in ids {
            run(s.put(id, class(true), b"\x01now private", &mut env)).unwrap();
        }
        assert_eq!(s.remains(), Remains::Left);
        (ids, kept)
    };
    assert!(seen(&before, "WOMBAT") > 1000);
    let first = before.steps;
    let finish = |s: &mut S| {
        let (mut steps, mut total) = (0, 0);
        let mut more = true;
        while more {
            let busy = s.flash().busy;
            more = run(s.tidy()).unwrap_or(false);
            let time = s.flash().busy - busy;
            // Moving records to clean up is another matter.
            if s.remains() != Remains::Gone {
                assert!(time <= 2_500, "{time}");
                steps += u32::from(time > 0);
                total += time;
            }
        }
        (steps, total)
    };
    let whole = {
        let mut flash = before.clone();
        let (mut s, _) = open(&mut flash, &mut arena, &mut env);
        while run(s.wipe()).unwrap() {}
        s.flash().steps - first
    };
    let mut flash = before.clone();
    let (steps, total) = finish(&mut open(&mut flash, &mut arena, &mut env).0);
    assert!(whole > 40 && steps > 12 && total > 30_000, "{whole} {steps} {total}");
    for at in 1..=whole {
        for tear in TEARS {
            let mut flash = before.clone();
            {
                let (mut s, _) = open(&mut flash, &mut arena, &mut env);
                s.flash_mut().cut = Some((first + at, tear));
                while let Ok(true) = run(s.wipe()) {}
            }
            flash.power_on();
            let (mut s, report) = open(&mut flash, &mut arena, &mut env);
            assert_ne!(s.remains(), Remains::Gone);
            finish(&mut s);
            assert_eq!((s.remains(), seen(s.flash(), "WOMBAT")), (Remains::Gone, 0), "{at} {tear:?}");
            assert_eq!((report.lost_parts, s.usage().lost), (0, 0));
            for id in ids.iter().chain(&kept) {
                assert!(run(s.read(*id, &mut vec![0; MAX_CONTENT])).is_ok());
            }
        }
    }
}

/// A sector that cannot be erased any more must not end in a false promise.
#[test]
fn a_sector_that_cannot_be_erased() {
    for (again, end) in [(Again::Works, Remains::Gone), (Again::Error, Remains::Left), (Again::Nothing, Remains::Left)]
    {
        let (mut flash, mut arena, mut env) = (formatted(14), small(), TestEnv::new());
        let (mut s, _) = open(&mut flash, &mut arena, &mut env);
        while run(s.wipe()).unwrap() {}
        let ids: Vec<u32> =
            (0..8).map(|_| run(s.add(Class::new(Kind::NOTE), b"\x01WOMBAT", &mut env)).unwrap()).collect();
        let sector = s.slot(ids[0]).unwrap().at.sector();
        (s.flash_mut().stuck, s.flash_mut().again) = (Some(sector), again);
        for id in ids {
            run(s.delete(id, &mut env)).unwrap();
        }
        for _ in 0..100 {
            let _ = run(s.wipe());
        }
        assert_eq!((s.remains(), seen(s.flash(), "WOMBAT") == 0), (end, end == Remains::Gone));
        s.flash_mut().stuck = None;
        while run(s.wipe()).unwrap() {}
        assert_eq!((s.remains(), seen(s.flash(), "WOMBAT")), (Remains::Gone, 0));
    }
}

#[test]
fn trash_by_hand() {
    let (mut flash, mut arena, mut env) = (formatted(64), small(), TestEnv::new());
    let mut b = [0; 200];
    let (mut s, _) = open(&mut flash, &mut arena, &mut env);
    let class = Class { category: 2, private: true, kind: Kind::CONTACT };
    let c = Contact { family: "Wombat", ..Contact::default() };
    let id = run(s.add(class, c.encode(&mut b).unwrap(), &mut env)).unwrap();
    let was = run(s.meta(id)).unwrap();
    let room = s.room();
    s.lock();
    run(s.trash(id, &[], &mut env)).unwrap();
    assert_eq!((s.count_of(Kind::CONTACT), run(s.meta(id)).unwrap().trashed), (0, Some(env.0)));
    assert_eq!(run(s.trash(id, &[], &mut env)), Err(Error::NotFound));
    assert_eq!((s.trash_size().records, s.room().bytes), (1, room.bytes - 8));
    // Back without the key; the name comes with the key.
    run(s.restore(id, &mut env)).unwrap();
    let now = run(s.meta(id)).unwrap();
    assert_eq!(Meta { change: was.change, ..now }, was);
    assert!(now.change > was.change);
    run(s.unlock(&KEY, &mut env)).unwrap();
    let name = |s: &S| s.index.name(s.index.head(id).unwrap()).to_vec();
    assert_eq!(name(&s), b"wombat");
    run(s.trash(id, &[], &mut env)).unwrap();
    assert_eq!(name(&s), b"");
    run(s.restore(id, &mut env)).unwrap();
    assert_eq!((name(&s), s.trash_size()), (b"wombat".to_vec(), Trash::default()));
    // The change counters by kind.
    let kinds = |s: &S| [Kind::EVENT, Kind::CONTACT, Kind::NOTE, Kind::SYSTEM].map(|k| s.epoch_of(k));
    let before = (kinds(&s), s.epoch(), s.epoch_of_trash());
    let note = run(s.add(Class::new(Kind::NOTE), b"\x01", &mut env)).unwrap();
    let after = kinds(&s);
    assert!(after[2] != before.0[2] && (after[0], after[1], after[3]) == (before.0[0], before.0[1], before.0[3]));
    assert!(s.epoch() != before.1 && s.epoch_of_trash() == before.2);
    run(s.trash(note, &[], &mut env)).unwrap();
    assert!(kinds(&s)[2] != after[2] && s.epoch_of_trash() != before.2);
    let before = kinds(&s);
    s.lock();
    assert!(kinds(&s).iter().zip(before).all(|(a, b)| *a != b));
    // More at once than one list holds, thrown away without a clock.
    let ids: Vec<u32> = (0..500).map(|_| run(s.add(Class::new(Kind::TASK), b"\x01", &mut env)).unwrap()).collect();
    run(s.empty_trash(u32::MAX, &mut env)).unwrap();
    run(s.trash(ids[7], &[&ids[..7], &ids[8..]].concat(), &mut NoClock)).unwrap();
    assert_eq!((s.trash_size().records, s.count_of(Kind::TASK)), (500, 0));
    run(s.restore(ids[7], &mut env)).unwrap();
    assert_eq!((s.trash_size().records, s.count_of(Kind::TASK)), (0, 500));
    run(s.trash(ids[7], &ids[8..12], &mut NoClock)).unwrap();
    // Nothing is thirty days old yet, and without a clock nothing gets older.
    assert_eq!(run(s.empty_trash(env.0 - 30 * 86_400, &mut NoClock)), Ok(false));
    assert_eq!(run(s.meta(ids[9])).unwrap().trashed, Some(0));
    while run(s.empty_trash(env.0 - 30 * 86_400, &mut env)).unwrap() {}
    assert_eq!(s.trash_size().records, 5);
    assert!(run(s.meta(ids[9])).unwrap().trashed.unwrap() > 1_798_000_000);
    env.0 += 31 * 86_400;
    while run(s.empty_trash(env.0 - 30 * 86_400, &mut env)).unwrap() {}
    assert_eq!((s.trash_size(), s.count_of(Kind::TASK)), (Trash::default(), 495));
    assert!(run(s.meta(ids[9])).unwrap().deleted);
    // Deleting the first for good takes the others along.
    run(s.trash(ids[0], &ids[20..24], &mut env)).unwrap();
    run(s.delete(ids[0], &mut env)).unwrap();
    assert_eq!((s.trash_size().records, s.count_of(Kind::TASK)), (0, 490));
}

struct NoClock;

impl Env for NoClock {
    fn now(&mut self) -> u32 {
        0
    }

    fn random(&mut self, _: &mut [u8]) {}
}

/// What does not fit takes the place of the oldest in the trash, but nothing
/// goes if that would not be enough.
#[test]
fn a_full_store_empties_the_trash() {
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let (mut s, _) = open(&mut flash, &mut arena, &mut env);
    let class = Class::new(Kind::NOTE);
    let mut ids = Vec::new();
    while let Ok(id) = run(s.add(class, &[1; 900], &mut env)) {
        ids.push(id);
    }
    for id in &ids[..5] {
        run(s.trash(*id, &[], &mut env)).unwrap();
    }
    assert_eq!(s.dropped(), 0);
    let Err(Error::Full(_)) = run(s.add(class, &[2; 6000], &mut env)) else { panic!() };
    assert_eq!((s.trash_size().records, s.dropped()), (5, 0));
    run(s.add(class, &[2; 1700], &mut env)).unwrap();
    assert_eq!((s.trash_size().records, s.dropped(), s.dropped()), (3, 2, 0));
    assert!(s.trashed(ids[1]).is_err() && s.trashed(ids[2]).is_ok());
}

#[test]
fn categories_by_kind() {
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let mut b = [0; BODY];
    let (mut s, _) = open(&mut flash, &mut arena, &mut env);
    run(s.set_category_name(3, "Work", &mut env)).unwrap();
    run(s.set_category_name_of(Kind::NOTE, 3, "Recipes", &mut env)).unwrap();
    run(s.set_category_name_of(Kind::NOTE, 4, "Trips", &mut env)).unwrap();
    let mut name = |s: &mut S, kind, n| run(s.category_name_of(kind, n, &mut b)).map(str::to_string);
    let gone = Err(Error::NotFound);
    assert_eq!(name(&mut s, Kind::NOTE, 3), Ok("Recipes".into()));
    assert_eq!(name(&mut s, Kind::EVENT, 3), Ok("Work".into()));
    assert_eq!((name(&mut s, Kind::NOTE, 4), name(&mut s, Kind::EVENT, 4)), (Ok("Trips".into()), gone.clone()));
    // Removed for one kind only, and it does not fall back to the common one.
    run(s.set_category_name_of(Kind::EVENT, 3, "", &mut env)).unwrap();
    assert_eq!((name(&mut s, Kind::EVENT, 3), name(&mut s, Kind::TASK, 3)), (gone, Ok("Work".into())));
    // Sync sees them; they are no records of the owner.
    let ids: Vec<u32> = (0..).map_while(|n| s.nth(n)).filter(|e| e.record).map(|e| e.id).collect();
    assert_eq!(ids.len(), 4);
    assert_eq!(s.count_of(Kind::SYSTEM), 0);
    use crate::import::category_for_kind;
    assert_eq!(run(category_for_kind(&mut s, Kind::NOTE, " trips", &mut env)), Ok(4));
    assert_eq!(run(category_for_kind(&mut s, Kind::EVENT, "Trips", &mut env)), Ok(1));
    assert_eq!(run(category_for_kind(&mut s, Kind::TASK, "work", &mut env)), Ok(3));
    // Many categories, and the numbers of one kind do not touch another.
    for n in 1..=255 {
        run(s.set_category_name_of(Kind(7), n, &format!("n{n}"), &mut env)).unwrap();
    }
    assert_eq!(run(category_for_kind(&mut s, Kind(7), "more", &mut env)), Ok(0));
    assert_eq!(run(s.category_name_of(Kind::NOTE, 4, &mut [0; BODY])), Ok("Trips"));
}

/// A category whose name was deleted keeps its records, and none of them turns
/// up in a new one, also not from the trash.
#[test]
fn a_new_category_is_empty() {
    use crate::import::{category_for, category_for_kind};
    let (mut flash, mut arena, mut env) = (formatted(64), small(), TestEnv::new());
    let (mut s, _) = open(&mut flash, &mut arena, &mut env);
    let class = |kind, category| Class { category, ..Class::new(kind) };
    let old = run(s.add(class(Kind::NOTE, 1), b"old", &mut env)).unwrap();
    let gone = run(s.add(class(Kind::NOTE, 2), b"gone", &mut env)).unwrap();
    run(s.trash(gone, &[], &mut env)).unwrap();
    let task = run(s.add(class(Kind::TASK, 3), b"task", &mut env)).unwrap();
    // Another kind has numbers of its own; what is for all kinds has not.
    assert_eq!(run(category_for_kind(&mut s, Kind::NOTE, "New", &mut env)), Ok(3));
    assert_eq!(run(category_for_kind(&mut s, Kind::EVENT, "New", &mut env)), Ok(1));
    assert_eq!(run(category_for(&mut s, "All", &mut env)), Ok(4));

    // No number is left without records: the one with the fewest goes, off its
    // records here and in the trash, and nothing else changes.
    for n in 1..=255 {
        run(s.set_category_name_of(Kind::NOTE, n, if n < 3 { "" } else { "x" }, &mut env)).unwrap();
    }
    let more = run(s.add(class(Kind::NOTE, 1), b"more", &mut env)).unwrap();
    let since = s.trashed(gone).unwrap().since();
    assert_eq!(run(category_for_kind(&mut s, Kind::NOTE, "Newer", &mut env)), Ok(2));
    assert_eq!((s.trashed(gone).unwrap().category, s.trashed(gone).unwrap().since()), (0, since));
    run(s.restore(gone, &mut env)).unwrap();
    assert_eq!(run(s.read(gone, &mut [0; 9])).map(|(m, c)| (m.category, c.to_vec())), Ok((0, b"gone".to_vec())));
    assert_eq!(run(category_for_kind(&mut s, Kind::NOTE, "Newest", &mut env)), Ok(1));
    let category = |s: &mut S, id| run(s.meta(id)).unwrap().category;
    assert_eq!([old, more, task].map(|id| category(&mut s, id)), [0, 0, 3]);
    assert_eq!(run(category_for_kind(&mut s, Kind::NOTE, "None left", &mut env)), Ok(0));

    // Too many records: no category, and all stays.
    run(s.set_category_name_of(Kind::NOTE, 9, "", &mut env)).unwrap();
    let many = [(); MOST_TAKEN_OFF + 1].map(|()| run(s.add(class(Kind::NOTE, 9), b"many", &mut env)).unwrap());
    let change = s.change();
    assert_eq!((run(category_for_kind(&mut s, Kind::NOTE, "Late", &mut env)), s.change()), (Ok(0), change));
    run(s.set_category(many[0], 0, &mut env)).unwrap();
    assert_eq!(run(category_for_kind(&mut s, Kind::NOTE, "Late", &mut env)), Ok(9));
    assert!(many.iter().all(|id| category(&mut s, *id) == 0));
}

/// The driver reports an error, and part of the text is there all the same.
#[test]
fn a_failed_write_leaves_nothing() {
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let (mut s, _) = open(&mut flash, &mut arena, &mut env);
    while run(s.wipe()).unwrap() {}
    let mut left = 0;
    for n in 0..12 {
        (s.flash_mut().bad_write, s.flash_mut().bad_is_error) = (Some(n), true);
        let text = "WOMBAT and other animals. ".repeat(60);
        assert!(run(s.add(Class::new(Kind::NOTE), text.as_bytes(), &mut env)).is_err() || n > 6);
        s.flash_mut().bad_write = None;
        if s.count_of(Kind::NOTE) == 0 {
            assert_eq!(s.remains(), Remains::Left);
            left += seen(s.flash(), "WOMBAT");
            while run(s.wipe()).unwrap() {}
            assert_eq!((s.remains(), seen(s.flash(), "WOMBAT")), (Remains::Gone, 0));
        }
    }
    assert!(left > 100);
}

/// Text that ends like flash that was never written: wiping it must not
/// leave a gap that later looks like damage.
#[test]
fn wiping_up_to_the_end_of_the_log() {
    let class = Class::new(Kind::NOTE);
    let mut text = vec![1; 1100];
    text.extend([0xff; 64]);
    let mut failed = 0;
    for n in 0..10 {
        let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
        {
            let (mut s, _) = open(&mut flash, &mut arena, &mut env);
            (s.flash_mut().bad_write, s.flash_mut().bad_is_error) = (Some(n), true);
            failed += u32::from(run(s.add(class, &text, &mut env)).is_err());
            s.flash_mut().bad_write = None;
            while run(s.wipe()).unwrap() {}
            run(s.add(class, b"\x01", &mut env)).unwrap();
        }
        assert_eq!(open(&mut flash, &mut arena, &mut env).1.damaged_sectors, 0, "write {n}");
    }
    assert!(failed > 5);
}

/// Ways out of the trash for good.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Out {
    Empty,
    Delete,
    /// After its days.
    Old,
    /// To make room for something else.
    Room,
}

const WORDS: [&str; 4] = ["WOMBAT", "QUOKKA", "NUMBAT", "BILBY"];

/// Take what is in the trash out of it, and overwrite it.
fn clear_out(s: &mut S, out: Out, ids: &[u32; 4], env: &mut TestEnv) -> Result<(), Error> {
    match out {
        Out::Empty => {
            if !s.is_emptying() && ids[..3].iter().any(|id| s.trashed(*id).is_ok()) {
                run(s.start_emptying(env))?;
            }
            while run(s.empty_on(env))? {}
        }
        Out::Delete => {
            for id in ids {
                match run(s.delete(*id, env)) {
                    Ok(()) | Err(Error::NotFound) => {}
                    r => return r,
                }
            }
        }
        Out::Old => while run(s.empty_trash(env.0 - 10, env))? {},
        Out::Room => {
            // The last ones do not make room for much.
            let mut len = 900;
            while ids.iter().any(|id| s.trashed(*id).is_ok()) {
                match run(s.add(Class::new(Kind::NOTE), &vec![1; len], env)) {
                    Err(Error::Full(_)) if len > 1 => len /= 2,
                    r => _ = r?,
                }
            }
        }
    }
    while run(s.tidy())? {}
    Ok(())
}

/// Whichever way something leaves the trash, and wherever the power is cut
/// on the way: no version of its text stays in the flash.
#[test]
fn what_leaves_the_trash_is_overwritten() {
    for out in [Out::Empty, Out::Delete, Out::Old, Out::Room] {
        let (mut before, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
        let kinds = [Kind::NOTE, Kind::EVENT, Kind::PROGRAM, Kind::NOTE];
        let mut ids = [0; 4];
        {
            let (mut s, _) = open(&mut before, &mut arena, &mut env);
            // Several versions of each, the first in many parts; the last is private.
            for version in 1..5 {
                for (i, word) in WORDS.iter().enumerate() {
                    let long = if i == 0 { 200 } else { 10 };
                    let text = format!("\x01{version}{}", word.repeat(long + version));
                    let class = Class { private: i == 3, ..Class::new(kinds[i]) };
                    if version == 1 {
                        ids[i] = run(s.add(class, text.as_bytes(), &mut env)).unwrap();
                    } else {
                        run(s.put(ids[i], class, text.as_bytes(), &mut env)).unwrap();
                    }
                }
            }
            // One goes along with another.
            run(s.trash(ids[0], &[ids[3]], &mut env)).unwrap();
            run(s.trash(ids[1], &[], &mut env)).unwrap();
            run(s.trash(ids[2], &[], &mut env)).unwrap();
            while run(s.tidy()).unwrap() {}
        }
        env.0 += 1000;
        let there = WORDS.map(|w| seen(&before, w));
        assert!(there[0] > 300 && there[1] > 40, "the test shows nothing: {there:?}");
        let first = before.steps;
        let mut cuts = 0;
        for cut in 1.. {
            let mut done = false;
            for tear in TEARS {
                let (mut flash, mut env) = (before.clone(), env.clone());
                flash.cut = Some((first + cut, tear));
                {
                    let (mut s, _) = open(&mut flash, &mut arena, &mut env);
                    done = clear_out(&mut s, out, &ids, &mut env).is_ok();
                }
                flash.power_on();
                {
                    // Emptying goes on by itself, and nothing else has to be asked for again.
                    let (mut s, _) = open(&mut flash, &mut arena, &mut env);
                    while run(s.empty_on(&mut env)).unwrap() {}
                    while run(s.tidy()).unwrap() {}
                    assert_eq!(s.remains(), Remains::Gone);
                    for (id, word) in ids.iter().zip(WORDS) {
                        let there = s.trashed(*id).is_ok();
                        assert!(there || seen(s.flash(), word) == 0, "{out:?}, cut {cut} {tear:?}: {word}");
                        assert!(!(there && done), "{out:?}, cut {cut} {tear:?}: {word} is still there");
                    }
                    clear_out(&mut s, out, &ids, &mut env).unwrap();
                    assert_eq!(WORDS.map(|w| seen(s.flash(), w)), [0; 4], "{out:?}, cut {cut} {tear:?}");
                    assert_eq!(s.trash_size().records, 0);
                }
            }
            cuts += 1;
            if done {
                break;
            }
        }
        assert!(cuts > 10, "{out:?}: {cuts}");
    }
}

/// Once begun it goes on after a power cut, and takes neither what is thrown
/// away later nor what is brought back.
#[test]
fn emptying_the_trash_goes_on_and_spares_what_comes_later() {
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let class = Class::new(Kind::NOTE);
    let ids: Vec<u32> = {
        let (mut s, _) = open(&mut flash, &mut arena, &mut env);
        let ids: Vec<u32> = (0..12).map(|i| run(s.add(class, &[1, i], &mut env)).unwrap()).collect();
        ids[..10].iter().for_each(|id| run(s.trash(*id, &[], &mut env)).unwrap());
        run(s.start_emptying(&mut env)).unwrap();
        assert!(run(s.empty_on(&mut env)).unwrap());
        // One comes back, and is thrown away again; another too, and stays.
        run(s.restore(ids[8], &mut env)).unwrap();
        run(s.trash(ids[8], &[], &mut env)).unwrap();
        run(s.restore(ids[9], &mut env)).unwrap();
        run(s.trash(ids[11], &[], &mut env)).unwrap();
        ids
    };
    let (mut s, _) = open(&mut flash, &mut arena, &mut env);
    assert!(s.is_emptying());
    let mut steps = 1;
    while run(s.empty_on(&mut env)).unwrap() {
        steps += 1;
    }
    let left: Vec<u32> = ids.iter().copied().filter(|id| s.trashed(*id).is_ok()).collect();
    assert_eq!((left, steps, s.is_emptying()), (vec![ids[8], ids[11]], 8, false));
    assert!(s.slot(ids[9]).is_ok() && s.slot(ids[10]).is_ok());
    drop(s);
    assert!(!open(&mut flash, &mut arena, &mut env).0.is_emptying());
}

/// A record from elsewhere with the last number of our range, or one behind
/// it, does not use up all numbers; nor does a store that has one already.
#[test]
fn a_high_number_does_not_end_the_counting() {
    const LAST: [u32; 4] = [0x01ff_fffe, 0x01ff_ffff, 0x01ff_0000, 0x01fe_ffff];
    let class = Class::new(Kind::NOTE);
    for high in LAST {
        let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
        let mut ids = Vec::new();
        for round in 0..3 {
            let (mut s, _) = open(&mut flash, &mut arena, &mut env);
            if round == 0 {
                ids.push(run(s.add(class, b"\x01first", &mut env)).unwrap());
                run(s.put(high, class, b"\x01high", &mut env)).unwrap();
            }
            for _ in 0..3 {
                ids.push(run(s.add(class, b"\x01new", &mut env)).unwrap());
            }
            let other = ids[0];
            ids.push(run(s.add_linked(class, b"\x01linked", other, b"\x01to it", &mut env)).unwrap());
            if round == 1 {
                run(s.delete(high, &mut env)).unwrap();
                run(s.purge(s.change())).unwrap();
            }
            while run(s.tidy()).unwrap() {}
        }
        assert!(ids.iter().all(|id| id >> 24 == 1 && id & 0xff_ffff < LAST_IN_RANGE && *id != high), "{ids:x?}");
        assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), ids.len(), "{high:x}: {ids:x?}");
    }
}

/// The range is through: numbers that are free again are given out, and one
/// that is in use never.
#[test]
fn a_range_that_is_used_up() {
    let class = Class::new(Kind::NOTE);
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let (mut s, _) = open(&mut flash, &mut arena, &mut env);
    let last = FIRST_ID + LAST_IN_RANGE - 1;
    for id in [FIRST_ID, FIRST_ID + 2, last] {
        run(s.put(id, class, b"\x01", &mut env)).unwrap();
    }
    let ids = [0; 3].map(|_| run(s.add(class, b"\x01new", &mut env)).unwrap());
    assert_eq!(ids, [FIRST_ID + 1, FIRST_ID + 3, FIRST_ID + 4]);
}

/// All that a store shows of its records: contents, where, private or not.
fn all_of(s: &mut S) -> Vec<(u32, bool, bool, Vec<u8>)> {
    let ids: Vec<Listed> = (0..).map_while(|i| s.nth(i)).filter(|l| l.record && (!l.deleted || l.trashed)).collect();
    let mut b = vec![0; MAX_CONTENT];
    let mut all: Vec<_> = ids
        .iter()
        .map(|l| {
            let r = if l.trashed { run(s.read_trash(l.id, &mut b)) } else { run(s.read(l.id, &mut b)) };
            (l.id, l.trashed, l.private, r.unwrap().1.to_vec())
        })
        .collect();
    all.sort();
    all
}

/// What another version replaces lies in the trash, whole and sealed, whenever
/// the power goes, and comes back as private as it was.
#[test]
fn what_is_replaced_goes_to_the_trash() {
    let text = |c: u8, n: usize| (0..n).map(|i| if i == 0 { 1 } else { c + (i / 97 % 20) as u8 }).collect::<Vec<u8>>();
    for (len, private) in [(30, false), (30, true), (950, true), (957, false), (20_000, true), (MAX_CONTENT, false)] {
        let class = Class { private, ..Class::new(Kind::NOTE) };
        let (old, new) = (text(b'a', len), text(b'A', len / 2 + 3));
        let (mut flash, mut arena, mut env) = (formatted(40), small(), TestEnv::new());
        let id = {
            let (mut s, _) = open(&mut flash, &mut arena, &mut env);
            run(s.add(class, &old, &mut env)).unwrap()
        };
        let mut cuts = 0;
        for cut in 1.. {
            let mut f = flash.clone();
            f.cut = Some((f.steps + cut, Tear::Scattered));
            let done = {
                let (mut s, _) = open(&mut f, &mut arena, &mut env);
                run(s.replace(id, Class::new(Kind::NOTE), &new, true, 0, &mut env)).is_ok()
            };
            f.power_on();
            let (mut s, _) = open(&mut f, &mut arena, &mut env);
            let all = all_of(&mut s);
            let there = all.iter().find(|r| r.0 == id).unwrap();
            let kept: Vec<_> = all.iter().filter(|r| r.0 != id).collect();
            if there.3 == new {
                assert_eq!((kept.len(), kept[0].1, kept[0].2, &kept[0].3), (1, true, true, &old), "{len} {cut}");
                assert_eq!(run(s.meta(kept[0].0)).unwrap().was_open, !private);
            } else {
                assert!(there.3 == old && !done && kept.len() <= 1, "{len} {cut}");
            }
            if done {
                // It comes back as a record of its own, and can be deleted for good.
                let copy = kept[0].0;
                run(s.restore(copy, &mut env)).unwrap();
                let mut b = vec![0; MAX_CONTENT];
                let (m, is) = run(s.read(copy, &mut b)).unwrap();
                assert_eq!((m.private, is), (private, &old[..]));
                run(s.trash(copy, &[], &mut env)).unwrap();
                while run(s.empty_trash(u32::MAX, &mut env)).unwrap() {}
                assert_eq!(all_of(&mut s).len(), 1);
                break;
            }
            cuts += 1;
        }
        assert!(cuts > 1, "{cuts}");
    }
}

#[test]
fn replacing_takes_nothing_out_of_the_trash() {
    let class = Class::new(Kind::NOTE);
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let (mut s, _) = open(&mut flash, &mut arena, &mut env);
    let id = run(s.add(class, &[1; 900], &mut env)).unwrap();
    let gone = run(s.add(class, &[2; 900], &mut env)).unwrap();
    run(s.trash(gone, &[], &mut env)).unwrap();
    // The same contents, or not wanted: no copy.
    run(s.replace(id, Class { category: 3, ..class }, &[1; 900], true, 0, &mut env)).unwrap();
    run(s.replace(id, class, &[3; 900], false, 0, &mut env)).unwrap();
    assert_eq!(s.trash_size().records, 1);
    // One in the trash that is brought back with other contents is kept too.
    run(s.replace(gone, class, &[4; 900], true, 0, &mut env)).unwrap();
    assert_eq!((s.trash_size().records, all_of(&mut s).len()), (1, 3));
    while s.fits(Room::of(class, &[5; 900])).is_ok() {
        run(s.add(class, &[5; 900], &mut env)).unwrap();
    }
    let before = all_of(&mut s);
    assert!(matches!(run(s.replace(id, class, &[6; 900], true, 0, &mut env)), Err(Error::Full(_))));
    assert_eq!((all_of(&mut s), s.dropped_so_far()), (before, 0));
}

/// The computer says when a record was changed, not since when the old version
/// lies in the trash.
#[test]
fn an_old_date_does_not_empty_the_trash() {
    let class = Class::new(Kind::NOTE);
    for (modified, is) in [(0, 0), (1, 1), (1_700_000_000, 1_700_000_000), (u32::MAX, 0)] {
        let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
        let (mut s, _) = open(&mut flash, &mut arena, &mut env);
        let id = run(s.add(class, &[1; 900], &mut env)).unwrap();
        let now = env.0;
        run(s.replace(id, class, &[2; 900], true, modified, &mut env)).unwrap();
        let m = run(s.meta(id)).unwrap();
        assert!(m.modified == is || (is == 0 && m.modified >= now && m.modified < now + 100), "{modified} {m:?}");
        let copy = all_of(&mut s).into_iter().find(|r| r.1).unwrap().0;
        let since = run(s.meta(copy)).unwrap().trashed.unwrap();
        assert!((now..now + 100).contains(&since), "{modified}: {since}");
        // The sweep of the same day.
        while run(s.empty_trash(now, &mut env)).unwrap() {}
        assert_eq!(s.trash_size().records, 1, "{modified}");
    }
}

/// Neither version is left open if one of them is private.
#[test]
fn what_is_replaced_by_something_private_is_sealed() {
    for len in [30, 940, 957, 20_000] {
        let old: Vec<u8> = b"\x01quokka ".iter().copied().cycle().take(len).collect();
        let (mut flash, mut arena, mut env) = (formatted(40), small(), TestEnv::new());
        {
            let (mut s, _) = open(&mut flash, &mut arena, &mut env);
            let id = run(s.add(Class::new(Kind::NOTE), &old, &mut env)).unwrap();
            let secret = Class { private: true, ..Class::new(Kind::NOTE) };
            let left = s.room();
            run(s.replace(id, secret, b"\x01new", true, 0, &mut env)).unwrap();
            let took = left.bytes + Room::of(Class::new(Kind::NOTE), &old).bytes - s.room().bytes;
            let all = all_of(&mut s);
            assert_eq!((all.len(), all.iter().all(|r| r.2)), (2, true), "{len}");
            assert_eq!(all.iter().find(|r| r.1).unwrap().3, old);
            assert!(took <= room_for_copy(Class::new(Kind::NOTE), &old).bytes + 100, "{len} {took}");
            while run(s.wipe()).unwrap() {}
            assert_eq!(s.remains(), Remains::Gone);
        }
        assert_eq!(seen(&flash, "quokka"), 0, "{len}");
    }
}

/// A copy that was made while its record was public is not readable after the
/// owner has made that private, and comes back as private as the record is then.
#[test]
fn copies_follow_their_record() {
    let open_note = Class { category: 3, ..Class::new(Kind::NOTE) };
    let secret = Class { private: true, ..open_note };
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Then {
        Nothing,
        Closed,
        ClosedAndTrashed,
        ClosedAndDeleted,
        ClosedAndOpened,
        Trashed,
        Deleted,
    }
    use Then::*;
    for then in [Nothing, Closed, ClosedAndTrashed, ClosedAndDeleted, ClosedAndOpened, Trashed, Deleted] {
        for len in [30, 940, 957, 20_000] {
            let old: Vec<u8> = b"\x01quokka ".iter().copied().cycle().take(len).collect();
            let (mut flash, mut arena, mut env) = (formatted(40), small(), TestEnv::new());
            let (id, copy) = {
                let (mut s, _) = open(&mut flash, &mut arena, &mut env);
                let id = run(s.add(open_note, &old, &mut env)).unwrap();
                run(s.replace(id, open_note, b"\x01new", true, 0, &mut env)).unwrap();
                let copy = all_of(&mut s).into_iter().find(|r| r.1).unwrap().0;
                if ![Nothing, Trashed, Deleted].contains(&then) {
                    run(s.put(id, secret, b"\x01new", &mut env)).unwrap();
                }
                match then {
                    ClosedAndTrashed | Trashed => run(s.trash(id, &[], &mut env)).unwrap(),
                    ClosedAndDeleted | Deleted => run(s.delete(id, &mut env)).unwrap(),
                    ClosedAndOpened => run(s.put(id, open_note, b"\x01new", &mut env)).unwrap(),
                    _ => {}
                }
                while run(s.wipe()).unwrap() {}
                assert_eq!(s.remains(), Remains::Gone);
                (id, copy)
            };
            // Old versions of what is public may lie anywhere.
            let clean = ![Nothing, ClosedAndOpened, Trashed].contains(&then);
            if clean {
                assert_eq!(seen(&flash, "quokka"), 0, "{then:?} {len}");
            }
            let (mut s, _) = open(&mut flash, &mut arena, &mut env);
            let private = [Closed, ClosedAndTrashed, ClosedAndDeleted].contains(&then);
            assert_eq!(run(s.comes_back_private(copy)), Ok(private), "{then:?}");
            let was = run(s.meta(copy)).unwrap();
            assert_eq!((was.private, was.was_open, was.deleted), (true, true, false));
            // Without a clock it gets its date later.
            s.lock();
            assert_eq!(run(s.restore(copy, &mut env)), Err(Error::Locked));
            run(s.unlock(&KEY, &mut env)).unwrap();
            run(s.restore(copy, &mut env)).unwrap();
            let is = run(s.meta(copy)).unwrap();
            assert_eq!(is, Meta { private, trashed: None, was_open: false, change: is.change, ..was }, "{then:?}");
            assert!(is.change > was.change);
            assert_eq!(run(s.read(copy, &mut vec![0; MAX_CONTENT])).unwrap().1, old);
            while run(s.wipe()).unwrap() {}
            drop(s);
            // Neither is anything left of it after the owner has thrown it away.
            let (mut s, r) = open(&mut flash, &mut arena, &mut env);
            assert_eq!((r.lost_parts, r.damaged_sectors), (0, 0));
            assert_eq!(run(s.read(copy, &mut vec![0; MAX_CONTENT])).unwrap().1, old);
            assert!(run(s.meta(id)).is_ok());
            run(s.delete(copy, &mut env)).unwrap();
            while run(s.wipe()).unwrap() {}
            assert!(!clean || seen(s.flash(), "quokka") == 0, "{then:?} {len}");
        }
    }
}

/// The mark of a deleted copy does not say that there was something private.
#[test]
fn a_copy_leaves_an_open_mark() {
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let (mut s, _) = open(&mut flash, &mut arena, &mut env);
    for private in [false, true] {
        let class = Class { private, ..Class::new(Kind::NOTE) };
        let id = run(s.add(class, b"\x01old", &mut env)).unwrap();
        run(s.replace(id, class, b"\x01newer", true, 0, &mut NoClock)).unwrap();
        let copy = all_of(&mut s).into_iter().find(|r| r.1).unwrap().0;
        // Thrown away without a clock; it gets its time, and stays what it is.
        assert_eq!(run(s.meta(copy)).unwrap().trashed, Some(0));
        while run(s.empty_trash(env.0 - 30 * 86_400, &mut env)).unwrap() {}
        let m = run(s.meta(copy)).unwrap();
        assert!(m.trashed.unwrap() > 0 && m.was_open != private);
        // A copy of a copy is one of the same record.
        run(s.replace(copy, Class { private: true, ..class }, b"\x01other", true, 0, &mut env)).unwrap();
        let second = all_of(&mut s).into_iter().find(|r| r.1).unwrap();
        assert_eq!((run(s.comes_back_private(second.0)), &second.3[..]), (Ok(private), &b"\x01old"[..]));
        while run(s.empty_trash(u32::MAX, &mut env)).unwrap() {}
        let m = run(s.meta(second.0)).unwrap();
        assert_eq!((m.deleted, m.private), (true, private));
    }
}

/// A contact that comes back is found by its name.
#[test]
fn a_copy_of_a_contact_comes_back() {
    let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
    let (mut s, _) = open(&mut flash, &mut arena, &mut env);
    let (class, mut b) = (Class::new(Kind::CONTACT), [0; 200]);
    let mut text = |family| Contact { family, ..Contact::default() }.encode(&mut b).unwrap().to_vec();
    let id = run(s.add(class, &text("Wombat"), &mut env)).unwrap();
    run(s.replace(id, class, &text("Quokka"), true, 0, &mut env)).unwrap();
    let copy = all_of(&mut s).into_iter().find(|r| r.1).unwrap().0;
    assert_eq!(s.count_of(Kind::CONTACT), 1);
    run(s.restore(copy, &mut env)).unwrap();
    assert_eq!((s.count_of(Kind::CONTACT), s.index.name(s.index.head(copy).unwrap())), (2, &b"wombat"[..]));
}

/// Bringing a copy back happens as a whole or not at all, and if not, no
/// open text of it stays.
#[test]
fn a_copy_comes_back_whole() {
    let class = Class::new(Kind::NOTE);
    for len in [30, 5000] {
        let old: Vec<u8> = b"\x01quokka ".iter().copied().cycle().take(len).collect();
        let (mut flash, mut arena, mut env) = (formatted(16), small(), TestEnv::new());
        let copy = {
            let (mut s, _) = open(&mut flash, &mut arena, &mut env);
            let id = run(s.add(class, &old, &mut env)).unwrap();
            run(s.replace(id, class, b"\x01new", true, 0, &mut env)).unwrap();
            run(s.delete(id, &mut env)).unwrap();
            while run(s.wipe()).unwrap() {}
            all_of(&mut s).into_iter().find(|r| r.1).unwrap().0
        };
        assert_eq!(seen(&flash, "quokka"), 0);
        let (mut cuts, mut done) = (0, false);
        while !done {
            for tear in TEARS {
                let mut f = flash.clone();
                {
                    let (mut s, _) = open(&mut f, &mut arena, &mut env);
                    let steps = s.flash().steps;
                    s.flash_mut().cut = Some((steps + 1 + cuts, tear));
                    done = run(s.restore(copy, &mut env)).is_ok();
                }
                f.power_on();
                let (mut s, _) = open(&mut f, &mut arena, &mut env);
                let all = all_of(&mut s);
                assert_eq!((all.len(), &all[0].3), (1, &old), "{len} {cuts} {tear:?}");
                while run(s.wipe()).unwrap() {}
                assert!(!(done && all[0].1));
                assert_eq!(all[0].1, seen(s.flash(), "quokka") == 0, "{len} {cuts} {tear:?}");
            }
            cuts += 1;
        }
        assert!(cuts > len as u64 / 1000, "{cuts}");
    }
}

/// If it cannot be kept, it is not replaced either.
#[test]
fn what_cannot_be_kept_stays() {
    let (class, mut b) = (Class::new(Kind::NOTE), vec![0; MAX_CONTENT]);
    let old: Vec<u8> = (0..20_000).map(|i| if i == 0 { 1 } else { b'a' + (i / 97 % 20) as u8 }).collect();
    for trashed in [false, true] {
        let (mut flash, mut arena, mut env) = (formatted(40), small(), TestEnv::new());
        let id = {
            let (mut s, _) = open(&mut flash, &mut arena, &mut env);
            let id = run(s.add(class, &old, &mut env)).unwrap();
            if trashed {
                run(s.trash(id, &[], &mut env)).unwrap();
            }
            id
        };
        // In the last part.
        let at = flash.data.windows(200).rposition(|w| w == &old[19_700..19_900]).unwrap();
        flash.data[at] ^= 1;
        flash.damaged = true;
        let (mut s, _) = open(&mut flash, &mut arena, &mut env);
        let r = run(s.replace(id, class, b"\x01new", true, 0, &mut env));
        if trashed {
            assert_eq!((r, run(s.read(id, &mut b)).unwrap().1), (Ok(()), &b"\x01new"[..]));
        } else {
            assert_eq!((r, s.trash_size().records), (Err(Error::Damaged), 0));
            // Without that promise.
            run(s.replace(id, class, b"\x01new", false, 0, &mut env)).unwrap();
        }
    }
}
