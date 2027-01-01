//! Invented programs, and a Rune that only plays its part: it knows the few
//! programs of the design packet by their first line and sends what the real
//! one would send. It sits at the other end of the same link.

use super::Fake;
use crate::bench::{Bench, Memory, Start};
use crate::services::*;
use crate::workshop::title_in;
use core::cell::RefCell;
use core::sync::atomic::AtomicU32;
use hand_rune_abi::bytes::Writer;
use hand_rune_abi::calls::{Call, Permissions};
use hand_rune_abi::host::{Answer, Kind, Later, Origin, Pick, Record as Entry, Sentence};
use hand_rune_abi::link::Link;
use hand_rune_abi::msg::{
    Act, CallHead, Compiled, Event as Did, Problem, Run, SOURCE_MAX, Trouble, from_rune, to_rune,
};
use hand_rune_abi::page::{self, Head, Part, Place as At, Style};
use hand_rune_abi::value::Item;
use hand_ui::{Canvas, Ink, Rect, Str, TextBuf, text};

const PROGRAMS: usize = 16;
const ACCESS: usize = 4;
/// The longest program that the fake can change.
const TEXT: usize = 12 << 10;

const HABITS: &str = include_str!("../../../../design/rune/habits.rn");
const TIP: &str = include_str!("../../../../design/rune/tip.rn");
const DICE: &str = include_str!("../../../../design/rune/dice.rn");
const PLACES: &str = include_str!("../../../../design/rune/places.rn");
const WEATHER: &str = include_str!("../../assets/rune/weather.rn");
const WEEK: &str = include_str!("../../assets/rune/week.rn");
const TIDE: &str = include_str!("../../assets/rune/tide.rn");
const SPROUT: &Icon = include_bytes!("../../assets/rune/habits.icon");

#[derive(Clone, Copy)]
struct Project {
    head: Program,
    /// As the packet has it, until it is changed.
    text: &'static str,
    changed: bool,
    access: [Option<Access>; ACCESS],
    versions: [Option<(Moment, u32)>; 3],
    takes: Takes,
}

/// The projects, and the desk if one was lent.
pub struct Rune {
    list: [Option<Project>; PROGRAMS],
    trashed: Option<(usize, Project)>,
    parcel: Option<Parcel>,
    coming: Option<Project>,
    /// What has come of a file.
    pub arriving: Arriving,
    /// For its sheet, and what it has written.
    pub ask: Option<AppAsk>,
    pub words: Str<240>,
    pub desk: Option<&'static mut Desk>,
}

/// What the programs need beside the [`Fake`] itself.
pub struct Desk {
    bench: Bench,
    /// Without it, the real one has joined the link.
    far: Option<Far>,
    /// Changed programs, by their place in the list.
    texts: [Str<TEXT>; PROGRAMS],
    /// The program in the editor, and the text's number when it was saved.
    open: u32,
    saved: u32,
    /// What starts as soon as the program before has ended.
    next: Option<Next>,
    pocket: Pocket,
    ms: u64,
    /// Something changed that no [`Fake::poll_rune`] has told yet: a drawing
    /// pass takes messages too.
    news: bool,
}

/// What programs left with the system.
struct Pocket {
    /// Asked for by a program, and not answered yet.
    later: Option<(u32, Wish)>,
    /// The state of each program, by its place in the list.
    kept: [Kept; PROGRAMS],
    files: [File; FILES],
    /// The shell has to wipe the clipboard.
    wipe: bool,
}

#[derive(Clone, Copy)]
enum Next {
    Run(u32, bool),
    Line(u32, Str<96>),
}

#[derive(Clone, Copy)]
enum Wish {
    Position,
    Nothing,
}

const KEPT: usize = 4096;
const FILES: usize = 8;

#[derive(Clone, Copy)]
struct Kept {
    len: usize,
    bytes: [u8; KEPT],
}

/// A file of a program: whose, its name, and what is in it.
#[derive(Clone, Copy)]
struct File {
    id: u32,
    name: Str<48>,
    text: Kept,
}

impl Desk {
    /// A desk at which the invented Rune works.
    pub fn new(m: &'static mut Memory) -> Option<Self> {
        let (mut desk, ring) = Self::for_rune(m)?;
        desk.far = Some(Far::new(ring));
        Some(desk)
    }

    /// A desk for the real Rune, which joins the link in this memory. Call
    /// [`Rune::poll`](Fake::poll_rune) as often as something may have come.
    pub fn for_rune(m: &'static mut Memory) -> Option<(Self, &'static [AtomicU32])> {
        let (bench, ring) = Bench::new(m, crate::workshop::shipped())?;
        let nothing = Kept { len: 0, bytes: [0; KEPT] };
        let desk = Self {
            bench,
            far: None,
            texts: [Str::new(); PROGRAMS],
            open: 0,
            saved: 0,
            next: None,
            pocket: Pocket {
                later: None,
                kept: [nothing; PROGRAMS],
                files: [File { id: 0, name: Str::new(), text: nothing }; FILES],
                wipe: false,
            },
            ms: 0,
            news: false,
        };
        Some((desk, ring))
    }
}

fn access(what: Permission, host: &str, allowed: Option<bool>, used: Option<Day>) -> Option<Access> {
    Some(Access { what, host: host.into(), allowed, used })
}

impl Rune {
    /// The program in the trash; there is room for one.
    pub fn thrown(&self) -> Option<Program> {
        self.trashed.as_ref().map(|(_, p)| p.head)
    }

    pub fn forget_thrown(&mut self) {
        self.trashed = None;
    }

    pub(super) fn new() -> Self {
        let mut list = [None; PROGRAMS];
        let all = [
            ("Habits", HABITS, 24, 638, Standing::Runs, 1),
            ("Tip", TIP, 24, 602, Standing::Changed, 3),
            ("Weather", WEATHER, 23, 1100, Standing::Wrong(10), 3),
            ("Places", PLACES, 22, 900, Standing::Runs, 3),
            ("Dice", DICE, 21, 1200, Standing::New, 4),
            ("Week", WEEK, 19, 700, Standing::Runs, 1),
            ("Tide clock", TIDE, 24, 639, Standing::New, 3),
        ];
        for (i, (slot, (name, text, day, minute, standing, category))) in list.iter_mut().zip(all).enumerate() {
            let day = 20_811 - 24 + day;
            let head = Program {
                id: i as u32 + 1,
                name: name.into(),
                lines: text.lines().count() as u32,
                changed: Moment { day, minute },
                standing,
                script: name == "Week",
                in_launcher: name == "Habits",
                category,
                icon: (name == "Habits").then_some(*SPROUT),
                foreign: name == "Tide clock",
                badge: 0,
            };
            let allows = match name {
                "Places" => [access(Permission::Gps, "", Some(true), Some(day)), None, None, None],
                "Week" => [access(Permission::CalendarRead, "", Some(true), Some(day)), None, None, None],
                "Tide clock" => [
                    access(Permission::Gps, "", None, None),
                    access(Permission::Http, "tides.example.org", None, None),
                    None,
                    None,
                ],
                "Weather" => [access(Permission::Http, "wx.example.org", None, None), None, None, None],
                _ => [None; ACCESS],
            };
            let versions = [1140, 1010, 880].map(|m| Some((Moment { day, minute: minute.min(m) }, head.lines)));
            let takes = Takes { memory: 310, limit: 1024, saved: if name == "Dice" { 0 } else { 2048 } };
            *slot = Some(Project { head, text, changed: false, access: allows, versions, takes });
        }
        // It is not here yet: see `receive`.
        let coming = list[6].take();
        Self {
            list,
            trashed: None,
            parcel: None,
            coming,
            arriving: Arriving::Nothing,
            ask: None,
            words: Str::new(),
            desk: None,
        }
    }

    /// An app from somebody arrives by mesh.
    pub fn receive(&mut self) {
        let Some(p) = self.coming.take() else { return };
        (self.list[6], self.parcel) = (
            Some(p),
            Some(Parcel {
                id: p.head.id,
                from: "Sam Bright".into(),
                way: "by mesh".into(),
                at: p.head.changed,
                former: None,
                ..Parcel::default()
            }),
        );
    }

    /// What has come is a newer edition of an app that is here.
    pub fn is_newer(&mut self, id: u32) {
        if let Some(p) = &mut self.parcel {
            p.former = Some(Former { id, proven: true });
        }
        if let Some(p) = self.get_mut(id) {
            p.head.name = "Tide clock".into();
        }
    }

    /// The owner was not asked anything yet.
    pub fn forget_answers(&mut self) {
        for a in self.list.iter_mut().flatten().flat_map(|p| p.access.iter_mut().flatten()) {
            (a.allowed, a.used) = (None, None);
        }
    }

    fn place(&self, id: u32) -> Option<usize> {
        self.list.iter().position(|p| p.is_some_and(|p| p.head.id == id))
    }

    fn get(&self, id: u32) -> Option<&Project> {
        self.list.get(self.place(id)?)?.as_ref()
    }

    fn get_mut(&mut self, id: u32) -> Option<&mut Project> {
        let i = self.place(id)?;
        self.list.get_mut(i)?.as_mut()
    }

    /// Projects as the list shows them: not what waits for a decision.
    fn shown(&self) -> impl Iterator<Item = &Project> {
        let parcel = self.parcel.map_or(0, |p| p.id);
        self.list.iter().flatten().filter(move |p| p.head.id != parcel)
    }

    fn add(&mut self, p: Project) -> Option<u32> {
        let i = self.list.iter().position(Option::is_none)?;
        let all = self.list.iter().chain([&self.coming]);
        let id = all.flatten().map(|p| p.head.id).max().unwrap_or(0) + 1;
        self.list[i] = Some(Project { head: Program { id, ..p.head }, ..p });
        Some(id)
    }

    /// Takes over what was typed.
    fn save(&mut self, now: Moment) {
        let Some(i) = self.desk.as_ref().and_then(|d| self.place(d.open)) else { return };
        let (Some(d), Some(Some(p))) = (self.desk.as_deref_mut(), self.list.get_mut(i)) else { return };
        let ed = &d.bench.shop.ed;
        if ed.revision() == d.saved {
            return;
        }
        d.saved = ed.revision();
        d.texts[i].clear();
        for part in ed.text().parts(0..ed.text().len()) {
            d.texts[i].push_str(part);
        }
        p.changed = true;
        (p.head.lines, p.head.changed) = (d.texts[i].lines().count() as u32, now);
        if p.head.standing != Standing::New {
            p.head.standing = Standing::Changed;
        }
    }
}

impl Fake {
    /// A program as it was sent, with all that it may ask for.
    pub fn install(
        &mut self,
        name: &str,
        source: &str,
        icon: Option<Icon>,
        uses: Permissions,
        foreign: bool,
    ) -> Option<u32> {
        let id = self.create_program(name, source)?;
        let p = self.rune.get_mut(id)?;
        (p.head.icon, p.head.foreign, p.head.in_launcher) = (icon, foreign, true);
        for (slot, what) in p.access.iter_mut().zip(uses.iter()) {
            *slot = access(what, "", None, None);
        }
        Some(id)
    }

    /// Handles what the real Rune sent. True if something changed.
    pub fn poll_rune(&mut self, ms: u64) -> bool {
        if let Some(d) = self.rune.desk.as_deref_mut() {
            d.ms = ms;
        }
        self.pump();
        self.rune.desk.as_deref_mut().is_some_and(|d| core::mem::take(&mut d.news))
    }

    /// The real Rune does not answer any more: end it, call
    /// [`Fake::bury_rune`], and start another one.
    #[must_use]
    pub fn rune_is_dead(&self) -> bool {
        self.rune.desk.as_ref().is_some_and(|d| d.bench.is_dead())
    }

    /// The old Rune is gone.
    pub fn bury_rune(&mut self) {
        let Some(d) = self.rune.desk.take() else { return };
        let (id, pocket) = (d.bench.progress().0, &mut d.pocket);
        d.bench.bury(&mut |report, go| go(&mut Hand::new(self, pocket, report, id)));
        d.news = true;
        self.rune.desk = Some(d);
        self.pump();
    }

    /// Lets both ends of the link work, and writes down how a start ended.
    fn pump(&mut self) {
        let Some(d) = self.rune.desk.take() else { return };
        let (was, mut seen) = (d.bench.progress(), false);
        // What waits starts one round after the end of what ran: a Rune that
        // is dead can be replaced in between.
        let free = d.bench.is_free();
        for _ in 0..if d.far.is_some() { 4 } else { 1 } {
            if let Some(f) = &mut d.far {
                f.step();
            }
            let (id, pocket) = (d.bench.progress().0, &mut d.pocket);
            seen |= d.bench.poll(d.ms, &mut |report, go| go(&mut Hand::new(self, pocket, report, id)));
        }
        if let Some((number, wish)) = d.pocket.later.take() {
            let place = self.fix().map(|f| At { lat: f.at.lat, lon: f.at.lon });
            let done = d.bench.session.answer(
                number,
                match (wish, place) {
                    (Wish::Position, Some(p)) => Answer::Place(p),
                    (Wish::Position, None) => Answer::Failed("GPS is off"),
                    (Wish::Nothing, _) => Answer::Failed("The invented HandOS cannot do this"),
                },
            );
            if !done {
                d.pocket.later = Some((number, wish));
            }
        }
        let (id, now) = d.bench.progress();
        if let Some(p) = self.rune.get_mut(id).filter(|_| was != (id, now)) {
            match now {
                RunState::Refused => {
                    p.head.standing = Standing::Wrong(d.bench.report.flaws().first().map_or(1, |f| f.line + 1));
                }
                RunState::Failed => p.head.standing = Standing::Wrong(d.bench.report.failure.map_or(1, |f| f.line)),
                RunState::Open | RunState::Ended => p.head.standing = Standing::Runs,
                _ => {}
            }
            p.head.script = d.bench.report.compiled.is_some_and(|c| c.script);
        }
        d.news |= seen || was != (id, now);
        let next = d.next.filter(|_| free && d.bench.is_free());
        self.rune.desk = Some(d);
        if let Some(n) = next {
            self.begin(n);
        }
    }

    /// Starts what was asked for, once nothing else runs.
    fn begin(&mut self, next: Next) -> bool {
        let hours24 = self.pref(Pref::Hours24) != 0;
        let (Next::Run(id, _) | Next::Line(id, _)) = next;
        let Some(d) = self.rune.desk.take() else { return false };
        d.next = None;
        let place = self.rune.place(id);
        let program = place.and_then(|i| self.rune.list[i]);
        let mut started = false;
        if let (Some(i), Some(p)) = (place, program) {
            let edited = !matches!(next, Next::Run(_, false));
            let text = if p.changed && (edited || p.text.is_empty()) { &d.texts[i] } else { p.text };
            let mut uses = Permissions::default();
            if p.head.foreign || d.far.is_some() {
                p.access.iter().flatten().for_each(|a| uses.set(a.what, true));
            } else {
                // One's own may ask for everything: only the compiler knows
                // for what it does, and each thing is asked for once.
                Permission::ALL.into_iter().for_each(|a| uses.set(a, true));
            }
            let (state, pocket) = (d.pocket.kept[i], &mut d.pocket);
            let start = Start {
                id,
                name: &p.head.name,
                state: state.bytes.get(..state.len).unwrap_or(&[]),
                seed: d.ms ^ 7,
                hours24,
                uses,
                origin: if p.head.foreign { Origin::Foreign } else { Origin::Own },
                wake: false,
                line: if let Next::Line(_, l) = &next { Some(l) } else { None },
            };
            started = d.bench.set_source([text])
                && d.bench.start(&start, &mut |report, go| go(&mut Hand::new(self, pocket, report, id)));
        }
        self.rune.desk = Some(d);
        started
    }

    /// Starts it now, or as soon as what runs has ended.
    fn start(&mut self, next: Next) -> bool {
        self.close_program();
        let Some(d) = self.rune.desk.as_deref_mut() else { return false };
        if !d.bench.is_free() {
            d.next = Some(next);
            return true;
        }
        let started = self.begin(next);
        self.pump();
        started
    }
}

impl Programs for Fake {
    fn programs(&self) -> usize {
        self.rune.shown().count()
    }
    fn program(&self, i: usize) -> Option<Program> {
        // The place of one is the number of those that are newer.
        let newer = |p: &Project| {
            let key = |q: &Project| (q.head.changed, q.head.id);
            self.rune.shown().filter(|q| key(q) > key(p)).count()
        };
        self.rune.shown().find(|p| newer(p) == i).map(|p| p.head)
    }
    fn program_by(&self, id: u32) -> Option<Program> {
        self.rune.get(id).map(|p| p.head)
    }
    fn title_of(&mut self, id: u32) -> Option<Str<24>> {
        let i = self.rune.place(id)?;
        let p = self.rune.list[i].as_ref()?;
        let text = match self.rune.desk.as_deref() {
            Some(d) if p.changed => &*d.texts[i],
            _ => p.text,
        };
        title_in(text).map(Into::into)
    }
    fn create_program(&mut self, name: &str, source: &str) -> Option<u32> {
        if source.len() > TEXT {
            return None;
        }
        let head = Program {
            name: name.into(),
            lines: source.lines().count() as u32,
            changed: self.now.moment(),
            category: 3,
            ..Program::default()
        };
        let p = Project {
            head,
            text: "",
            changed: true,
            access: [None; ACCESS],
            versions: [None; 3],
            takes: Takes { limit: 1024, ..Takes::default() },
        };
        let id = self.rune.add(p)?;
        let i = self.rune.place(id)?;
        if let Some(d) = self.rune.desk.as_deref_mut() {
            // Not by way of the stack: the interface has 36 KB of it.
            d.texts[i].clear();
            d.texts[i].push_str(source);
        }
        Some(id)
    }
    fn take_sample(&mut self, i: usize) -> Option<u32> {
        let sample = hand_samples::SAMPLES.get(i)?;
        let id = self.create_program(sample.says("name"), "")?;
        let place = self.rune.place(id)?;
        let Self { rune, media, .. } = self;
        let text = media.unpack(sample)?;
        let p = rune.get_mut(id)?;
        (p.head.icon, p.head.in_launcher, p.head.lines) = (Some(*sample.icon), true, text.lines().count() as u32);
        if let Some(d) = rune.desk.as_deref_mut() {
            d.texts[place].push_str(text);
        }
        Some(id)
    }
    fn duplicate_program(&mut self, id: u32) -> Option<u32> {
        let from = self.rune.place(id)?;
        let mut p = *self.rune.get(id)?;
        p.head.name = text!("{} 2", p.head.name);
        (p.head.changed, p.head.in_launcher) = (self.now.moment(), false);
        let new = self.rune.add(p)?;
        let to = self.rune.place(new)?;
        if let Some(d) = self.rune.desk.as_deref_mut() {
            d.texts[to] = d.texts[from];
        }
        Some(new)
    }
    fn trash_program(&mut self, id: u32) {
        let Some(i) = self.rune.place(id) else { return };
        self.rune.trashed = self.rune.list[i].take().map(|p| (i, p));
        if let Some(d) = self.rune.desk.as_deref_mut().filter(|d| d.open == id) {
            d.open = 0;
        }
    }
    fn restore_program(&mut self, id: u32) -> bool {
        // Another may have taken its place.
        let free = |list: &[Option<Project>], i: usize| list.get(i).is_some_and(Option::is_none);
        let list = &mut self.rune.list;
        if let Some((i, p)) = self.rune.trashed.take_if(|t| t.1.head.id == id && free(&list[..], t.0)) {
            list[i] = Some(p);
        }
        self.rune.trashed.is_none()
    }
    fn dress_program(&mut self, id: u32, name: &str, icon: Option<Icon>, category: u8) {
        if let Some(p) = self.rune.get_mut(id) {
            (p.head.name, p.head.icon, p.head.category) = (name.into(), icon, category);
        }
    }
    fn set_in_launcher(&mut self, id: u32, on: bool) {
        if let Some(p) = self.rune.get_mut(id) {
            p.head.in_launcher = on;
        }
    }
    fn adopt_program(&mut self, id: u32) {
        if let Some(p) = self.rune.get_mut(id) {
            p.head.foreign = false;
        }
    }
    fn came(&self, id: u32) -> Option<Came> {
        // The one that arrives, whoever has it now.
        let p = self.rune.get(id).filter(|p| p.head.id == 7)?;
        let taken = (!p.head.foreign).then(|| self.now.moment());
        let (from, way) = ("Sam Bright".into(), "by mesh".into());
        Some(Came { from, way, at: p.head.changed, changed: p.changed, taken })
    }
    fn version_of(&self, id: u32, i: usize) -> Option<(Moment, u32)> {
        *self.rune.get(id)?.versions.get(i)?
    }
    fn restore_version(&mut self, id: u32, _: usize) {
        // They all have the first text.
        let now = self.now.moment();
        if let Some(p) = self.rune.get_mut(id).filter(|p| !p.text.is_empty()) {
            (p.changed, p.head.changed, p.head.lines) = (false, now, p.text.lines().count() as u32);
            p.head.standing = Standing::Changed;
        }
        if let Some(d) = self.rune.desk.as_deref_mut().filter(|d| d.open == id) {
            d.open = 0;
        }
    }
    fn access(&self, id: u32, i: usize) -> Option<Access> {
        *self.rune.get(id)?.access.get(i)?
    }
    fn set_access(&mut self, id: u32, i: usize, on: bool) {
        if let Some(Some(a)) = self.rune.get_mut(id).and_then(|p| p.access.get_mut(i)) {
            a.allowed = Some(on);
        }
    }
    fn needs(&self, id: u32) -> Takes {
        self.rune.get(id).map_or(Takes::default(), |p| p.takes)
    }
    fn parcel(&self) -> Option<Parcel> {
        self.rune.parcel
    }
    fn keep_parcel(&mut self, keep: bool) -> bool {
        let parcel = self.rune.parcel.take();
        if let Some(p) = parcel.filter(|p| p.file && !keep) {
            self.rune.list.iter_mut().for_each(|l| _ = l.take_if(|l| l.head.id == p.id));
            return true;
        }
        if let Some(p) = parcel.filter(|_| !keep) {
            self.trash_program(p.id);
        }
        parcel.is_some()
    }
    fn open_app_file(&mut self, _: usize) -> bool {
        self.rune.receive();
        if let Some(p) = &mut self.rune.parcel {
            (p.from, p.way, p.bytes, p.file) = ("".into(), "the card".into(), 662, true);
        }
        self.rune.parcel.is_some()
    }
    fn arriving(&self) -> Arriving {
        self.rune.arriving
    }
    fn save_app_file(&mut self, id: u32) -> bool {
        self.rune.get(id).is_some()
    }
    fn clear_data(&mut self, id: u32) {
        if self.rune.desk.as_ref().is_some_and(|d| d.bench.progress().0 == id) {
            self.close_program();
        }
        let Some(i) = self.rune.place(id) else { return };
        if let Some(p) = &mut self.rune.list[i] {
            p.takes.saved = 0;
        }
        if let Some(d) = self.rune.desk.as_deref_mut() {
            d.pocket.kept[i].len = 0;
            d.pocket.files.iter_mut().filter(|f| f.id == id).for_each(|f| f.id = 0);
        }
    }

    fn edit_program(&mut self, id: u32) -> bool {
        let Some(i) = self.rune.place(id) else { return false };
        let (Some(p), Some(d)) = (&self.rune.list[i], self.rune.desk.as_deref_mut()) else { return false };
        if d.open == id {
            return true;
        }
        let shop = &mut d.bench.shop;
        shop.ed.clear();
        if shop.ed.load(if p.changed { &d.texts[i] } else { p.text }).is_err() {
            return false;
        }
        shop.opened();
        (d.open, d.saved) = (id, shop.ed.revision());
        true
    }
    fn reference(&self) -> hand_reference::Reference<'static> {
        crate::workshop::shipped()
    }
    fn workshop(&mut self, f: &mut dyn FnMut(&mut crate::workshop::Workshop<'static>)) {
        if let Some(d) = self.rune.desk.as_deref_mut() {
            f(&mut d.bench.shop);
        }
        self.rune.save(self.now.moment());
    }

    fn run_program(&mut self, id: u32, edited: bool) -> bool {
        self.start(Next::Run(id, edited))
    }
    fn close_program(&mut self) {
        if let Some(d) = self.rune.desk.as_deref_mut() {
            d.next = None;
            if !d.bench.is_free() {
                d.bench.session.close(d.ms);
            }
        }
        self.pump();
    }
    fn progress(&self) -> (u32, RunState) {
        let Some(d) = &self.rune.desk else { return Default::default() };
        match d.next {
            Some(Next::Run(id, _)) => (id, RunState::Starting),
            _ => d.bench.progress(),
        }
    }
    fn stage(&mut self, f: Play<'_>) {
        if let Some(d) = self.rune.desk.take() {
            let id = d.bench.progress().0;
            let mut hand = Hand::new(self, &mut d.pocket, &mut d.bench.report, id);
            f(&mut d.bench.session, &mut d.bench.view, &mut hand, &mut Paper);
            self.rune.desk = Some(d);
        }
        self.pump();
    }
    fn report(&self) -> Option<&Report> {
        self.rune.desk.as_ref().map(|d| &d.bench.report)
    }
    fn clear_output(&mut self) {
        if let Some(d) = self.rune.desk.as_deref_mut() {
            d.bench.report.clear();
        }
    }
    fn work_out(&mut self, id: u32, line: &str) -> bool {
        const KNOWN: [(&str, &str); 6] = [
            ("s.habits.len()", "4"),
            ("s.habits[0].name", "\"Stretch\""),
            ("clock::date(clock::today() + 7)", "\"Thu 31 Dec\""),
            ("s.habits.iter().filter(|h| h.days > 5).count()", "2"),
            ("2 * 1.5", "!Expected number type, but found `::std::f64`"),
            ("s.habits[1]", "#{ days: 6, last: 20811, name: \"Walk\" }"),
        ];
        if self.rune.desk.as_ref().is_some_and(|d| d.far.is_none()) {
            return self.start(Next::Line(id, line.into()));
        }
        let Some(d) = self.rune.desk.as_deref_mut() else { return false };
        let answer = KNOWN.iter().find(|k| k.0 == line).map_or("!The invented Rune cannot work this out", |k| k.1);
        let wrong = answer.starts_with('!');
        d.bench.report.talk(line, answer.trim_start_matches('!'), wrong);
        true
    }
    fn stranger_runs(&self) -> bool {
        self.rune.desk.as_ref().is_some_and(|d| d.bench.session.origin() == Some(Origin::Foreign))
    }
    fn share_clip(&mut self, _: Option<&str>) {}
    fn clip_news(&mut self, f: &mut dyn FnMut(Option<&str>)) {
        if self.rune.desk.as_deref_mut().is_some_and(|d| core::mem::take(&mut d.pocket.wipe)) {
            f(None);
        }
    }
    fn cover_program(&mut self, _: bool) {}
    fn banner_news(&mut self) -> Option<(u32, Str<64>)> {
        self.banner.take()
    }
    fn way_news(&mut self) -> Option<(crate::Id, u32)> {
        None
    }
    fn app_ask(&self) -> Option<(u32, AppAsk)> {
        self.rune.ask.map(|a| (1, a))
    }
    fn ask_text(&mut self) -> Option<&mut dyn TextBuf> {
        Some(&mut self.rune.words)
    }
    fn give(&mut self, _: Give<'_>) {
        self.rune.ask = None;
    }
    fn show_ask(&mut self, _: Option<crate::Id>, _: Option<crate::Id>) {}
}

/// The fake has no maps.
struct Paper;

impl MapPainter for Paper {
    fn paint(&mut self, c: &mut Canvas<'_>, r: Rect, _: &page::Map<'_>) {
        c.fill(r, Ink::White);
    }
}

/// Answers the program, from the fake's own records. It cannot change them.
struct Hand<'a> {
    sys: RefCell<&'a mut Fake>,
    pocket: &'a mut Pocket,
    report: &'a mut Report,
    id: u32,
}

const DAY: i64 = 86_400;

impl<'a> Hand<'a> {
    fn new(sys: &'a mut Fake, pocket: &'a mut Pocket, report: &'a mut Report, id: u32) -> Self {
        Self { sys: RefCell::new(sys), pocket, report, id }
    }

    fn no<T>() -> Result<T, Sentence> {
        Err("The invented HandOS cannot do this".into())
    }

    fn file(&self, name: &str) -> Option<usize> {
        self.pocket.files.iter().position(|f| f.id == self.id && &*f.name == name)
    }
}

fn on_day(day: Day, e: &Event) -> Entry<'_> {
    let at = |minutes: u16| i64::from(day) * DAY + i64::from(minutes) * 60;
    Entry::Event { id: e.id.into(), title: &e.title, start: at(e.from), end: at(e.to), place: &e.place, note: &e.note }
}

impl Services for Hand<'_> {
    fn can(&self, call: Call) -> bool {
        use Call::*;
        // The invented records answer, and the position; not the parts of a
        // device.
        match call {
            ClockAlarm | ClockCancel | ClockWake | MapShow | MotionNow | MotionSteps | BuzzPlay | SoundBeep
            | SoundPlay | ClipGet | ClipSet | UiBanner | UiBadge | NavApp => false,
            GpsHere | UiAsk | UiInput | Permit => true,
            c => !c.waits(),
        }
    }
    fn begins(&mut self, origin: Origin) {
        if origin == Origin::Foreign {
            for l in [Lock::Vault, Lock::Notes] {
                self.sys.get_mut().close(l);
            }
            self.pocket.wipe = true;
        }
    }
    fn ended(&mut self, origin: Origin) {
        self.pocket.wipe |= origin == Origin::Foreign;
    }
    fn allowed(&self, p: Permission, what: &str) -> Option<bool> {
        self.sys.borrow().rune.get(self.id)?.access.iter().flatten().find(|a| a.what == p && &*a.host == what)?.allowed
    }
    fn allow(&mut self, p: Permission, what: &str, yes: bool) {
        let Some(program) = self.sys.get_mut().rune.get_mut(self.id) else { return };
        let old = program
            .access
            .iter()
            .position(|a| a.is_some_and(|a| a.what == p && (a.host.is_empty() || &*a.host == what)));
        let Some(i) = old.or_else(|| program.access.iter().position(Option::is_none)) else { return };
        program.access[i] = access(p, what, Some(yes), None);
    }
    fn records(&self, kind: Kind, pick: Pick<'_>, _: bool, from: usize, put: &mut dyn FnMut(&Entry<'_>) -> bool) {
        let mut sys = self.sys.borrow_mut();
        let has = |s: &str, what: &str| {
            let (s, what): (Str<64>, Str<64>) = (s.into(), what.into());
            s.as_bytes().windows(what.len().max(1)).any(|w| w.eq_ignore_ascii_case(what.as_bytes()))
        };
        let fits = |id: u32, title: &str| match pick {
            Pick::All | Pick::Day(_) => true,
            Pick::Id(i) => i == i64::from(id),
            Pick::Find(what) => has(title, what),
        };
        let mut skip = from;
        // False when it is full.
        let mut give = |e: &Entry<'_>| {
            if skip > 0 {
                skip -= 1;
                return true;
            }
            put(e)
        };
        match (kind, pick) {
            (Kind::Event, Pick::Day(day)) => {
                let day = day as Day;
                _ = (0..).map_while(|i| sys.event(day, i)).all(|e| give(&on_day(day, &e)));
            }
            (Kind::Event, _) => {
                // Those of the next weeks, each once.
                let today = sys.now().moment().day;
                let mut seen = [0; 40];
                let mut count = 0;
                for day in today..today + 60 {
                    for e in (0..).map_while(|i| sys.event(day, i)) {
                        if seen.contains(&(e.id + 1)) || count == seen.len() || !fits(e.id, &e.title) {
                            continue;
                        }
                        (seen[count], count) = (e.id + 1, count + 1);
                        if !give(&on_day(day, &e)) {
                            return;
                        }
                    }
                }
            }
            (Kind::Contact, _) => {
                let rows = (0..sys.contacts()).filter_map(|i| sys.contact_row(i));
                _ = rows.filter(|c| fits(c.id, &c.name)).all(|c| {
                    give(&Entry::Contact {
                        id: c.id.into(),
                        name: &c.name,
                        phone: &c.reach,
                        email: "",
                        mesh: "",
                        note: "",
                    })
                });
            }
            (Kind::Task, _) => {
                let rows = (0..sys.tasks()).filter_map(|i| sys.task_row(i));
                _ = rows.filter(|t| fits(t.id, &t.title)).all(|t| {
                    let (id, due) = (t.id.into(), t.due.map(i64::from));
                    give(&Entry::Task { id, title: &t.title, done: t.done, due, priority: t.priority.into(), note: "" })
                });
            }
            (Kind::Note, _) => {
                for i in 0..sys.notes() {
                    let Some(n) = sys.note(i).filter(|n| !n.private && fits(n.id, &n.title)) else { continue };
                    let Some(text) = sys.note_text(n.id) else { continue };
                    if !give(&Entry::Note { id: n.id.into(), title: &n.title, text: text.text() }) {
                        return;
                    }
                }
            }
        }
    }
    fn add(&mut self, _: &Entry<'_>) -> Result<i64, Sentence> {
        Self::no()
    }
    fn change(&mut self, _: &Entry<'_>) -> Result<(), Sentence> {
        Self::no()
    }
    fn remove(&mut self, _: Kind, _: i64) -> Result<(), Sentence> {
        Self::no()
    }
    fn load(&self, name: &str, put: &mut dyn FnMut(&[u8])) {
        if let Some(i) = self.file(name) {
            let t = &self.pocket.files[i].text;
            put(t.bytes.get(..t.len).unwrap_or(&[]));
        }
    }
    fn store(&mut self, name: &str, data: &[u8]) -> Result<(), Sentence> {
        let i = self.file(name).or_else(|| self.pocket.files.iter().position(|f| f.id == 0));
        let (Some(i), true) = (i, data.len() <= KEPT) else { return Err("The folder of this app is full".into()) };
        let f = &mut self.pocket.files[i];
        (f.id, f.name, f.text.len) = (self.id, name.into(), data.len());
        f.text.bytes[..data.len()].copy_from_slice(data);
        Ok(())
    }
    fn forget(&mut self, name: &str) {
        if let Some(i) = self.file(name) {
            self.pocket.files[i].id = 0;
        }
    }
    fn names(&self, put: &mut dyn FnMut(&str)) {
        self.pocket.files.iter().filter(|f| f.id == self.id).for_each(|f| put(&f.name));
    }
    fn keep(&mut self, state: &[u8]) {
        let Some(i) = self.sys.get_mut().rune.place(self.id).filter(|_| state.len() <= KEPT) else { return };
        let k = &mut self.pocket.kept[i];
        k.len = state.len();
        k.bytes[..state.len()].copy_from_slice(state);
        if let Some(p) = self.sys.get_mut().rune.get_mut(self.id) {
            p.takes.saved = state.len() as u32;
        }
    }
    fn date(&self, day: i64) -> hand_rune_abi::bytes::Text<32> {
        let at = DateTime::at(Moment { day: day as Day, minute: 0 });
        crate::strings::EN.short_date(&at).as_str().into()
    }
    fn alarm(&mut self, _: i64, _: &str) -> Result<(), Sentence> {
        Self::no()
    }
    fn cancel_alarms(&mut self) {}
    fn wake(&mut self, _: i64) -> Result<(), Sentence> {
        Self::no()
    }
    fn last_place(&self) -> Option<At> {
        self.sys.borrow().fix().map(|f| At { lat: f.at.lat, lon: f.at.lon })
    }
    fn show_place(&mut self, _: At, _: &str) {}
    fn motion(&self) -> Option<[i32; 3]> {
        None
    }
    fn steps(&self) -> i64 {
        0
    }
    fn battery(&self) -> i64 {
        self.sys.borrow().battery().percent.into()
    }
    fn has(&self, part: &str) -> Option<bool> {
        match part {
            "gps" | "lora" => Some(true),
            "motion" => Some(false),
            "sound" => Some(!self.sys.borrow().modem),
            "modem" => Some(self.sys.borrow().modem),
            _ => None,
        }
    }
    fn buzz(&mut self, _: &[u16]) {}
    fn beep(&mut self, _: u16, _: u16) {}
    fn play(&mut self, _: &str) -> Result<(), Sentence> {
        Self::no()
    }
    fn clip(&self, _: &mut dyn FnMut(&str)) {}
    fn set_clip(&mut self, _: &str) {}
    fn banner(&mut self, _: &str) {}
    fn badge(&mut self, _: u16) {}
    fn open_app(&mut self, _: &str) -> bool {
        false
    }
    fn begin(&mut self, number: u32, what: Later<'_>) {
        self.pocket.later = Some((number, if what == Later::Position { Wish::Position } else { Wish::Nothing }));
    }
    fn printed(&mut self, line: u32, text: &str) {
        self.report.printed(line, text);
    }
    fn problem(&mut self, p: &Problem<'_>) {
        self.report.problem(p);
    }
    fn compiled(&mut self, c: &Compiled) {
        self.report.compiled = Some(*c);
        if let Some(p) = self.sys.get_mut().rune.get_mut(self.id) {
            p.takes.memory = c.peak / 1024;
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum App {
    Habits,
    Places,
    Tide,
    Week,
    Other,
}

const HABIT_ROWS: [(&str, i32, bool); 4] =
    [("Stretch", 12, true), ("Walk", 6, true), ("Read 20 pages", 3, false), ("No sugar", 0, false)];

/// The other end of the link: a Rune that is only invented, for whoever has
/// no real one.
pub struct Far {
    inbox: [u8; SOURCE_MAX + 4096],
    /// Apart from the inbox, so that a message is read where it lies.
    mind: Mind,
}

struct Mind {
    ring: &'static [AtomicU32],
    app: App,
    /// It asks for a habit that is not there.
    slip: Option<u32>,
    run: u32,
    seen: u32,
    habits: [Option<(Str<24>, i32, bool)>; 6],
}

impl Far {
    #[must_use]
    pub fn new(ring: &'static [AtomicU32]) -> Self {
        let habits = [0, 1, 2, 3, 4, 5].map(|i| HABIT_ROWS.get(i).map(|h| (h.0.into(), h.1, h.2)));
        let mind = Mind { ring, app: App::Other, slip: None, run: 0, seen: 0, habits };
        Self { inbox: [0; SOURCE_MAX + 4096], mind }
    }

    /// Reads what HandOS sent, and answers.
    ///
    /// Only where there is no Rune, so never on the device, whose interface has
    /// a stack of 36 KB. This once took all of that with a copy of the inbox,
    /// and inlined into its caller it did so there although nobody called it.
    #[inline(never)]
    pub fn step(&mut self) {
        let Self { inbox, mind } = self;
        let Ok(link) = Link::join(mind.ring) else { return };
        while let Ok(Some((kind, len))) = link.receive(inbox) {
            mind.take(kind, inbox.get(..len).unwrap_or(&[]));
        }
        if mind.run != 0 && link.stopped() == mind.run {
            mind.end(true);
        }
    }
}

impl Desk {
    /// The running app changes by itself, as by a timer: its first row goes.
    pub fn first_row_goes(&mut self) {
        if let Some(Far { mind, .. }) = &mut self.far {
            mind.event(Act::RowMenu(0, 0, 0));
        }
    }
}

impl Mind {
    fn send(&self, kind: u16, f: impl FnOnce(&mut Writer<'_>)) {
        let mut buf = [0; 1536];
        let mut w = Writer::new(&mut buf);
        w.u32(self.run);
        f(&mut w);
        if let (Ok(link), Some(b)) = (Link::join(self.ring), w.done()) {
            _ = link.send(kind, &[b]);
        }
    }

    fn problem(&self, p: &Problem<'_>) {
        let mut buf = [0; 512];
        let mut w = Writer::new(&mut buf);
        Problem { run: self.run, file: "main.rn", ..*p }.write(&mut w);
        if let (Ok(link), Some(b)) = (Link::join(self.ring), w.done()) {
            _ = link.send(from_rune::PROBLEM, &[b]);
        }
    }

    fn end(&mut self, well: bool) {
        self.send(from_rune::ENDED, |w| _ = w.bool(well));
        self.run = 0;
    }

    fn take(&mut self, kind: u16, b: &[u8]) {
        match kind {
            to_rune::RUN => {
                if let Some(run) = Run::read(b) {
                    self.begin(&run);
                }
            }
            to_rune::CLOSE if self.run != 0 => self.end(true),
            to_rune::EVENT if self.run != 0 => {
                if let Some(e) = Did::read(b) {
                    self.seen = e.number;
                    self.event(e.act);
                }
            }
            _ => {}
        }
    }

    fn begin(&mut self, run: &Run<'_>) {
        let source = run.source;
        (self.run, self.seen) = (run.run, 0);
        let is = |name: &str| source.strip_prefix("// ").is_some_and(|s| s.starts_with(name));
        self.app = match () {
            () if is("Habits") => App::Habits,
            () if is("Places") => App::Places,
            () if is("Tide clock") => App::Tide,
            () if is("Week") => App::Week,
            () => App::Other,
        };
        let line = |what: &str| source.lines().position(|l| l.contains(what)).map(|n| n as u32 + 1);
        self.slip = line("s.habits[i + 1]");
        let mut wrong = false;
        for (what, near, text) in
            [("hours", "in hours {", "No local variable `hours`"), ("HTU", "json(HTU)", "Missing item HTU")]
        {
            let Some(n) = line(near) else { continue };
            let column = source.lines().nth(n as usize - 1).and_then(|l| l.find(what)).unwrap_or(0) as u32 + 1;
            let length = what.len() as u32;
            self.problem(&Problem { trouble: Trouble::Compile, line: n, column, length, text, ..Problem::default() });
            wrong = true;
        }
        if wrong {
            return self.end(false);
        }
        // Its data is from before the text asked for this.
        let misses = line("h.before");
        let asks = source.contains("ui::ask");
        let script = self.app == App::Week;
        let mut buf = [0; 64];
        let mut w = Writer::new(&mut buf);
        Compiled { run: self.run, uses: 0, script, wakes: false, took: 90, peak: 200_000, kept: 90_000 }.write(&mut w);
        if let (Ok(link), Some(b)) = (Link::join(self.ring), w.done()) {
            _ = link.send(from_rune::COMPILED, &[b]);
        }
        if script {
            for (n, s) in [
                (8, "Thu 24 Dec: 3"),
                (8, "Fri 25 Dec: 0"),
                (8, "Sat 26 Dec: 1"),
                (8, "Sun 27 Dec: 0"),
                (11, "4 in four days"),
            ] {
                self.send(from_rune::PRINT, |w| _ = w.u32(n).text(s));
            }
            return self.end(true);
        }
        if let Some(line) = misses {
            let (text, trace) = ("Missing index by static string slot `10`", "called from line 11\n");
            let trouble = Trouble::Fault;
            self.problem(&Problem { trouble, line, column: 14, length: 8, text, trace, ..Problem::default() });
            return self.end(false);
        }
        self.page();
        if asks {
            let mut buf = [0; 128];
            let mut w = Writer::new(&mut buf);
            CallHead { run: self.run, number: 1, function: Call::UiAsk as u16, args: 2 }.write(&mut w);
            w.item(Item::Text("Fetch the tides of next week too?")).item(Item::Text("Fetch"));
            if let (Ok(link), Some(b)) = (Link::join(self.ring), w.done()) {
                _ = link.send(from_rune::CALL, &[b]);
            }
        }
        if self.app == App::Places {
            let mut buf = [0; 64];
            let mut w = Writer::new(&mut buf);
            CallHead { run: self.run, number: 1, function: Call::Permit as u16, args: 2 }.write(&mut w);
            w.item(Item::Int(Permission::Gps as i64)).item(Item::Text(""));
            if let (Ok(link), Some(b)) = (Link::join(self.ring), w.done()) {
                _ = link.send(from_rune::CALL, &[b]);
            }
        }
    }

    fn page(&self) {
        let (title, buttons): (&str, &[&str]) = match self.app {
            App::Habits => ("Habits", &["Add"]),
            App::Places => ("Places", &["Pin here"]),
            App::Tide => ("Tide clock", &["Fetch"]),
            _ => ("An app", &[]),
        };
        let mut buf = [0; 1536];
        let mut w = Writer::new(&mut buf);
        Head { run: self.run, shape: self.app as u32 + 1, place: 1, seen: self.seen, flags: 0, title }.write(&mut w);
        w.u8(0).u16(0).u8(buttons.len() as u8);
        for b in buttons {
            w.text(b);
        }
        w.u8(0).u16(1);
        w.sized(|w| match self.app {
            App::Habits => {
                page::write_list(w, (false, true), (1, |w| _ = w.text("Delete")), "None yet. Press Add.", |w| {
                    for (name, days, on) in self.habits.iter().flatten() {
                        let sub: Str<16> = text!("{days} days");
                        page::Row { text: name, sub: &sub, ticked: Some(*on), ..page::Row::default() }.write(w);
                    }
                    self.habits.iter().flatten().count() as u16
                })
            }
            App::Places => page::write_map(w, None, 0, (0, |_| {}), (0, |_| {})),
            App::Tide => Part::Text { style: Style::Big, text: "14:05" }.write(w),
            _ => Part::Text { style: Style::Plain, text: "The invented Rune does not know this program." }.write(w),
        });
        if let (Ok(link), Some(b)) = (Link::join(self.ring), w.done()) {
            _ = link.send(from_rune::PAGE, &[b]);
        }
    }

    fn event(&mut self, act: Act<'_>) {
        let count = self.habits.iter().flatten().count();
        match (self.app, act) {
            (App::Habits, Act::Tick(_, row)) => {
                if let Some(line) = self.slip.filter(|_| usize::from(row) + 1 >= count) {
                    let text: Str<64> = text!("Type `::std::vec::Vec` missing integer index `{}`", row + 1);
                    let p = Problem {
                        trouble: Trouble::Fault,
                        line,
                        column: 13,
                        length: 15,
                        text: &text,
                        ..Problem::default()
                    };
                    self.problem(&p);
                    return self.end(false);
                }
                if let Some(Some((_, days, on))) = self.habits.get_mut(usize::from(row)) {
                    *days += if *on { -1 } else { 1 };
                    *on = !*on;
                }
            }
            (App::Habits, Act::RowMenu(_, row, _)) if usize::from(row) < count => {
                self.habits[row.into()..].rotate_left(1);
                self.habits[count - 1] = None;
            }
            // Nothing answers any more.
            (App::Tide, Act::Button(_)) => return self.send(from_rune::SLOW, |w| _ = w.u32(10)),
            _ => {}
        }
        self.page();
    }
}
