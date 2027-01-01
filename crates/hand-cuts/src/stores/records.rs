//! The records of the organiser, open and private ones, with the trash. `hand-pim`'s own tests cut more kinds of
//! work; here it is counted with the others.
use crate::chip::{Area, Chip};
use crate::flash::{Small, TestEnv, run};
use crate::{Dice, Medium, Sum, Truth};
use hand_pim::record::Kind;
use hand_pim::store::{Arena, Class, Error, MAX_CONTENT, Store, Work};
use std::collections::BTreeMap;

const KEY: [u8; 32] = [7; 32];
const SECTORS: usize = 12;

/// Each with its class, whether it is in the trash, and its content.
type All = BTreeMap<u32, (u8, bool, bool, Sum)>;

pub struct Records {
    arena: Box<Small>,
    env: TestEnv,
}

fn new(dice: &mut Dice) -> Vec<u8> {
    // The first byte is the version of a record, and a long one has parts.
    let n = [30, 200, 3000][dice.below(3)];
    let mut v: Vec<u8> = (0..1 + dice.below(n)).map(|_| dice.next() as u8 | 0x80).collect();
    v[0] = 1;
    v
}

impl Records {
    fn open<'s>(&'s mut self, chip: &Chip) -> Result<(Store<'s, Area>, &'s mut TestEnv), Error> {
        let (mut s, r) = run(Store::mount(chip.whole(), self.arena.memory(), 1))?;
        assert!(chip.is_off() || r.lost_parts == 0, "{r:?}");
        run(s.unlock(&KEY, &mut self.env))?;
        Ok((s, &mut self.env))
    }
}

impl crate::Store for Records {
    type Medium = Chip;
    type State = All;

    fn begin(dice: &mut Dice) -> (Self, Chip, All) {
        let chip = Chip::new(SECTORS);
        run(Store::format(&mut chip.whole(), &mut Box::new(Work::NEW))).expect("an empty chip");
        let mut s = Self { arena: Box::new(Arena::new()), env: TestEnv::new() };
        let mut truth = Truth::new(All::new());
        for _ in 0..30 {
            s.work(&chip, dice, &mut truth);
        }
        (s, chip, truth.sure)
    }

    fn work(&mut self, m: &Chip, dice: &mut Dice, truth: &mut Truth<All>) {
        let Ok((mut s, env)) = self.open(m) else { return };
        for _ in 0..4 {
            let mut next = truth.sure.clone();
            let size: usize = next.values().map(|v| v.3.0).sum();
            let pick = |dice: &mut Dice, trashed: bool| {
                let ids: Vec<u32> = truth.sure.iter().filter(|v| v.1.2 == trashed).map(|v| *v.0).collect();
                ids.get(dice.below(ids.len())).copied()
            };
            let (what, live, trashed) = (dice.below(10), pick(dice, false), pick(dice, true));
            let full = size > 14_000 || next.len() > 40;
            let done = match (what, live, trashed) {
                (_, Some(id), _) if full => {
                    next.remove(&id);
                    run(s.delete(id, env))
                }
                (0..3, Some(id), _) => {
                    let (content, old) = (new(dice), next[&id].clone());
                    next.insert(id, (old.0, old.1, false, Sum::of(&content)));
                    let class = Class { kind: Kind::NOTE, category: old.0, private: old.1 };
                    run(s.put(id, class, &content, env))
                }
                (3, Some(id), _) => {
                    next.remove(&id);
                    run(s.delete(id, env))
                }
                (4 | 5, Some(id), _) => {
                    next.entry(id).and_modify(|v| v.2 = true);
                    run(s.trash(id, &[], env))
                }
                (6, _, Some(id)) => {
                    next.entry(id).and_modify(|v| v.2 = false);
                    run(s.restore(id, env))
                }
                (7, ..) => run(s.tidy()).and_then(|_| run(s.wipe())).map(drop),
                _ => {
                    let (content, private) = (new(dice), dice.below(2) == 0);
                    let class = Class { kind: Kind::NOTE, category: 0, private };
                    // The next number is not known before, and not needed if the power goes.
                    let free = next.keys().next_back().copied();
                    let done = run(s.add(class, &content, env));
                    let id = done.as_ref().copied().unwrap_or(u32::MAX);
                    assert!(free.is_none_or(|f| id > f), "{id} was given before");
                    next.insert(id, (0, private, false, Sum::of(&content)));
                    done.map(drop)
                }
            };
            if truth.one(next, done).is_none() || m.is_off() {
                return;
            }
        }
    }

    fn read(&mut self, m: &Chip) -> Result<All, String> {
        let (mut s, _) = self.open(m).map_err(|e| format!("{e:?}"))?;
        let (mut all, mut buf) = (All::new(), vec![0; MAX_CONTENT]);
        for l in (0..).map_while(|n| s.nth(n)).collect::<Vec<_>>() {
            if !l.record || (l.deleted && !l.trashed) {
                continue;
            }
            let got = if l.trashed { run(s.read_trash(l.id, &mut buf)) } else { run(s.read(l.id, &mut buf)) };
            let (meta, content) = got.map_err(|e| format!("{}: {e:?}", l.id))?;
            all.insert(l.id, (meta.category, l.private, l.trashed, Sum::of(content)));
        }
        Ok(all)
    }

    fn fits(&self, now: &All, truth: &Truth<All>) -> bool {
        // A new one that nobody heard of has a number that the work could not say.
        let same = |s: &All| {
            let mut s = s.clone();
            if let Some(new) = s.remove(&u32::MAX) {
                let id = now.keys().copied().find(|id| !s.contains_key(id));
                s.extend(id.map(|id| (id, new)));
            }
            s == *now
        };
        *now == truth.sure || truth.maybe.iter().any(same)
    }
}
