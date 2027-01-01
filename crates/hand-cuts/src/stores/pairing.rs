//! The computers that may sync. Both sides are the real ones, over a cable in memory.
use crate::chip::{Area, Chip};
use crate::flash::{Small, TestEnv, run};
use crate::testing::{Cable, Device, End, RECORDS_KEY, both, bytes, small};
use crate::{Dice, Medium as _, Truth};
use hand_pim::store::{Error, Store, Work};
use hand_sync::{Client, Key, Memory, Name, New, Partners, pair, serve};
use std::collections::{BTreeMap, HashMap};

const SECTORS: usize = 8;

/// Each by its computer, with its name and number, and how much it has seen.
type All = BTreeMap<u8, (String, u8, u32)>;

pub struct Computers {
    arena: Box<Small>,
    /// By the dice before it: what became of a session with the power on.
    plan: HashMap<u64, All>,
    /// The keys that the computers have got, also those that the device may not have stored.
    keys: HashMap<u8, Vec<Key>>,
    /// The power went while this one was paired: it may have to do that again, as nobody can tell it at the same
    /// moment as the flash.
    lost: Option<u8>,
}

fn open<'s>(arena: &'s mut Small, chip: &Chip) -> Result<Device<'s, Area>, Error> {
    let (store, _) = run(Store::mount(chip.whole(), arena.memory(), 1))?;
    let mut d = Device::around(store, TestEnv::new());
    run(d.store.unlock(&RECORDS_KEY, &mut d.env))?;
    Ok(d)
}

fn all(d: &mut Device<'_, Area>) -> Result<All, Error> {
    let p = run(Partners::load(&mut d.store))?;
    Ok(p.iter().map(|p| (p.computer[0], (p.name.as_str().to_owned(), p.replica, p.seen))).collect())
}

fn session<T>(d: &mut Device<'_, Area>, f: impl AsyncFnOnce(End) -> T) -> T {
    let cable = Cable::new(1 << 16);
    let (us, them) = cable.ends();
    both(&cable, f(us), serve(them, d, &mut Box::new(Memory::NEW))).0
}

fn me(n: u8) -> New {
    New { computer: [n; 16], name: Name::new(&format!("Computer {n}")), replica: 0 }
}

impl Computers {
    /// Opens a session with a key that the computer has got.
    fn visit(&self, d: &mut Device<'_, Area>, n: u8, dice: &mut Dice) -> bool {
        dice.next();
        self.keys.get(&n).into_iter().flatten().rev().any(|key| {
            // The same dice for each, as there may be more of them when this is done again.
            let mut dice = Dice(dice.0);
            session(d, async |end| {
                let mut m = Box::new(Memory::NEW);
                let (mut c, _) = Client::open(end, key, &me(n), false, &bytes(&mut dice), &mut m).await?;
                let seen = c.list(|_| {}).await?.change;
                c.finish(seen).await
            })
            .is_ok()
        })
    }
}

impl crate::Store for Computers {
    type Medium = Chip;
    type State = All;

    fn begin(_: &mut Dice) -> (Self, Chip, All) {
        let chip = Chip::new(SECTORS);
        run(Store::format(&mut chip.whole(), &mut Box::new(Work::NEW))).expect("an empty chip");
        (Self { arena: small(), plan: HashMap::new(), keys: HashMap::new(), lost: None }, chip, All::new())
    }

    fn work(&mut self, m: &Chip, dice: &mut Dice, truth: &mut Truth<All>) {
        let mut arena = std::mem::replace(&mut self.arena, small());
        let lost = self.lost.take();
        if let Ok(mut d) = open(&mut arena, m) {
            for _ in 0..4 {
                let (before, n) = (dice.0, 1 + dice.below(6) as u8);
                let known = truth.sure.contains_key(&n);
                let done = match dice.below(4) {
                    0 if known => run(Partners::remove(&mut d.store, &[n; 16], &mut d.env)).is_ok(),
                    1 | 2 if known => {
                        let done = self.visit(&mut d, n, dice);
                        assert!(done || m.is_off() || lost == Some(n), "computer {n} has no key that opens it");
                        true
                    }
                    _ => {
                        // There may be four already: then nothing changes.
                        let code = d.show_code();
                        let r = session(&mut d, async |end| {
                            pair(end, &code, &me(n), &bytes(dice), &mut Box::new(Memory::NEW)).await
                        });
                        d.pairing = None;
                        if let Ok(p) = r {
                            self.keys.entry(n).or_default().push(p.key);
                        }
                        self.lost = m.is_off().then_some(n);
                        true
                    }
                };
                if m.is_off() {
                    truth.maybe.extend(self.plan.get(&before).cloned());
                    break;
                }
                assert!(done, "computer {n}");
                truth.sure = all(&mut d).expect("the power is there");
                self.plan.insert(before, truth.sure.clone());
            }
        }
        self.arena = arena;
    }

    fn read(&mut self, m: &Chip) -> Result<All, String> {
        open(&mut self.arena, m).and_then(|mut d| all(&mut d)).map_err(|e| format!("{e:?}"))
    }
}
