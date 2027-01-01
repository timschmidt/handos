//! The code of the lock, the recovery code and the count of wrong tries.
use crate::chip::{Area, Chip};
use crate::flash::run;
use crate::{Dice, Medium, Store, Truth};
use hand_vault::kdf::Cost;
use hand_vault::keys::Keys;
use hand_vault::lock::{Lock, NewCode, RecoveryCode, Style};
use hand_vault::{Block, Error, NoRandom, Random};

const COST: Cost = Cost { kib: 8, passes: 1 };
const CODES: [&str; 4] = ["", "1234", "97531", "a longer phrase"];
/// Every wait is over by then.
const LATE: u64 = 1 << 40;

impl Random for Dice {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), NoRandom> {
        out.fill_with(|| self.next() as u8);
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    /// Its place in [`CODES`].
    code: usize,
    recovery: Option<String>,
    failures: u32,
    /// What everything sealed hangs on.
    key: [u8; 32],
}

#[derive(Default)]
pub struct Codes {
    /// All that were ever shown.
    papers: Vec<String>,
    memory: Vec<Block>,
}

impl Codes {
    fn set_to(&mut self, code: usize, dice: &mut Dice) -> NewCode {
        let style = if CODES[code].is_empty() { Style::Off } else { Style::Passphrase };
        let mut c = NewCode::new(style, COST, dice).expect("dice never fail");
        c.derive(CODES[code].as_bytes(), b"", &mut self.memory).expect("a good code");
        c
    }

    fn typed(paper: &str) -> RecoveryCode {
        let mut c = RecoveryCode::new();
        c.read(paper).expect("as it was written");
        c
    }

    /// The key that a code opens, if it is the right one.
    fn open(&mut self, lock: &mut Lock<Area>, code: usize, now: u64) -> Result<[u8; 32], Error> {
        let mut a = run(lock.begin(now))?;
        a.derive(CODES[code].as_bytes(), b"", &mut self.memory)?;
        let mut keys = Keys::new();
        run(lock.unlock(&mut a, now, &mut keys))?;
        keys.records().copied()
    }
}

impl Store for Codes {
    type Medium = Chip;
    type State = State;

    fn begin(dice: &mut Dice) -> (Self, Chip, State) {
        let (chip, mut s) = (Chip::new(4), Self { papers: Vec::new(), memory: vec![Block::new(); 8] });
        let (mut keys, mut code) = (Keys::new(), s.set_to(1, dice));
        run(Lock::create(chip.whole(), &mut code, dice, 0, &mut keys)).expect("a good chip");
        let key = *keys.records().expect("it is open");
        (s, chip, State { code: 1, recovery: None, failures: 0, key })
    }

    fn work(&mut self, m: &Chip, dice: &mut Dice, truth: &mut Truth<State>) {
        let Ok(mut lock) = run(Lock::mount(m.whole(), 0)) else { return };
        for i in 1..=3 {
            let (now, was) = (LATE * i, truth.sure.clone());
            let (what, new) = (dice.below(7), dice.below(CODES.len()));
            // With the recovery code nothing is counted.
            if let (0, Some(paper)) = (what, &was.recovery) {
                let next = State { code: new, ..was.clone() };
                truth.begins(next.clone());
                let (mut code, mut keys) = (self.set_to(new, dice), Keys::new());
                let done = run(lock.recover(&Self::typed(paper), &mut code, dice, now, &mut keys));
                if truth.one(State { failures: 0, ..next }, done).is_none() || m.is_off() {
                    return;
                }
                continue;
            }
            // Any other begins with a try that counts until it was the right one.
            let counts = u32::from(was.code != 0);
            let tried = State { failures: was.failures + counts, ..was.clone() };
            let begun = run(lock.begin(now));
            let Some(mut a) = truth.one(tried, begun) else { return };
            let typed = if what == 1 { "not this one" } else { CODES[was.code] };
            a.derive(typed.as_bytes(), b"", &mut self.memory).expect("a good cost");
            if what == 1 && counts == 1 {
                assert!(matches!(run(lock.unlock(&mut a, now, &mut Keys::new())), Err(Error::Wrong(_))));
                continue;
            }
            let mut next = State { failures: 0, ..was };
            truth.begins(next.clone());
            let done = match what {
                0..3 => run(lock.unlock(&mut a, now, &mut Keys::new())),
                3 | 4 => {
                    next.code = new;
                    let mut code = self.set_to(new, dice);
                    run(lock.change(&mut a, &mut code, dice, now))
                }
                5 => {
                    let (mut code, mut b) = (RecoveryCode::new(), [0; 34]);
                    let (new, mut also) = (dice.below(2) * new, None);
                    if new != 0 {
                        also = Some(self.set_to(new, dice));
                    }
                    let draft = run(lock.draft(&mut a, also.as_mut(), &mut code, dice, now));
                    if draft.is_ok() {
                        // The owner has it on paper, and says so.
                        let paper = code.write(&mut b).to_owned();
                        next.code = if new == 0 { next.code } else { new };
                        next.recovery = Some(paper.clone());
                        if !self.papers.contains(&paper) {
                            self.papers.push(paper);
                        }
                    }
                    draft.and_then(|d| run(lock.settle(&d)))
                }
                _ => {
                    next.recovery = None;
                    run(lock.remove_recovery(&mut a, now))
                }
            };
            if m.is_off() && done.is_ok() {
                // The wrong tries are forgotten in the flash, or not: whoever has the right code gets in all the same.
                truth.begins(next);
                return;
            }
            if truth.one(next, done).is_none() {
                return;
            }
        }
    }

    fn read(&mut self, m: &Chip) -> Result<State, String> {
        let lock = run(Lock::mount(m.whole(), 0)).map_err(|e| format!("{e:?}"))?;
        let failures = lock.failures();
        // What opens it is tried on a copy, since each try is written down.
        let copy = m.copy();
        copy.power_on();
        let mut lock = run(Lock::mount(copy.whole(), 0)).map_err(|e| format!("{e:?}"))?;
        let backup = lock.backup();
        let mut found = None;
        for code in 0..CODES.len() {
            if (lock.style() == Style::Off) != (code == 0) {
                continue;
            }
            if let Ok(key) = self.open(&mut lock, code, LATE * (1 + code as u64)) {
                found = Some((code, key));
            }
        }
        let (code, key) = found.ok_or("no code opens it")?;
        let recovery = match backup {
            None => None,
            Some(b) => {
                let opens = |paper: &&String| {
                    let (mut keys, mut dice) = (Keys::new(), Dice(1));
                    let mut off = NewCode::new(Style::Off, COST, &mut dice).expect("dice never fail");
                    let (new, paper) = (Chip::new(4).whole(), Self::typed(paper));
                    let done = run(Lock::restore(new, &b, &paper, &mut off, &mut dice, 0, &mut keys));
                    done.is_ok() && keys.records() == Ok(&key)
                };
                Some(self.papers.iter().rev().find(opens).ok_or("no paper opens it")?.clone())
            }
        };
        Ok(State { code, recovery, failures, key })
    }

    fn fits(&self, now: &State, truth: &Truth<State>) -> bool {
        // An entry that was cut short counts as a wrong try, whatever it was to be.
        let torn = |s: &State| State { failures: s.failures + 1, ..s.clone() } == *now;
        *now == truth.sure
            || truth.maybe.contains(now)
            || !truth.maybe.is_empty() && (torn(&truth.sure) || truth.maybe.iter().any(torn))
    }
}
