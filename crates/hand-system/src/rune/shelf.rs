//! The programs as they lie in flash: which records belong to which program,
//! and what the lists show of them.
//!
//! A program is a head, its text, the versions that ran, its state and its
//! files, each a record of its own. They all begin the same way:
//!
//! | Bytes | |
//! |---|---|
//! | 1 | [`MARK`], so that nothing else is taken for one of these |
//! | 1 | what it is: [`What`] |
//! | 4 | the program's head; 0 in the head itself |
//! | 4 | bytes that follow this start |
//! | 4 | when it was written, seconds since 1970 |
//! | 4 | lines of a text |
//! | 8 | a hash of a text |
//! | 2 + n | the name of a file |

use crate::organiser::Organiser;
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::{Access, Icon, Permission, Program, Standing, Takes};
use hand_pim::store::MAX_CONTENT;
use hand_rune_abi::bytes::{Reader, Writer};
use hand_rune_abi::calls::Permissions;
use hand_rune_abi::host::usual;
use hand_rune_abi::msg::{Compiled, Purpose};
use hand_ui::Str;

/// Programs on one device.
const PROGRAMS: usize = 48;
/// Records of all programs together.
const PARTS: usize = 512;
/// Things that one program can ask for, with each host by itself.
const ROWS: usize = 18;
/// Versions of a text that are kept.
const VERSIONS: usize = 8;
/// Files of one app, and bytes in them: a foreign app must not fill the
/// owner's device.
const FILES: usize = 32;
const FILE_BYTES: u32 = 128 * 1024;
/// Records that belong to one program: its text, its state, and the others.
const MOST_PARTS: usize = 2 + VERSIONS + FILES;
/// Room for the start of a record.
const START: usize = 80;
/// The longest file or text.
pub(super) const LONGEST: usize = MAX_CONTENT - START;

const MARK: u8 = 0x52;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(super) enum What {
    Head = 1,
    /// The text as it is now.
    Text = 2,
    /// One that ran, or that another version took the place of.
    Version = 3,
    State = 4,
    File = 5,
}

/// A record of a program, without its contents.
#[derive(Clone, Copy)]
pub(super) struct Part {
    pub id: u32,
    pub owner: u32,
    pub what: What,
    pub len: u32,
    pub at: u32,
    pub lines: u32,
    pub hash: u64,
    pub name: Str<40>,
}

impl Part {
    pub fn new(what: What, owner: u32) -> Self {
        Self { id: 0, owner, what, len: 0, at: 0, lines: 0, hash: 0, name: Str::new() }
    }

    fn write(&self, w: &mut Writer<'_>) {
        w.u8(MARK).u8(self.what as u8).u32(self.owner).u32(self.len).u32(self.at).u32(self.lines).u64(self.hash);
        w.text(&self.name);
    }

    fn read(id: u32, r: &mut Reader<'_>) -> Option<Self> {
        if r.u8()? != MARK {
            return None;
        }
        let what = match r.u8()? {
            1 => What::Head,
            2 => What::Text,
            3 => What::Version,
            4 => What::State,
            5 => What::File,
            _ => return None,
        };
        let (owner, len, at, lines) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
        Some(Self { id, owner, what, len, at, lines, hash: r.u64()?, name: r.text()?.into() })
    }
}

/// The name of the program whose head this is.
pub(crate) fn name_in(head: &[u8]) -> Option<&str> {
    let r = &mut Reader::new(head);
    Part::read(0, r).filter(|p| p.what == What::Head)?;
    r.text()
}

/// Alarms and calls of `wake` that one program can have set.
pub(super) const BELLS: usize = 8;

/// A time at which a program wants to be heard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Bell {
    /// Seconds since 1970.
    pub at: u32,
    /// Call `wake(s)`; else ring with the text.
    pub wake: bool,
    pub text: Str<40>,
}

/// Whom an app is from, how it came, and when.
pub(super) type Sender = (Str<32>, Str<16>, u32);
/// How a program came here. It stays with the program, and with its copies,
/// whoever changes the text and whosever it is now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Source {
    pub by: Sender,
    /// The text was changed here.
    pub changed: bool,
    /// When the owner took it as their own; 0 if they did not.
    pub taken: u32,
}

/// The public key of a sender.
pub type Author = [u8; 32];

#[derive(Clone, Copy)]
pub(super) struct Project {
    /// `changed` is not filled in here.
    pub head: Program,
    pub changed: u32,
    pub uses: Permissions,
    pub rows: [Option<Access>; ROWS],
    /// Bytes that it takes when it starts.
    pub memory: u32,
    /// The version that the launcher starts; 0 while none has run.
    pub good: u32,
    /// It waits for the owner's decision.
    pub waits: bool,
    /// What its file calls it, by which a newer one is known; empty for what
    /// was made here.
    pub package: Str<24>,
    /// The key with which its author has proven to be the sender.
    pub author: Option<Author>,
    pub bells: [Option<Bell>; BELLS],
    /// None if it was written here.
    pub origin: Option<Source>,
    /// It differs from what is in flash.
    pub dirty: bool,
}

impl Project {
    pub fn new(name: &str) -> Self {
        Self {
            head: Program { name: name.into(), category: 3, ..Program::default() },
            changed: 0,
            uses: Permissions::default(),
            rows: [None; ROWS],
            memory: 0,
            good: 0,
            waits: false,
            package: Str::new(),
            author: None,
            bells: [None; BELLS],
            origin: None,
            dirty: false,
        }
    }

    /// It came from a file, of which nobody knows whose it is. It does not wait
    /// longer than its page is open.
    pub fn is_visitor(&self) -> bool {
        self.waits && self.origin.is_some_and(|o| o.by.0.is_empty())
    }

    /// The rows that the owner sees, with their places.
    pub fn shown(&self) -> impl Iterator<Item = (usize, &Access)> {
        self.rows.iter().enumerate().filter_map(|(i, a)| Some((i, a.as_ref()?))).filter(|a| self.uses.has(a.1.what))
    }

    /// A row for all that it can ask for. One without a host stands for
    /// hosts that are not known yet.
    pub fn list_uses(&mut self) {
        for what in self.uses.iter() {
            if !self.rows.iter().flatten().any(|a| a.what == what)
                && let Some(free) = self.rows.iter_mut().find(|a| a.is_none())
            {
                *free = Some(Access { what, host: Str::new(), allowed: None, used: None });
            }
        }
    }

    pub fn row(&self, what: Permission, host: &str) -> Option<usize> {
        self.rows.iter().position(|a| a.is_some_and(|a| a.what == what && a.host == host))
    }

    /// Notes an answer; `None` is one for this time only. Gives the row.
    pub fn allow(&mut self, what: Permission, host: &str, yes: Option<bool>) -> Option<usize> {
        let unknown = || self.row(what, "");
        let free = || self.rows.iter().position(Option::is_none);
        // Of many hosts the last ones are remembered.
        let old = || self.rows.iter().position(|a| a.is_some_and(|a| a.what == what));
        let i = self.row(what, host).or_else(unknown).or_else(free).or_else(old)?;
        let used = self.rows[i].filter(|a| a.host == host).and_then(|a| a.used);
        self.rows[i] = Some(Access { what, host: host.into(), allowed: yes, used });
        Some(i)
    }

    /// Takes over what a newer file says it may ask for. Answers that were
    /// given stay if `keep`; what is new is asked.
    pub fn renew_uses(&mut self, uses: Permissions, keep: bool) {
        self.uses = uses;
        self.rows.iter_mut().for_each(|r| _ = r.take_if(|r| !keep || !uses.has(r.what)));
        self.list_uses();
    }

    /// Notes one more time. False if there is no room.
    pub fn set_bell(&mut self, b: Bell) -> bool {
        let Some(free) = self.bells.iter_mut().find(|b| b.is_none()) else { return false };
        (*free, self.dirty) = (Some(b), true);
        true
    }

    /// Takes out all calls of `wake` that are due at `now`. True if there
    /// was one.
    pub fn take_wakes(&mut self, now: u32) -> bool {
        let due = |b: &Bell| b.wake && b.at <= now;
        let count = self.bells.iter_mut().filter_map(|b| b.take_if(|b| due(b))).count();
        self.dirty |= count > 0;
        count > 0
    }

    fn write(&self, w: &mut Writer<'_>) {
        let p = &self.head;
        // What is unknown to a later reader has to be the careful choice, so
        // it says "own" and not "foreign".
        let flags = u8::from(!p.foreign) | u8::from(p.in_launcher) << 1 | u8::from(p.script) << 2;
        let (standing, line) = match p.standing {
            Standing::New => (0, 0),
            Standing::Changed => (1, 0),
            Standing::Wrong(line) => (2, line),
            Standing::Runs => (3, 0),
        };
        w.text(&p.name).u8(p.category).u8(flags).u8(standing).u32(line);
        w.u32(self.memory).u32(self.good).u32(self.uses.0);
        w.bool(p.icon.is_some());
        if let Some(i) = &p.icon {
            w.raw(i);
        }
        w.u8(self.rows.iter().flatten().count() as u8);
        for a in self.rows.iter().flatten() {
            w.u8(a.what as u8).text(&a.host).u8(a.allowed.map_or(0, |yes| 1 + u8::from(yes)));
            w.i32(a.used.unwrap_or(0));
        }
        let by = self.origin.as_ref().map(|o| &o.by);
        w.bool(self.waits && by.is_some());
        if let Some((from, way, at)) = by.filter(|_| self.waits) {
            w.text(from).text(way).u32(*at);
        }
        w.u32(p.badge.into()).u8(self.bells.iter().flatten().count() as u8);
        for b in self.bells.iter().flatten() {
            w.u32(b.at).bool(b.wake).text(&b.text);
        }
        w.text(&self.package).bool(self.author.is_some());
        if let Some(a) = &self.author {
            w.raw(a);
        }
        w.bool(self.origin.is_some());
        if let Some(Source { by: (from, way, at), changed, taken }) = &self.origin {
            w.text(from).text(way).u32(*at).bool(*changed).u32(*taken);
        }
    }

    fn read(part: &Part, r: &mut Reader<'_>) -> Option<Self> {
        let mut p = Self::new(r.text()?);
        let (category, flags) = (r.u8()?, r.u8()?);
        let (standing, line) = (r.u8()?, r.u32()?);
        p.head = Program {
            id: part.id,
            category,
            foreign: flags & 1 == 0,
            in_launcher: flags & 2 != 0,
            script: flags & 4 != 0,
            standing: match standing {
                1 => Standing::Changed,
                2 => Standing::Wrong(line),
                3 => Standing::Runs,
                _ => Standing::New,
            },
            ..p.head
        };
        p.changed = part.at;
        (p.memory, p.good, p.uses) = (r.u32()?, r.u32()?, Permissions(r.u32()?));
        if r.bool()? {
            p.head.icon = Some(Icon::try_from(r.raw(size_of::<Icon>())?).ok()?);
        }
        for i in 0..r.u8()? {
            let (what, host, allowed, used) = (r.u8()?, r.text()?, r.u8()?, r.i32()?);
            let allowed = (allowed > 0).then_some(allowed == 2);
            if let (Some(what), Some(row)) = (Permission::from_number(what), p.rows.get_mut(usize::from(i))) {
                *row = Some(Access { what, host: host.into(), allowed, used: Some(used).filter(|d| *d != 0) });
            }
        }
        if r.bool()? {
            let by = (r.text()?.into(), r.text()?.into(), r.u32()?);
            (p.waits, p.origin) = (true, Some(Source { by, changed: false, taken: 0 }));
        }
        // Heads of the first versions end here.
        p.head.badge = r.u32().unwrap_or(0) as u16;
        for i in 0..r.u8().unwrap_or(0) {
            let b = Bell { at: r.u32()?, wake: r.bool()?, text: r.text()?.into() };
            if let Some(to) = p.bells.get_mut(usize::from(i)) {
                *to = Some(b);
            }
        }
        // Those before 0.3 end here.
        p.package = r.text().unwrap_or("").into();
        if r.bool().unwrap_or(false) {
            p.author = Some(r.raw(size_of::<Author>())?.try_into().ok()?);
        }
        // Those of 2026 end here. One that waits still knows whom it is from.
        if r.bool().unwrap_or(false) {
            let by = (r.text()?.into(), r.text()?.into(), r.u32()?);
            p.origin = Some(Source { by, changed: r.bool()?, taken: r.u32()? });
        }
        Some(p)
    }
}

/// FNV-1a, to tell texts apart.
pub(super) fn hash<'a>(parts: impl IntoIterator<Item = &'a str>) -> u64 {
    let bytes = parts.into_iter().flat_map(str::bytes);
    bytes.fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

/// All programs, as far as lists need them.
pub(super) struct Shelf {
    list: [Option<Project>; PROGRAMS],
    parts: [Part; PARTS],
    count: usize,
}

impl Shelf {
    pub fn new() -> Self {
        Self { list: [None; PROGRAMS], parts: [Part::new(What::Text, 0); PARTS], count: 0 }
    }

    // What there is.

    pub fn parts(&self) -> &[Part] {
        self.parts.get(..self.count).unwrap_or(&[])
    }

    pub fn of(&self, owner: u32, what: What) -> impl Iterator<Item = &Part> {
        self.parts().iter().filter(move |p| p.owner == owner && p.what == what)
    }

    pub fn get(&self, id: u32) -> Option<&Project> {
        self.list.iter().flatten().find(|p| p.head.id == id)
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut Project> {
        self.list.iter_mut().flatten().find(|p| p.head.id == id)
    }

    /// The text of a program was changed here.
    pub fn note_change(&mut self, id: u32) {
        if let Some(p) = self.get_mut(id)
            && let Some(o) = p.origin.as_mut().filter(|o| !o.changed)
        {
            (o.changed, p.dirty) = (true, true);
        }
    }

    pub fn all_mut(&mut self) -> impl Iterator<Item = &mut Project> {
        self.list.iter_mut().flatten()
    }

    pub fn all(&self) -> impl Iterator<Item = &Project> {
        self.list.iter().flatten()
    }

    /// Those of the list, which is without what waits for a decision; the
    /// last changed first.
    pub fn nth(&self, i: usize) -> Option<&Project> {
        let shown = || self.all().filter(|p| !p.waits);
        let key = |p: &Project| (p.changed, p.head.id);
        shown().find(|p| shown().filter(|q| key(q) > key(p)).count() == i)
    }

    /// The versions, the latest first.
    pub fn version(&self, owner: u32, i: usize) -> Option<&Part> {
        let all = || self.of(owner, What::Version);
        all().find(|p| all().filter(|q| q.id > p.id).count() == i)
    }

    pub fn file(&self, owner: u32, name: &str) -> Option<&Part> {
        self.of(owner, What::File).find(|p| p.name == name)
    }

    pub fn takes(&self, id: u32) -> Takes {
        let kept = self.parts().iter().filter(|p| p.owner == id && matches!(p.what, What::State | What::File));
        Takes {
            memory: self.get(id).map_or(0, |p| p.memory / 1024),
            limit: usual(Purpose::Open).memory / 1024,
            saved: kept.map(|p| p.len).sum(),
        }
    }

    /// Whether an app can store so much more under this name.
    pub fn has_room(&self, owner: u32, name: &str, len: usize) -> bool {
        let others = || self.of(owner, What::File).filter(|p| p.name != name);
        let all = others().map(|p| p.len).sum::<u32>() + len as u32;
        let new = self.file(owner, name).is_none();
        all <= FILE_BYTES && others().count() < FILES && !(new && self.count == PARTS)
    }

    // Changing it.

    /// Reads everything from flash again. What is left of a program that is
    /// gone goes too.
    pub fn load<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>) {
        // In place: as a value the list would take 95 KB of stack.
        self.list.fill(None);
        self.count = 0;
        let mut heads = [0; PROGRAMS];
        let mut n = 0;
        org.each_of_rune(|id, start| match Part::read(id, &mut Reader::new(start)) {
            Some(p) if p.what == What::Head => {
                if let Some(to) = heads.get_mut(n) {
                    (*to, n) = (id, n + 1);
                }
            }
            Some(p) => {
                if let Some(to) = self.parts.get_mut(self.count) {
                    *to = p;
                    self.count += 1;
                }
            }
            None => {}
        });
        for (id, to) in heads[..n].iter().zip(&mut self.list) {
            *to = org
                .of_rune(*id, |b| {
                    let r = &mut Reader::new(b);
                    Project::read(&Part::read(*id, r)?, r)
                })
                .flatten();
        }
        // The power went while something was made or deleted.
        while let Some(p) = self.parts().iter().find(|p| self.get(p.owner).is_none()).copied() {
            if org.is_gone(p.owner) {
                org.delete_of_rune(p.id);
            }
            self.forget(p.id);
        }
        for i in 0..PROGRAMS {
            let Some(id) = self.list[i].map(|p| p.head.id) else { continue };
            let lines = self.of(id, What::Text).next().map(|p| p.lines);
            match lines {
                Some(lines) => {
                    if let Some(p) = &mut self.list[i] {
                        p.head.lines = lines;
                    }
                }
                None => {
                    org.delete_of_rune(id);
                    self.list[i] = None;
                }
            }
        }
    }

    /// Takes a part out of the table.
    fn forget(&mut self, id: u32) {
        if let Some(i) = self.parts().iter().position(|p| p.id == id) {
            self.count -= 1;
            self.parts[i] = self.parts[self.count];
        }
    }

    /// Writes a part with what `body` puts behind its start; a new one if it
    /// has no id yet. Its id.
    /// The state that a program has saved takes the place of the one before.
    pub fn put_state<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>, id: u32, state: &[u8]) -> bool {
        let old = self.of(id, What::State).next().map_or(0, |p| p.id);
        let part = Part { id: old, len: state.len() as u32, at: org.utc(), ..Part::new(What::State, id) };
        self.put(org, &part, |w| _ = w.raw(state)).is_some()
    }

    pub fn put<F: NorFlash>(
        &mut self,
        org: &mut Organiser<'_, F>,
        part: &Part,
        body: impl FnOnce(&mut Writer<'_>),
    ) -> Option<u32> {
        if part.id == 0 && self.count == PARTS {
            return None;
        }
        let id = org.put_of_rune(part.id, |to| {
            let mut w = Writer::new(to);
            part.write(&mut w);
            body(&mut w);
            w.done().map(<[u8]>::len)
        })?;
        self.enter(Part { id, ..*part });
        Some(id)
    }

    fn enter(&mut self, part: Part) {
        let old = self.parts().iter().position(|p| p.id == part.id);
        let i = old.unwrap_or(self.count);
        if let Some(to) = self.parts.get_mut(i) {
            *to = part;
            self.count = self.count.max(i + 1);
        }
    }

    /// The body of a part, if it is whole.
    pub fn read<F: NorFlash, T>(org: &Organiser<'_, F>, part: &Part, f: impl FnOnce(&[u8]) -> T) -> Option<T> {
        org.of_rune(part.id, |b| {
            let mut r = Reader::new(b);
            Part::read(part.id, &mut r)?;
            Some(f(r.rest()))
        })
        .flatten()
    }

    pub fn delete<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>, id: u32) {
        org.delete_of_rune(id);
        self.forget(id);
    }

    /// Writes the head of a program.
    pub fn keep<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>, id: u32) -> bool {
        let Some(p) = self.get_mut(id) else { return false };
        let part = Part { id, at: p.changed, ..Part::new(What::Head, 0) };
        let done = org.put_of_rune(id, |to| {
            let mut w = Writer::new(to);
            part.write(&mut w);
            p.write(&mut w);
            w.done().map(<[u8]>::len)
        });
        p.dirty = done.is_none();
        done.is_some()
    }

    /// Makes a program from its head and its text. `None` without room.
    pub fn add<'s, F: NorFlash>(
        &mut self,
        org: &mut Organiser<'_, F>,
        p: Project,
        source: impl Iterator<Item = &'s str> + Clone,
    ) -> Option<u32> {
        let len: usize = source.clone().map(str::len).sum();
        let id = self.add_head(org, p, len)?;
        if !self.put_text(org, id, source) {
            self.remove(org, id);
            return None;
        }
        Some(id)
    }

    /// Makes the head of a program whose text of `len` bytes comes next. If the power goes before that, there is no
    /// program.
    pub fn add_head<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>, p: Project, len: usize) -> Option<u32> {
        let slot = self.list.iter().position(Option::is_none)?;
        if len > LONGEST || self.count == PARTS || !org.has_room(len + 2 * START + 1024) {
            return None;
        }
        let at = org.utc();
        let id = org.put_of_rune(0, |to| {
            let mut w = Writer::new(to);
            Part { at, ..Part::new(What::Head, 0) }.write(&mut w);
            p.write(&mut w);
            w.done().map(<[u8]>::len)
        })?;
        self.list[slot] = Some(Project { head: Program { id, ..p.head }, changed: at, dirty: false, ..p });
        Some(id)
    }

    /// Stores the present text of a program.
    pub fn put_text<'s, F: NorFlash>(
        &mut self,
        org: &mut Organiser<'_, F>,
        id: u32,
        source: impl Iterator<Item = &'s str> + Clone,
    ) -> bool {
        let old = self.of(id, What::Text).next().map_or(0, |p| p.id);
        let breaks: usize = source.clone().map(|s| s.bytes().filter(|b| *b == b'\n').count()).sum();
        let open = source.clone().filter(|s| !s.is_empty()).last().is_some_and(|s| !s.ends_with('\n'));
        let part = Part {
            id: old,
            len: source.clone().map(str::len).sum::<usize>() as u32,
            at: org.utc(),
            lines: (breaks + usize::from(open)) as u32,
            hash: hash(source.clone()),
            ..Part::new(What::Text, id)
        };
        let done = self.put(org, &part, |w| {
            source.for_each(|s| _ = w.raw(s.as_bytes()));
        });
        if let Some(p) = self.get_mut(id).filter(|_| done.is_some()) {
            p.head.lines = part.lines;
        }
        done.is_some()
    }

    /// Keeps a text as a version, unless it is one already, and says which.
    pub fn keep_version<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>, id: u32, source: &str) -> Option<u32> {
        let hash = hash([source]);
        if let Some(v) = self.of(id, What::Version).find(|v| v.hash == hash) {
            return Some(v.id);
        }
        if !self.make_place(org, id, 0) {
            return None;
        }
        let (len, lines) = (source.len() as u32, source.lines().count() as u32);
        let part = Part { len, lines, hash, at: org.utc(), ..Part::new(What::Version, id) };
        self.put(org, &part, |w| _ = w.raw(source.as_bytes()))
    }

    /// Room for one more version. The oldest goes, but never the one that the
    /// launcher starts, nor `keep`.
    pub fn make_place<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>, id: u32, keep: u32) -> bool {
        let good = self.get(id).map_or(0, |p| p.good);
        while self.of(id, What::Version).count() >= VERSIONS {
            let others = self.of(id, What::Version).filter(|v| v.id != good && v.id != keep);
            let Some(oldest) = others.map(|v| v.id).min() else { return false };
            self.delete(org, oldest);
        }
        true
    }

    /// Makes the text of `from` that of program `owner`, or a new version of
    /// it.
    pub fn copy<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>, from: &Part, what: What, owner: u32) -> bool {
        let id = if what == What::Version { 0 } else { self.of(owner, what).next().map_or(0, |p| p.id) };
        if id == 0 && self.count == PARTS {
            return false;
        }
        // The time of a version is when its text was the present one.
        let at = if what == What::Version { from.at } else { org.utc() };
        let part = Part { id, owner, what, at, ..*from };
        let Some(id) = org.copy_of_rune(from.id, id, |old, to| {
            let mut r = Reader::new(old);
            Part::read(from.id, &mut r)?;
            let mut w = Writer::new(to);
            part.write(&mut w);
            w.raw(r.rest());
            w.done().map(<[u8]>::len)
        }) else {
            return false;
        };
        self.enter(Part { id, ..part });
        if let Some(p) = self.get_mut(owner).filter(|_| what == What::Text) {
            p.head.lines = part.lines;
        }
        true
    }

    /// The program that this one is a newer edition of, and whether the author
    /// is known to be the same. What was made here belongs to nobody else, and
    /// one whose author is known makes place for nobody else.
    pub fn former(&self, new: &Project) -> Option<(u32, bool)> {
        if new.package.is_empty() {
            return None;
        }
        let same = |p: &&Project| {
            p.head.id != new.head.id
                && !p.waits
                && p.package == new.package
                && p.head.foreign == new.head.foreign
                && p.author == new.author
        };
        let last = self.all().filter(same).max_by_key(|p| (p.changed, p.head.id))?;
        Some((last.head.id, !new.head.foreign || new.author.is_some()))
    }

    /// The present text of a program becomes a version, unless it is one.
    /// Version `keep` does not go for it.
    pub fn set_aside<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>, id: u32, keep: u32) -> bool {
        let Some(text) = self.of(id, What::Text).next().copied() else { return false };
        self.of(id, What::Version).any(|v| v.hash == text.hash)
            || self.make_place(org, id, keep) && self.copy(org, &text, What::Version, id)
    }

    /// Everything that an app has saved goes, and what it has set to ring.
    pub fn clear_data<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>, id: u32) {
        let kept = |p: &&Part| p.owner == id && matches!(p.what, What::State | What::File);
        while let Some(part) = self.parts().iter().find(kept).map(|p| p.id) {
            self.delete(org, part);
        }
        if let Some(p) = self.get_mut(id) {
            (p.bells, p.head.badge) = (Default::default(), 0);
            self.keep(org, id);
        }
    }

    /// Deletes a program for good.
    pub fn remove<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>, id: u32) {
        while let Some(part) = self.parts().iter().find(|p| p.owner == id).map(|p| p.id) {
            self.delete(org, part);
        }
        org.delete_of_rune(id);
        self.list.iter_mut().for_each(|p| _ = p.take_if(|p| p.head.id == id));
    }

    /// Whether one that lies in the trash has a place here. How many records
    /// it has nobody knows without reading them; one too many would be lost.
    pub fn takes_back(&self) -> bool {
        self.list.iter().any(Option::is_none) && self.count + MOST_PARTS <= PARTS
    }

    /// Into the trash with all that belongs to it.
    pub fn trash<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>, id: u32) -> bool {
        let mut others = [0; MOST_PARTS];
        let mut n = 0;
        for p in self.parts().iter().filter(|p| p.owner == id) {
            if let Some(to) = others.get_mut(n) {
                (*to, n) = (p.id, n + 1);
            }
        }
        if !org.trash_of_rune(id, &others[..n]) {
            return false;
        }
        others[..n].iter().for_each(|p| self.forget(*p));
        self.list.iter_mut().for_each(|p| _ = p.take_if(|p| p.head.id == id));
        true
    }

    /// The compiler said what a program needs.
    pub fn learn(&mut self, id: u32, c: &Compiled) {
        let Some(p) = self.get_mut(id) else { return };
        let mut uses = p.uses;
        if !p.head.foreign {
            // Only for one's own: the list of a foreign one is what it said
            // before it ever ran.
            use Permission::{CalendarRead, ContactsRead, NotesRead, Private, TasksRead};
            uses = Permissions(c.uses);
            uses.set(Private, [CalendarRead, ContactsRead, NotesRead, TasksRead].iter().any(|r| uses.has(*r)));
        }
        // What the compiler took is free again, and not part of the limit.
        if (uses, c.kept, c.script) != (p.uses, p.memory, p.head.script) {
            (p.uses, p.memory, p.head.script, p.dirty) = (uses, c.kept, c.script, true);
            p.list_uses();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two heads as the versions of 2026 wrote them, before and behind the 128
    /// bytes of the picture: an app that is in use, and one that waits.
    const IN_USE: [&str; 2] = [
        "0500546964657303020300000000701101000403020140240000 01",
        "0306000002000000000a110074696465732e6578616d706c652e6f726701000000000d00000000000000 00 03000000 \
         0220d42c6b000a0048696768207761746572c05a2e6b0100000500 7469646573 01",
    ];
    const WAITS: [&str; 2] = [
        "0500546964657303000300000000701101000403020140240000 01",
        "0306000002000000000a110074696465732e6578616d706c652e6f726701000000000d00000000000000 \
         010a0053616d2042726967687407006279206d657368804d2b6b 03000000 \
         0220d42c6b000a0048696768207761746572c05a2e6b0100000500 7469646573 01",
    ];

    fn stored(parts: [&str; 2]) -> std::vec::Vec<u8> {
        let hex = |s: &str| {
            let digits: std::vec::Vec<_> = s.chars().filter_map(|c| c.to_digit(16)).collect();
            digits.chunks(2).map(|d| (d[0] << 4 | d[1]) as u8).collect::<std::vec::Vec<_>>()
        };
        [hex(parts[0]), std::vec![0x5a; 128], hex(parts[1]), std::vec![7; 32]].concat()
    }

    #[test]
    fn apps_of_the_versions_before_are_read() {
        for (parts, waits) in [(IN_USE, false), (WAITS, true)] {
            let b = stored(parts);
            let p = Project::read(&Part::new(What::Head, 0), &mut Reader::new(&b)).unwrap();
            assert_eq!((&*p.head.name, p.head.foreign, p.head.in_launcher, p.waits), ("Tides", true, !waits, waits));
            assert_eq!((p.memory, p.good, p.head.badge, p.head.standing), (70_000, 0x0102_0304, 3, Standing::Runs));
            assert_eq!((p.head.icon, &*p.package, p.author), (Some([0x5a; 128]), "tides", Some([7; 32])));
            let allowed: std::vec::Vec<_> = p.shown().map(|(_, a)| (a.what, &*a.host, a.allowed)).collect();
            assert_eq!(
                allowed,
                [
                    (Permission::NotesRead, "", Some(true)),
                    (Permission::Http, "tides.example.org", Some(false)),
                    (Permission::Wake, "", None)
                ]
            );
            assert_eq!(
                p.bells.iter().flatten().map(|b| (b.at, b.wake)).collect::<std::vec::Vec<_>>(),
                [(1_798_100_000, false), (1_798_200_000, true)]
            );
            // Only of one that waited it was known whom it is from.
            let by = ("Sam Bright".into(), "by mesh".into(), 1_798_000_000);
            assert_eq!(p.origin, waits.then_some(Source { by, changed: false, taken: 0 }));

            // What is written now is read again, and a version before would
            // find all it knows in the same place.
            let taken = Source { by, changed: true, taken: 1_798_000_001 };
            let new = Project { origin: Some(taken), ..p };
            let mut room = [0; 512];
            let mut w = Writer::new(&mut room);
            new.write(&mut w);
            let written = w.done().unwrap();
            assert!(written.starts_with(&b));
            let again = Project::read(&Part::new(What::Head, 0), &mut Reader::new(written)).unwrap();
            assert_eq!((again.origin, again.waits), (Some(taken), waits));
        }
    }
}
