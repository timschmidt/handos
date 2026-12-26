//! What to do about each record. Nothing is changed here.
//!
//! Both sides are compared with what they were at the end of the last sync.
//! One side changed: the other follows. Both: what can be put together is,
//! otherwise both versions are kept, the device's under the old name. A
//! change wins over a deletion.

use crate::convert::{Bad, Converter, Rec, exceptions, id_of, with_exceptions};
use crate::folder::{Files, Found, NAMELESS, NOTES, Scan};
use crate::state::{Based, Key, Next, State, Version};
use crate::trouble::Trouble;
use crate::world::{Maker, Numbers, World, foreign_name};
use hand_pim::record::Kind;
use hand_pim::store::{Class, FIRST_ID, LAST_IN_RANGE, category_id};
use hand_pim::sync::Digest;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum What {
    NewThere,
    /// The file does not say that it is private. It is taken for that, because
    /// it may be one that was and has lost its name too, or because it is a
    /// day of a private event. The file gets the line.
    NewPrivate,
    ChangedThere,
    /// The file closes a repeating event, and this is a day of it that does
    /// not say what it is. Said besides what else becomes of it.
    ClosedThere,
    /// Changed there, and not private any more.
    OpenThere,
    DeletedThere,
    NewHere,
    ChangedHere,
    DeletedHere,
    /// Changed on both sides, in ways that go together.
    Merged,
    /// Changed on both sides; there are two now.
    Both,
    /// Deleted on one side but changed on the other, so it stays.
    Back,
    /// The file does not say any more that it is private. It is, so the
    /// file gets that line back.
    StaysPrivate,
    /// The entry has more than a record can hold. Said besides what else
    /// becomes of it.
    Shortened,
    /// Left alone.
    Held(&'static str),
}

/// For the owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub what: What,
    pub kind: Kind,
    pub title: String,
}

/// What happens to one record.
#[derive(Debug, Default)]
pub struct Step {
    /// To be sent to the device, in place of the version with this counter.
    pub up: Option<(Rec, u32)>,
    /// To be written into the folder: `up`, or else the device's version.
    pub down: bool,
    pub delete_there: Option<u32>,
    pub delete_here: bool,
    /// Only if that record has got to the device.
    pub needs: Option<u32>,
    /// The entry of the folder.
    pub found: Option<usize>,
    /// The folder gets something else than it had, so it must not count as
    /// done when the device has it.
    pub merged: bool,
}

pub struct Plan {
    pub steps: BTreeMap<u32, Step>,
    pub lines: Vec<Line>,
    /// These stay as they are on both sides, and in the state.
    pub held: HashSet<u32>,
    /// Sent once more under the number that they had when the last sync broke
    /// off. If the device refuses one, it had arrived, and is closed by now.
    pub again: HashSet<u32>,
    /// Repeating events that are private from now on because the file says so,
    /// and their days with them.
    pub closing: HashSet<u32>,
    /// Which entry of the folder each record is.
    pub place: HashMap<u32, usize>,
    /// Which entries of the folder are private, whether they say so or not.
    pub private: Vec<bool>,
    pub maker: Maker,
    /// The files of notes that are to be written.
    pub new_notes: HashMap<String, u32>,
    /// The last number given to a new record.
    pub last: u32,
}

struct Names {
    /// For each kind, by its name without case.
    known: HashMap<(u8, String), u8>,
    used: HashSet<(u8, u8)>,
}

impl Names {
    fn new(w: &World) -> Self {
        let mut n = Names { known: HashMap::new(), used: HashSet::new() };
        for kind in [Kind::EVENT, Kind::CONTACT, Kind::TASK, Kind::NOTE] {
            for c in 1..=255 {
                let name = w.category(kind, c);
                if !name.is_empty() {
                    n.known.entry((kind.0, name.to_lowercase())).or_insert(c);
                    n.used.insert((kind.0, c));
                }
            }
        }
        n.used.extend(w.entries().map(|r| (r.class.kind.0, r.class.category)));
        n
    }

    /// The number of a category, and whether it is a new one. `None` if
    /// there is none left.
    fn number(&mut self, kind: Kind, name: &str) -> Option<(u8, bool)> {
        let key = (kind.0, name.trim().to_lowercase());
        if let Some(n) = self.known.get(&key) {
            return Some((*n, false));
        }
        let n = (1..=15).find(|n| !self.used.contains(&(kind.0, *n)))?;
        self.used.insert((kind.0, n));
        self.known.insert(key, n);
        Some((n, true))
    }
}

/// So much of a kind may be deleted without asking.
fn is_much(deleted: usize, of: usize) -> bool {
    deleted >= 10 && deleted * 2 > of
}

/// The entry's name and digest as they were seen with the last sync's zone.
pub type Seen = HashMap<(String, Option<usize>), (Key, u64)>;

pub struct Input<'a> {
    pub world: &'a World,
    pub files: &'a Files,
    pub scan: &'a Scan,
    pub before: &'a Seen,
    pub state: &'a mut State,
    pub replica: u8,
    pub now: u32,
    /// Many deletions are fine.
    pub delete: bool,
}

pub fn plan(i: Input<'_>, convert: Converter) -> Result<Plan, Trouble> {
    let Input { world: w, files, scan, before, state, replica, now, delete } = i;
    let salt = state.salt;
    // Everything private that the folder had at the last sync.
    let closed = |id: &u32, b: &Based| {
        let there = w.records.get(id).is_some_and(|r| r.class.private);
        b.is_private() || there || w.was_private.contains(id)
    };
    let closed = state.records.iter().filter(|(id, b)| closed(id, b));
    let closed: HashMap<Key, (u32, bool)> = closed.map(|(id, b)| (b.key.clone(), (*id, b.gone))).collect();
    // What was open then and is not shown now: the owner may have made it
    // private on the device since.
    let shown = |id: &u32| w.records.contains_key(id) || w.deleted.contains_key(id);
    let unseen = state.records.iter().filter(|(id, b)| w.left_out && b.base.is_some() && !shown(id));
    let unseen: Vec<(Key, (u32, bool))> = unseen.map(|(id, b)| (b.key.clone(), (*id, b.gone))).collect();
    // Under the numbers of an erased device there may be something else now.
    let mut others = HashSet::new();
    state.records.retain(|id, b| {
        let same = |v: &Version| w.records.get(id).is_none_or(|r| salt.is(v, r.digest()));
        let stays = b.agreed || b.base.as_ref().is_none_or(same);
        if !stays {
            others.insert(*id);
        }
        stays
    });
    let found = &scan.found;
    let old = |f: &Found| before.get(&(f.file.clone(), f.at)).cloned().unwrap_or((f.key.clone(), f.seen));
    let olds: Vec<(Key, u64)> = found.iter().map(old).collect();
    let mut p = Plan::empty(convert);
    p.last = state.last;
    for f in found.iter().filter(|f| f.kind() != Kind::NOTE) {
        p.maker.reserve(f.kind(), &f.key.uid);
    }
    if p.last == 0 && w.left_out {
        // Some of the device's records may have been made here, and nobody
        // knows any more under which numbers.
        p.last = now.wrapping_mul(0x9e37_79b9) % COPIES;
    }
    let ids = names(&mut p, w, found, &olds, state, replica, &others)?;

    // Open until now. Also if the closing of it was begun: its days may have
    // to be closed yet.
    let closes = |id: &u32| {
        let b = state.records.get(id);
        let begun = b.is_some_and(|b| {
            let up = |n: &Next| matches!(n, Next::Up(v) if v.rec.class.private);
            b.base.as_ref().is_some_and(|v| !v.rec.class.private) && b.next.iter().any(up)
        });
        begun || w.records.get(id).is_some_and(|r| !r.class.private)
    };
    let closing = ids.iter().zip(found).filter(|(_, f)| f.read.private && f.kind() == Kind::EVENT);
    p.closing = closing.filter_map(|(id, _)| *id).filter(closes).collect();

    // What the last sync had begun and done.
    for (id, b) in &mut state.records {
        if w.left_out && !w.records.contains_key(id) && !w.deleted.contains_key(id) {
            // Nobody can tell yet. What was open and new is sent again: if it
            // has arrived, the device does not take it a second time.
            let open = |n: &Next| matches!(n, Next::Up(v) if !v.rec.class.private);
            if b.base.is_none() && !b.next.is_empty() && b.next.iter().all(open) {
                p.again.insert(*id);
            }
            continue;
        }
        for n in std::mem::take(&mut b.next) {
            let done = match &n {
                // The number was a new one, so whatever is there came from here.
                Next::Up(_) if b.base.is_none() => w.records.contains_key(id),
                Next::Up(v) => w.records.get(id).is_some_and(|r| salt.is(v, r.digest())),
                Next::Down(v) => p.place.get(id).is_some_and(|i| salt.saw(v, olds[*i].1)),
            };
            let (Next::Up(v) | Next::Down(v)) = n;
            if done {
                (b.base, b.agreed) = (Some(v), true);
            }
        }
    }

    // What must be left alone.
    for h in &scan.held {
        let of = |k: &Key| k.kind == h.kind.0 && (k.uid == h.uid || k.uid == salt.name(&h.uid));
        let mut any: Vec<u32> = state.records.iter().filter(|(_, b)| of(&b.key)).map(|(id, _)| *id).collect();
        any.extend(id_of(&h.uid).filter(|id| w.records.contains_key(id)));
        p.held.extend(any);
        p.lines.push(Line { what: What::Held(h.why), kind: h.kind, title: held_title(h) });
    }
    p.lines.extend(scan.doubles.iter().map(|h| Line { what: What::Held(h.why), kind: h.kind, title: held_title(h) }));

    p.private = private_ones(&p, scan, w, state, &ids, &olds, &closed, &unseen);

    let mut names = Names::new(w);
    let zone_changed = !before.is_empty();
    let mut all: BTreeSet<u32> = w.entries().map(|r| r.id).collect();
    all.extend(state.records.keys());
    all.extend(p.place.keys());
    for id in all {
        if p.held.contains(&id) {
            continue;
        }
        let f = p.place.get(&id).map(|i| &found[*i]);
        let d = w.records.get(&id);
        let based = state.records.get(&id);
        let b = based.and_then(|b| b.base.as_ref());
        // With another pairing, something missing says nothing.
        let agreed = based.is_some_and(|b| b.agreed) && b.is_some();
        let old_seen = p.place.get(&id).map(|i| olds[*i].1);
        let f_changed = b.is_none_or(|b| old_seen.is_none_or(|s| !salt.saw(b, s)));
        let d_changed = match (b, d) {
            (Some(b), Some(d)) => !salt.is(b, d.digest()) || !salt.is_in(b, w.category(d.class.kind, d.class.category)),
            _ => true,
        };
        let kind = f.map(Found::kind).or(d.map(|d| d.class.kind)).unwrap_or(Kind::NOTE);
        let unseen = w.odd.contains(&id) || (d.is_none() && w.left_out && !w.deleted.contains_key(&id));
        // It may be there and not shown. A new one has a new number.
        let may_be_there =
            (based.is_some() && !p.again.contains(&id)) || f.is_some_and(|f| id_of(&f.read.uid) == Some(id));
        if unseen && may_be_there {
            p.held.insert(id);
            if f_changed || f.is_none() {
                let why = "the device does not show it now; perhaps it is private";
                let title = f.map(Found::title).or(b.map(Version::title)).unwrap_or_default();
                p.lines.push(Line { what: What::Held(why), kind, title });
            }
            continue;
        }
        let mut step = Step { found: p.place.get(&id).copied(), ..Step::default() };
        let like = d.or(b.map(|b| &b.rec));
        // What the file does not say any more is said again. The entry then
        // differs from what it was, so it counts only when it is written.
        let private = p.place.get(&id).is_some_and(|i| p.private[*i]);
        let unsaid = f.is_some_and(|f| !f.read.private && private);
        (step.down, step.merged) = (unsaid, unsaid);
        let follows = unsaid && d.is_some_and(|d| !d.class.private);
        let shut = |d: &Rec| Rec { class: Class { private: true, ..d.class }, ..d.clone() };
        let over = d.map(|d| d.change).or(w.deleted.get(&id).copied()).unwrap_or(0);
        let series = f.and_then(|f| f.series).and_then(|s| ids[s]);
        let mut added = None;
        // The folder's version as a record.
        let mut record = |p: &mut Plan, f: &Found, id: u32, like: Option<&Rec>| -> Result<Rec, Bad> {
            let name = f.read.category.trim();
            let same = like.map(|l| l.class.category).filter(|c| w.category(kind, *c) == name);
            let number = match same {
                Some(c) => c,
                None if name.is_empty() => 0,
                None => match names.number(kind, name) {
                    Some((n, new)) => {
                        if new {
                            added = Some((category_id(kind, n), name.to_owned()));
                        }
                        n
                    }
                    None => 0,
                },
            };
            p.maker.record(w, f, like, Numbers { id, series, category: number, private }, now)
        };
        let what = match (f, d) {
            (None, None) => continue,
            (Some(f), None) if agreed && !f_changed => {
                (step.down, step.delete_here) = (false, true);
                Some((What::DeletedHere, f.title()))
            }
            (Some(f), None) => match record(&mut p, f, id, like) {
                Ok(r) => {
                    step.up = Some((r, over));
                    step.down |= needs_name(f);
                    let what = match () {
                        () if !private && w.was_private.contains(&id) => What::OpenThere,
                        () if agreed => What::Back,
                        () if unsaid => What::NewPrivate,
                        () => What::NewThere,
                    };
                    Some((what, f.title()))
                }
                Err(why) => {
                    p.hold(id, kind, f.title(), why);
                    continue;
                }
            },
            (None, Some(d)) if agreed && !d_changed => {
                step.delete_there = Some(d.change);
                Some((What::DeletedThere, d.title()))
            }
            (None, Some(d)) => {
                step.down = true;
                Some((if agreed { What::Back } else { What::NewHere }, d.title()))
            }
            (Some(f), Some(d)) => {
                let same = |p: &mut Plan| p.maker.seen(w, d) == Some(f.seen);
                if needs_name(f) {
                    step.down = true;
                }
                if follows && (!f_changed || same(&mut p)) {
                    step.up = Some((shut(d), over));
                    d_changed.then(|| (What::ChangedHere, d.title()))
                } else if !f_changed && !d_changed {
                    // The same moment is written in another way.
                    let other = zone_changed && kind == Kind::TASK && !same(&mut p);
                    step.down |= other;
                    None
                } else if same(&mut p) {
                    None
                } else if !f_changed {
                    step.down = true;
                    Some((What::ChangedHere, d.title()))
                } else {
                    match record(&mut p, f, id, like) {
                        Err(why) => {
                            p.hold(id, kind, f.title(), why);
                            continue;
                        }
                        // Only the line is missing.
                        Ok(r) if unsaid && r.digest() == d.digest() => Some((What::StaysPrivate, d.title())),
                        // Without a base: the file only says that it is private.
                        Ok(r) if !d_changed || (b.is_none() && r.digest() == shut(d).digest()) => {
                            let opens = d.class.private && !r.class.private;
                            step.up = Some((r, over));
                            Some((if opens { What::OpenThere } else { What::ChangedThere }, f.title()))
                        }
                        Ok(r) => match b.filter(|b| b.is_whole()).and_then(|b| merged(&b.rec, &r, d)) {
                            Some(m) => {
                                step.up = Some((m, over));
                                (step.down, step.merged) = (true, true);
                                Some((What::Merged, d.title()))
                            }
                            None => {
                                let copy = match copy(w, state, &p.place, r, replica) {
                                    Ok(c) => c,
                                    Err(why) => {
                                        p.hold(id, kind, f.title(), why);
                                        continue;
                                    }
                                };
                                step.down = true;
                                step.needs = Some(copy.id);
                                // Closed in the file since the last sync: then both are.
                                if private && !d.class.private && b.is_none_or(|b| !b.rec.class.private) {
                                    step.up = Some((shut(d), over));
                                    step.merged = true;
                                }
                                if !w.records.contains_key(&copy.id) {
                                    let up = Some((copy.clone(), 0));
                                    p.steps.insert(copy.id, Step { up, down: true, ..Step::default() });
                                }
                                Some((What::Both, f.title()))
                            }
                        },
                    }
                }
            }
        };
        if let Some((id, name)) = added {
            let class = Class::new(Kind::SYSTEM);
            let r = Rec { id, class, change: 0, modified: now, content: name.into_bytes() };
            let over = w.records.get(&id).map(|r| r.change).or(w.deleted.get(&id).copied()).unwrap_or(0);
            p.steps.insert(id, Step { up: Some((r, over)), ..Step::default() });
        }
        if let Some(f) = f
            && f.read.shortened
            && (step.up.is_some() || step.down)
        {
            p.lines.push(Line { what: What::Shortened, kind, title: f.title() });
        }
        if follows {
            p.lines.push(Line { what: What::ClosedThere, kind, title: d.map(Rec::title).unwrap_or_default() });
        }
        if let Some((what, title)) = what {
            p.lines.push(Line { what, kind, title });
        }
        if step.up.is_some() || step.down || step.delete_here || step.delete_there.is_some() {
            p.steps.insert(id, step);
        }
    }
    if !delete {
        p.check(files, state)?;
    }
    Ok(p)
}

/// Which entries are private. A program that writes a file anew may drop the
/// line that says so, and with it the name. A private record stays private
/// until the file says in so many words that it is not; of two lines, the one
/// that keeps it closed counts.
///
/// This looks at one sync alone. What goes in one and comes back without its
/// line in a later one is new, and so is everything once the state is lost.
/// The help says so.
#[allow(clippy::too_many_arguments, reason = "one caller, all of it needed")]
fn private_ones(
    p: &Plan,
    scan: &Scan,
    w: &World,
    state: &State,
    ids: &[Option<u32>],
    olds: &[(Key, u64)],
    closed: &HashMap<Key, (u32, bool)>,
    unseen: &[(Key, (u32, bool))],
) -> Vec<bool> {
    let salt = state.salt;
    let mut there: HashSet<Key> = HashSet::new();
    for (key, _) in olds {
        there.extend([key.clone(), salt.key(key)]);
    }
    let held = |id: &u32, key: &Key| {
        let of = |h: &crate::folder::Held| h.kind.0 == key.kind && [&h.uid, &salt.name(&h.uid)].contains(&&key.uid);
        p.place.contains_key(id) || there.contains(key) || scan.doubles.iter().any(of)
    };
    // Something private has just gone from the folder, or cannot be read any
    // more. What is new there may be the same thing, also as another kind.
    let mut all_closed = closed.iter().chain(unseen.iter().map(|(key, v)| (key, v)));
    let lost = all_closed.any(|(key, (id, gone))| !gone && !held(id, key));
    // A private note has changed: a new one may be a part of it. One that is
    // not shown now may be private.
    let split = closed.values().chain(unseen.iter().map(|(_, v)| v)).any(|(id, _)| {
        let base = state.records.get(id).and_then(|b| b.base.as_ref());
        let changed = |i: &usize| base.is_none_or(|v| !salt.saw(v, olds[*i].1));
        p.place.get(id).is_some_and(|i| scan.found[*i].kind() == Kind::NOTE && changed(i))
    });
    let mut all = vec![false; scan.found.len()];
    // Days of repeating events after these.
    for day in [false, true] {
        for (i, f) in scan.found.iter().enumerate().filter(|(_, f)| f.series.is_some() == day) {
            let d = ids[i].and_then(|id| w.records.get(&id));
            let base = ids[i].and_then(|id| state.records.get(&id)).filter(|b| b.base.is_some());
            let follows = f.series.and_then(|s| ids[s]).is_some_and(|s| p.closing.contains(&s));
            let was = match (d, base) {
                _ if follows => true,
                (Some(d), _) => d.class.private,
                (None, b) => {
                    let new = || lost || (split && f.kind() == Kind::NOTE) || f.series.is_some_and(|s| all[s]);
                    // Its number is in the name, if that is one of ours.
                    [ids[i], id_of(&f.read.uid)].into_iter().flatten().any(|id| w.was_private.contains(&id))
                        || salt.find(closed, &olds[i].0).is_some()
                        || b.map_or_else(new, Based::is_private)
                }
            };
            all[i] = f.read.private || (!f.read.public && was);
        }
    }
    all
}

fn held_title(h: &crate::folder::Held) -> String {
    let name = if h.uid.is_empty() || h.uid == h.file { "an entry" } else { &h.uid };
    crate::convert::clean(&format!("{name} in {}", h.file))
}

/// Without a name in the file it could not be found again after a change.
fn needs_name(f: &Found) -> bool {
    f.read.uid.is_empty() && f.kind() != Kind::NOTE
}

impl Plan {
    pub fn empty(convert: Converter) -> Self {
        Plan {
            steps: BTreeMap::new(),
            lines: Vec::new(),
            held: HashSet::new(),
            again: HashSet::new(),
            closing: HashSet::new(),
            place: HashMap::new(),
            private: Vec::new(),
            maker: Maker::new(convert),
            new_notes: HashMap::new(),
            last: 0,
        }
    }

    fn hold(&mut self, id: u32, kind: Kind, title: String, why: Bad) {
        self.held.insert(id);
        let why = match why {
            Bad::TooLong => "is too long for the device",
            Bad::Unreadable => "cannot be read",
        };
        self.lines.push(Line { what: What::Held(why), kind, title });
    }

    /// Everything missing is an accident, not a wish.
    fn check(&self, files: &Files, state: &State) -> Result<(), Trouble> {
        for kind in [Kind::EVENT, Kind::CONTACT, Kind::TASK, Kind::NOTE] {
            let of = state.records.values().filter(|b| b.agreed && b.key.kind == kind.0).count();
            let ours = |s: &&Step| s.found.is_some();
            let of_kind = |id: &u32| state.records.get(id).is_some_and(|b| b.key.kind == kind.0);
            let steps = || self.steps.iter().filter(|(id, _)| of_kind(id)).map(|s| s.1);
            let there = steps().filter(|s| s.delete_there.is_some()).count();
            let here = steps().filter(ours).filter(|s| s.delete_here).count();
            for (deleted, on_device) in [(there, true), (here, false)] {
                if is_much(deleted, of) {
                    return Err(Trouble::TooMany { deleted, of, on_device });
                }
            }
        }
        for (id, _) in self.steps.iter().filter(|(_, s)| s.delete_there.is_some()) {
            let Some(b) = state.records.get(id) else { continue };
            let gone = match b.key.kind == Kind::NOTE.0 {
                true => !files.raw.keys().any(|f| f.starts_with(NOTES)) && state_notes(state) > 1,
                false => !files.docs.contains_key(&b.file),
            };
            if gone {
                return Err(Trouble::Missing(if b.key.kind == Kind::NOTE.0 { NOTES.into() } else { b.file.clone() }));
            }
        }
        Ok(())
    }
}

fn state_notes(s: &State) -> usize {
    s.records.values().filter(|b| b.key.kind == Kind::NOTE.0).count()
}

/// Of the numbers of this computer, those below are counted through, and
/// those from here on are for second versions.
const COPIES: u32 = 0x80_0000;

/// Find out which record each entry is. Those that are none yet get a number
/// of ours; the device takes no other. `others` are numbers under which the
/// device has something else than an earlier one had.
fn names(
    p: &mut Plan,
    w: &World,
    found: &[Found],
    olds: &[(Key, u64)],
    state: &mut State,
    replica: u8,
    others: &HashSet<u32>,
) -> Result<Vec<Option<u32>>, Trouble> {
    let top = u32::from(replica);
    let salt = state.salt;
    let mut ids: Vec<Option<u32>> = vec![None; found.len()];
    let mut taken = HashSet::new();
    let known: HashMap<Key, u32> = state.records.iter().map(|(id, b)| (b.key.clone(), *id)).collect();
    // Known from an erased device, or deleted so long ago that the device has
    // forgotten the number, and changed here since: such an entry is a new one.
    let mut again: HashMap<usize, Based> = HashMap::new();
    // Second versions that a sync has made and then broke off, by what they look
    // like in the folder.
    let mut made = HashMap::new();
    let is_made = |id: u32| {
        let written =
            |b: &Based| b.base.is_some() || olds.iter().any(|(key, _)| [key, &salt.key(key)].contains(&&b.key));
        id >> 24 == top && id % FIRST_ID >= COPIES && !state.records.get(&id).is_some_and(written)
    };
    for r in w.entries().filter(|r| is_made(r.id)) {
        if let Some(seen) = p.maker.seen(w, r) {
            made.insert((r.class.kind.0, seen), r.id);
        }
        p.maker.forget(r);
    }
    let is_there =
        |id: &u32| w.records.contains_key(id) || w.deleted.contains_key(id) || w.odd.contains(id) || w.left_out;
    for (i, (key, seen)) in olds.iter().enumerate() {
        let Some(id) = salt.find(&known, key).copied() else { continue };
        let was_done = |b: &Based| {
            let down = |n: &Next| matches!(n, Next::Down(v) if salt.saw(v, *seen));
            (b.agreed && b.base.as_ref().is_some_and(|v| salt.saw(v, *seen))) || b.next.iter().any(down)
        };
        if !is_there(&id) && id >> 24 != top && !state.records.get(&id).is_some_and(was_done) {
            again.extend(state.records.remove(&id).map(|b| (i, b)));
            continue;
        }
        // The first version has been deleted on the device since. The entry is the
        // second one, and does not come back as a third.
        let mut id = id;
        if !w.records.contains_key(&id)
            && !state.records.get(&id).is_some_and(was_done)
            && key.day.is_none()
            && let Some(copy) = made.remove(&(key.kind, found[i].seen))
        {
            state.records.remove(&id);
            id = copy;
        }
        ids[i] = Some(id);
        taken.insert(id);
    }
    // A note's file with another name.
    let lost = state.records.iter().filter(|(id, b)| b.key.kind == Kind::NOTE.0 && !taken.contains(*id));
    let lost = lost.filter(|(id, b)| b.agreed || **id >> 24 == top || is_there(id));
    let mut lost: HashMap<u64, u32> = lost.filter_map(|(id, b)| Some((b.base.as_ref()?.seen, *id))).collect();
    // Names from other programs.
    let mut foreign = HashMap::new();
    for r in w.entries().filter(|r| !taken.contains(&r.id)) {
        let uid = foreign_name(r);
        if !uid.is_empty() {
            foreign.entry((r.class.kind.0, uid)).or_insert(r.id);
        }
    }
    let in_folder: HashSet<(u8, &str)> = found.iter().map(|f| (f.key.kind, &f.read.uid[..])).collect();
    let same_kind = |id: &u32, f: &Found| w.records.get(id).is_some_and(|r| r.class.kind == f.kind());
    for (i, f) in found.iter().enumerate().filter(|(_, f)| f.key.day.is_none()) {
        if ids[i].is_some() {
            continue;
        }
        // A name of ours counts only if the device has that very record, and
        // no better name for it. Anybody can write one into a file.
        let nameless = |id: &u32| {
            let name = w.records.get(id).map(foreign_name).unwrap_or_default();
            name.is_empty() || in_folder.contains(&(f.key.kind, &name[..]))
        };
        let own = || id_of(&f.read.uid).filter(|id| same_kind(id, f) && nameless(id) && !others.contains(id));
        ids[i] = match f.kind() {
            Kind::NOTE => lost.remove(&olds[i].1).or_else(|| lost.remove(&salt.number(olds[i].1))),
            _ => {
                let theirs = foreign.get(&(f.key.kind, f.read.uid.clone())).copied();
                theirs.filter(|id| !taken.contains(id)).or_else(|| own().filter(|id| !taken.contains(id)))
            }
        };
        taken.extend(ids[i]);
    }
    // The same contents: a first sync with a folder that has them already.
    if ids.iter().zip(found).any(|(id, f)| id.is_none() && f.key.day.is_none()) {
        let mut same: HashMap<(u8, u64), Vec<u32>> = HashMap::new();
        // Also a note whose file is gone: it may have got another name, and
        // the same change here as there. And one whose entry has got no name,
        // because the last sync broke off before that.
        let open = |r: &&Rec| {
            r.class.kind == Kind::NOTE || state.records.get(&r.id).is_none_or(|b| b.key.uid.starts_with(NAMELESS))
        };
        for r in w.entries().filter(|r| !taken.contains(&r.id)).filter(open) {
            // Asked for without a name, so that it does not get one yet.
            if let Some(seen) = p.maker.seen(w, r) {
                same.entry((r.class.kind.0, seen)).or_default().push(r.id);
            }
            p.maker.forget(r);
        }
        for (i, f) in found.iter().enumerate().filter(|(_, f)| f.key.day.is_none()) {
            if ids[i].is_none() {
                ids[i] = same.get_mut(&(f.key.kind, f.seen)).and_then(Vec::pop);
                taken.extend(ids[i]);
            }
        }
    }
    let used = w.records.keys().chain(w.deleted.keys()).chain(state.records.keys()).chain(&w.odd).chain(&taken);
    let used: HashSet<u32> = used.copied().filter(|id| id >> 24 == top).collect();
    p.last = used.iter().map(|id| id % FIRST_ID).filter(|n| *n < COPIES).max().unwrap_or(0).max(p.last);
    for day in [false, true] {
        for (i, f) in found.iter().enumerate().filter(|(_, f)| f.key.day.is_some() == day) {
            if ids[i].is_none()
                && let (Some(s), Some(day)) = (f.series, f.key.day)
            {
                let there = ids[s].and_then(|s| w.occurrences.get(&s)?.get(&day).copied());
                ids[i] = there.filter(|id| !taken.contains(id));
            }
            if ids[i].is_none() {
                // From the last one on, and at the end from the start.
                let next = (0..COPIES).map(|n| (p.last % COPIES + 1 + n) % COPIES).filter(|n| *n > 0);
                let id = next.map(|n| top << 24 | n).find(|id| !used.contains(id) && !taken.contains(id));
                let id = id.ok_or_else(|| Trouble::Other("This computer has used up all its numbers.".into()))?;
                p.last = id % FIRST_ID;
                ids[i] = Some(id);
                if let Some(b) = again.remove(&i) {
                    state.records.insert(id, Based { agreed: false, gone: false, next: Vec::new(), ..b });
                }
            }
            taken.extend(ids[i]);
        }
    }
    for (i, id) in ids.iter().enumerate() {
        let (Some(id), f) = (id, &found[i]) else { continue };
        p.place.insert(*id, i);
        if f.key.day.is_none() && !f.read.uid.is_empty() {
            p.maker.is_named(*id, &f.read.uid);
        }
    }
    Ok(ids)
}

/// Put two changes of `b` together, if they do not touch the same things.
fn merged(b: &Rec, f: &Rec, d: &Rec) -> Option<Rec> {
    fn pick<T: PartialEq>(b: T, f: T, d: T) -> Option<T> {
        if f == b || f == d {
            Some(d)
        } else if d == b {
            Some(f)
        } else {
            None
        }
    }
    let class = Class {
        kind: d.class.kind,
        category: pick(b.class.category, f.class.category, d.class.category)?,
        private: pick(b.class.private, f.class.private, d.class.private)?,
    };
    let content = if d.class.kind == Kind::EVENT {
        let plain = |r: &Rec| with_exceptions(&r.content, &[]).ok();
        let main = pick(plain(b)?, plain(f)?, plain(d)?)?;
        let [b, f, d]: [BTreeMap<i32, bool>; 3] = [b, f, d].map(|r| exceptions(&r.content).into_iter().collect());
        let days: BTreeSet<i32> = f.keys().chain(d.keys()).copied().collect();
        let day = |day: i32| match (b.get(&day), f.get(&day), d.get(&day)) {
            // Taken away on one side.
            (Some(_), None, _) | (Some(_), _, None) => None,
            (_, f, d) => Some((day, f == Some(&true) || d == Some(&true))),
        };
        with_exceptions(&main, &days.into_iter().filter_map(day).collect::<Vec<_>>()).ok()?
    } else {
        pick(&b.content, &f.content, &d.content)?.clone()
    };
    Some(Rec { class, content, change: 0, ..f.clone() })
}

/// The folder's version as a record of its own. Its id depends only on what
/// it is, so that a sync that broke off does not make a second one.
fn copy(w: &World, state: &State, place: &HashMap<u32, usize>, r: Rec, replica: u8) -> Result<Rec, Bad> {
    let mut content = r.content;
    if r.class.kind == Kind::EVENT {
        // The changed days belong to the other one.
        let days: Vec<_> = exceptions(&content).into_iter().map(|d| (d.0, false)).collect();
        content = with_exceptions(&content, &days)?;
    }
    content = crate::convert::named(r.class.kind, &content, "", None)?;
    // Perhaps the device has the same already, and the folder not yet.
    let same = |o: &&Rec| {
        let open = !place.contains_key(&o.id) && !state.records.contains_key(&o.id);
        open && o.class == r.class && crate::convert::named(o.class.kind, &o.content, "", None).as_ref() == Ok(&content)
    };
    if let Some(o) = w.entries().find(same) {
        return Ok(o.clone());
    }
    let digest = Digest::of(r.class, &content);
    let h = digest ^ u64::from(r.id).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    const PLACES: u32 = LAST_IN_RANGE - COPIES;
    let mut n = (h ^ h >> 24 ^ h >> 48) as u32 % PLACES;
    loop {
        let id = u32::from(replica) << 24 | (COPIES + n);
        let other = match w.records.get(&id) {
            Some(there) => there.digest() != digest,
            None => w.deleted.contains_key(&id) || state.records.contains_key(&id) || w.odd.contains(&id),
        };
        if !other {
            return Ok(Rec { id, content, ..r });
        }
        n = (n + 1) % PLACES;
    }
}

/// Lines of the same sort together, in the order of [`What`].
pub fn sorted(mut lines: Vec<Line>) -> Vec<Line> {
    lines.sort_by(|a, b| (a.what, a.kind.0, &a.title).cmp(&(b.what, b.kind.0, &b.title)));
    lines
}

/// What the state notes of a record that is the same on both sides now.
pub fn version(w: &World, rec: &Rec, seen: u64) -> Version {
    let category = w.category(rec.class.kind, rec.class.category).to_owned();
    Version { category, rec: rec.clone(), digest: rec.digest(), seen }
}
