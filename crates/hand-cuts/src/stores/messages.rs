//! Conversations and messages, with what has to go for new ones.
use crate::chip::{Area, Chip};
use crate::flash::{Small, TestEnv, run};
use crate::{Dice, Medium, Store, Sum, Truth};
use hand_pim::messages::{Author, Chat, Delivery, Form, Keep, Message, Messages};
use hand_pim::record::Kind;
use hand_pim::store::{Arena, Error, MAX_CONTENT, Work};
use std::collections::BTreeMap;

const SECTORS: usize = 20;
const NEW: u32 = u32::MAX;
const IN_ONE_CHAT: usize = 8;

/// A conversation: its name, what was read, and its messages with their contents and whether they wait or have arrived.
type One = (Sum, u32, BTreeMap<u32, (Sum, u8)>);
type All = BTreeMap<u32, One>;

pub struct Chats {
    arena: Box<Small>,
    env: TestEnv,
}

const STATES: [Option<Delivery<'static>>; 4] =
    [None, Some(Delivery::Waiting), Some(Delivery::Sent), Some(Delivery::Delivered)];

impl Chats {
    fn open<'s>(&'s mut self, chip: &Chip) -> Result<(Messages<'s, Area>, &'s mut TestEnv), Error> {
        let keep = Keep { messages: 1000, in_one_chat: IN_ONE_CHAT as u32, ..Keep::default() };
        let (mut m, r) = run(Messages::mount(chip.whole(), self.arena.memory(), keep))?;
        assert!(chip.is_off() || r.lost_parts == 0, "{r:?}");
        run(m.open(&[3; 32], &mut self.env))?;
        // As the system does after each start.
        while run(m.delete_on(&mut self.env))? {}
        Ok((m, &mut self.env))
    }
}

fn text(dice: &mut Dice) -> String {
    let n = [12, 120, 1200][dice.below(8).min(2)];
    (0..1 + dice.below(n)).map(|_| char::from(b'a' + dice.below(26) as u8)).collect()
}

/// Of a message: its words and its picture.
fn sum(m: &Message<'_>) -> Sum {
    Sum::of(format!("{}{:?}", m.text, m.picture))
}

impl Store for Chats {
    type Medium = Chip;
    type State = All;

    fn begin(dice: &mut Dice) -> (Self, Chip, All) {
        let chip = Chip::new(SECTORS);
        run(hand_pim::store::Store::format(&mut chip.whole(), &mut Box::new(Work::NEW))).expect("an empty chip");
        let mut s = Self { arena: Box::new(Arena::new()), env: TestEnv::new() };
        let mut truth = Truth::new(All::new());
        for _ in 0..40 {
            s.work(&chip, dice, &mut truth);
        }
        (s, chip, truth.sure)
    }

    fn work(&mut self, m: &Chip, dice: &mut Dice, truth: &mut Truth<All>) {
        let Ok((mut s, env)) = self.open(m) else { return };
        let mut b = vec![0; 2 * MAX_CONTENT];
        for _ in 0..3 {
            let mut next = truth.sure.clone();
            let chats: Vec<u32> = next.keys().copied().collect();
            let chat = chats.get(dice.below(chats.len())).copied();
            let message = chat.and_then(|c| {
                let ids: Vec<u32> = next[&c].2.keys().copied().collect();
                ids.get(dice.below(ids.len())).map(|m| (c, *m))
            });
            let done = match (dice.below(12), chat, message) {
                (0, Some(c), _) if chats.len() > 3 => {
                    next.remove(&c);
                    // The conversation goes first, and the rest of it also after a restart.
                    let done = run(s.start_delete(c, env));
                    if truth.one(next.clone(), done).is_none() {
                        return;
                    }
                    loop {
                        match run(s.delete_on(env)) {
                            Ok(true) => {}
                            done => break done.map(drop),
                        }
                    }
                }
                (1, _, Some((c, id))) => {
                    next.entry(c).and_modify(|v| _ = v.2.remove(&id));
                    run(s.delete(id, env))
                }
                (2 | 3, _, Some((c, id))) => {
                    let to = 1 + dice.below(3);
                    next.entry(c).and_modify(|v| _ = v.2.entry(id).and_modify(|m| m.1 = to as u8));
                    run(s.set_delivery(id, STATES[to].expect("a state"), &mut b, env))
                }
                (4, _, Some((c, id))) => {
                    next.entry(c).and_modify(|v| v.1 = v.1.max(id));
                    run(s.mark_read(c, id, &mut b, env))
                }
                (5, ..) => run(s.tidy()).map(drop),
                (6.., Some(c), _) => {
                    let (text, state) = (text(dice), dice.below(4));
                    let picture = vec![text.len() as u8; [0, 0, 30, 1000][dice.below(4)]];
                    let author = if state == 0 { Author::Partner } else { Author::Me };
                    let (delivery, picture) = (STATES[state], &picture[..]);
                    let new = Message { chat: c, text: &text, picture, author, delivery, ..Message::default() };
                    let done = run(s.post(&new, &mut b, env));
                    let of = &mut next.get_mut(&c).expect("it was there").2;
                    of.insert(done.as_ref().copied().unwrap_or(NEW), (sum(&new), state as u8));
                    // It is there before an old one goes, and these go one by one.
                    loop {
                        truth.begins(next.clone());
                        let of = &mut next.get_mut(&c).expect("it was there").2;
                        if of.len() <= IN_ONE_CHAT {
                            break;
                        }
                        // What waits never goes, and the new one does not.
                        let new = of.keys().next_back().copied();
                        let Some(old) = of.iter().find(|m| m.1.1 != 1 && Some(*m.0) != new).map(|m| *m.0) else {
                            break;
                        };
                        of.remove(&old);
                    }
                    done.map(drop)
                }
                _ if chats.len() > 7 => Ok(()),
                _ => {
                    let name = text(dice);
                    let new =
                        Chat { form: Form::Person, address: &name.as_bytes()[..1], name: &name, ..Chat::default() };
                    let done = run(s.put_chat(None, &new, &mut b, env));
                    next.insert(done.as_ref().copied().unwrap_or(NEW), (Sum::of(&name), 0, BTreeMap::new()));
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
        let (mut all, mut of, mut b) = (All::new(), Vec::new(), vec![0; MAX_CONTENT]);
        for l in (0..).map_while(|n| s.store().nth(n)).filter(|l| l.record && !l.deleted).collect::<Vec<_>>() {
            let broken = |e: Error| format!("{}: {e:?}", l.id);
            if l.kind == Kind::CHAT {
                let c = run(s.chat(l.id, &mut b)).map_err(broken)?;
                all.insert(l.id, (Sum::of(c.name), c.read, BTreeMap::new()));
            } else {
                let m = run(s.message(l.id, &mut b)).map_err(broken)?;
                let state = STATES.iter().position(|d| *d == m.delivery).ok_or("another state")?;
                of.push((m.chat, l.id, sum(&m), state as u8));
            }
        }
        for (chat, id, text, state) in of {
            let c = all.get_mut(&chat).ok_or_else(|| format!("message {id} of no conversation"))?;
            c.2.insert(id, (text, state));
        }
        Ok(all)
    }

    fn fits(&self, now: &All, truth: &Truth<All>) -> bool {
        // What was new when the power went has a number that the work could not say.
        let same = |s: &All| {
            let mut s = s.clone();
            if let Some(new) = s.remove(&NEW) {
                s.extend(now.keys().find(|id| !truth.sure.contains_key(id)).map(|id| (*id, new)));
            }
            for (chat, c) in &mut s {
                if let (Some(new), Some(there)) = (c.2.remove(&NEW), now.get(chat)) {
                    let was = &truth.sure[chat].2;
                    c.2.extend(there.2.keys().find(|id| !was.contains_key(id)).map(|id| (*id, new)));
                }
            }
            s == *now
        };
        *now == truth.sure || truth.maybe.iter().any(same)
    }
}
