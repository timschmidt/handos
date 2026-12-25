//! What a running program gets from HandOS.

use super::Side;
use super::shelf::{LONGEST, Part, Shelf, What};
use crate::keeper::Keeper;
use crate::map::Map;
use crate::organiser::Organiser;
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::{
    self, DateTime, Lock, Maps as _, Moment, Permission, Radio, Report, Sense, Services, System,
};
use hand_apps::strings::Strings;
use hand_rune_abi::bytes::Text;
use hand_rune_abi::calls::Call;
use hand_rune_abi::host::{Answer, Kind, Later, Origin, Pick, Record, Sentence};
use hand_rune_abi::msg::{Compiled, Problem};
use hand_rune_abi::page::Place;

const NOT_YET: &str = "This HandOS cannot do this yet";
/// `gps::here` may take a minute under the open sky.
const SEARCH_MS: u64 = 120_000;

/// The parts of HandOS that answer programs.
pub(crate) struct Around<'a, 'm, F: NorFlash, R> {
    pub organiser: &'a mut Organiser<'m, F>,
    pub keeper: &'a mut Keeper<'m, F>,
    pub map: &'a Map<'m>,
    pub rest: &'a R,
    pub words: &'static Strings,
}

impl<'m, F: NorFlash, R> Around<'_, 'm, F, R> {
    pub fn lend(&mut self) -> Around<'_, 'm, F, R> {
        let Self { organiser, keeper, map, rest, words } = self;
        Around { organiser, keeper, map, rest: *rest, words }
    }
}

/// Answers one program. What belongs to another one cannot be reached.
pub(super) struct Hand<'a, 'm, F: NorFlash, R> {
    pub around: Around<'a, 'm, F, R>,
    pub shelf: &'a mut Shelf,
    pub side: &'a mut Side,
    pub report: &'a mut Report,
    /// 0 for a line of the console, whose program is `reads`.
    pub id: u32,
    pub reads: u32,
    pub ms: u64,
}

/// What a program waits for.
#[derive(Clone, Copy)]
pub(super) enum Wish {
    Place { since: u64 },
    Nothing,
}

impl Wish {
    /// The answer, once there is one.
    pub fn answer(self, map: &Map<'_>, gps: bool, ms: u64) -> Option<Answer<'static>> {
        let Wish::Place { since } = self else { return Some(Answer::Failed(NOT_YET)) };
        match map.fix() {
            Some(f) => Some(Answer::Place(Place { lat: f.at.lat, lon: f.at.lon })),
            None if !gps => Some(Answer::Failed("GPS is off")),
            None if ms.saturating_sub(since) > SEARCH_MS => Some(Answer::Failed("No position was found")),
            None => None,
        }
    }
}

impl<F: NorFlash, R> Hand<'_, '_, F, R> {
    fn no<T>() -> Result<T, Sentence> {
        Err(NOT_YET.into())
    }

    fn may_see_private(&self) -> bool {
        self.allowed(Permission::Private) == Some(true)
    }

    fn allowed(&self, p: Permission) -> Option<bool> {
        let program = self.shelf.get(self.reads)?;
        // Whatever the table says: never for someone else's.
        if p == Permission::Private && program.head.foreign {
            return Some(false);
        }
        program.rows.get(program.row(p, "")?)?.as_ref()?.allowed
    }
}

/// What is not built yet answers with an error, so that an app does not wait
/// for something that never comes.
fn can(call: Call) -> bool {
    use Call::*;
    let asks_owner = matches!(call, UiAsk | UiInput | Permit);
    match call {
        ClockAlarm | ClockCancel | ClockWake | MapShow | BuzzPlay | SoundBeep | SoundPlay | UiBanner | UiBadge
        | NavApp => false,
        // Of all that takes long, only the position is there.
        c => c == GpsHere || asks_owner || !c.waits(),
    }
}

/// Closes what the PIN guards, as the lock does, and wipes the clipboard.
fn shut<F: NorFlash>(keeper: &mut Keeper<'_, F>, organiser: &mut Organiser<'_, F>, side: &mut Side) {
    for l in [Lock::Vault, Lock::Notes] {
        keeper.close(l);
        if !keeper.is_open(l) {
            organiser.lock();
        }
    }
    side.empty_clip();
}

impl<F: NorFlash, R: System> Services for Hand<'_, '_, F, R> {
    fn begins(&mut self, origin: Origin) {
        if origin == Origin::Foreign {
            shut(self.around.keeper, self.around.organiser, self.side);
        }
    }
    fn ended(&mut self, origin: Origin) {
        self.side.later = [None; super::LATER];
        if origin == Origin::Foreign {
            self.side.empty_clip();
        }
    }

    fn can(&self, call: Call) -> bool {
        can(call)
    }

    fn allowed(&self, p: Permission, what: &str) -> Option<bool> {
        if what.is_empty() {
            let yes = Hand::allowed(self, p);
            if yes == Some(true) {
                self.side.note_use(self.shelf.get(self.reads).and_then(|q| q.row(p, "")));
            }
            return yes;
        }
        let program = self.shelf.get(self.reads)?;
        let i = program.row(p, what)?;
        let yes = program.rows.get(i)?.as_ref()?.allowed;
        if yes == Some(true) {
            self.side.note_use(Some(i));
        }
        yes
    }
    fn allow(&mut self, p: Permission, what: &str, yes: bool) {
        // What the owner decides is stored at once. A console has no
        // questions.
        if let Some(program) = self.shelf.get_mut(self.id) {
            program.allow(p, what, yes);
            self.shelf.keep(self.around.organiser, self.id);
        }
    }

    fn records(
        &self,
        kind: Kind,
        pick: Pick<'_>,
        private: bool,
        from: usize,
        put: &mut dyn FnMut(&Record<'_>) -> bool,
    ) {
        // The session has looked at this too.
        let private = private && self.may_see_private();
        self.around.organiser.show_app(kind, pick, private, from, put);
    }
    fn add(&mut self, r: &Record<'_>) -> Result<i64, Sentence> {
        self.around.organiser.add_for_app(r)
    }
    fn change(&mut self, r: &Record<'_>) -> Result<(), Sentence> {
        let private = self.may_see_private();
        self.around.organiser.change_for_app(r, private)
    }
    fn remove(&mut self, kind: Kind, id: i64) -> Result<(), Sentence> {
        let private = self.may_see_private();
        self.around.organiser.remove_for_app(kind, id, private)
    }

    fn load(&self, name: &str, put: &mut dyn FnMut(&[u8])) {
        if let Some(p) = self.shelf.file(self.reads, name) {
            Shelf::read(self.around.organiser, p, put);
        }
    }
    fn store(&mut self, name: &str, data: &[u8]) -> Result<(), Sentence> {
        if data.len() > LONGEST {
            return Err("A file can have 33 KB".into());
        }
        if self.shelf.get(self.id).is_none() || !self.shelf.has_room(self.id, name, data.len()) {
            return Err("The folder of this app is full".into());
        }
        if !self.around.organiser.has_room(data.len()) {
            return Err("The device has no room left for this".into());
        }
        let at = self.around.organiser.utc();
        let old = self.shelf.file(self.id, name).map_or(0, |p| p.id);
        let part = Part { id: old, len: data.len() as u32, at, name: name.into(), ..Part::new(What::File, self.id) };
        let done = self.shelf.put(self.around.organiser, &part, |w| _ = w.raw(data));
        done.map(|_| ()).ok_or_else(|| "This could not be stored".into())
    }
    fn forget(&mut self, name: &str) {
        if let Some(id) = self.shelf.file(self.id, name).map(|p| p.id) {
            self.shelf.delete(self.around.organiser, id);
        }
    }
    fn names(&self, put: &mut dyn FnMut(&str)) {
        self.shelf.of(self.reads, What::File).for_each(|p| put(&p.name));
    }
    fn keep(&mut self, state: &[u8]) {
        if self.shelf.get(self.id).is_some() {
            self.side.set_state(self.id, state, self.ms);
        }
    }

    fn date(&self, day: i64) -> Text<32> {
        let day = services::Day::try_from(day).unwrap_or(0);
        self.around.words.short_date(&DateTime::at(Moment { day, minute: 0 })).as_str().into()
    }
    fn alarm(&mut self, _: i64, _: &str) -> Result<(), Sentence> {
        Self::no()
    }
    fn cancel_alarms(&mut self) {}
    fn wake(&mut self, _: i64) -> Result<(), Sentence> {
        Self::no()
    }

    fn last_place(&self) -> Option<Place> {
        self.around.map.fix().map(|f| Place { lat: f.at.lat, lon: f.at.lon })
    }
    fn show_place(&mut self, _: Place, _: &str) {}
    fn motion(&self) -> Option<[i32; 3]> {
        let [x, y, z] = self.around.rest.reading(Sense::Motion);
        Some([x?, y?, z?])
    }
    fn steps(&self) -> i64 {
        self.around.rest.reading(Sense::Steps)[0].map_or(0, i64::from)
    }
    fn battery(&self) -> i64 {
        self.around.rest.battery().percent.into()
    }
    fn has(&self, part: &str) -> Option<bool> {
        let rest = self.around.rest;
        Some(match part {
            "gps" => rest.radio(Radio::Gps).on.is_some(),
            "lora" => rest.radio(Radio::Mesh).on.is_some(),
            "motion" => self.motion().is_some(),
            "sound" => rest.has(services::Part::Audio),
            "modem" => rest.has(services::Part::Modem),
            _ => return None,
        })
    }
    fn buzz(&mut self, _: &[u16]) {}
    fn beep(&mut self, _: u16, _: u16) {}
    fn play(&mut self, _: &str) -> Result<(), Sentence> {
        Self::no()
    }
    fn clip(&self, put: &mut dyn FnMut(&str)) {
        if !self.side.clip.is_empty() {
            put(&self.side.clip);
        }
    }
    fn set_clip(&mut self, text: &str) {
        self.side.set_clip(text);
    }

    fn banner(&mut self, _: &str) {}
    fn badge(&mut self, _: u16) {}
    fn open_app(&mut self, _: &str) -> bool {
        false
    }

    fn begin(&mut self, number: u32, what: Later<'_>) {
        let wish = if what == Later::Position { Wish::Place { since: self.ms } } else { Wish::Nothing };
        // One that waits for more than this at once waits until it is closed.
        if let Some(free) = self.side.later.iter_mut().find(|l| l.is_none_or(|l| l.0 == number)) {
            *free = Some((number, wish));
        }
    }

    fn printed(&mut self, line: u32, text: &str) {
        self.report.printed(line, text);
    }
    fn problem(&mut self, p: &Problem<'_>) {
        self.report.problem(p);
    }
    fn compiled(&mut self, c: &Compiled) {
        self.report.compiled = Some(*c);
        self.shelf.learn(self.id, c);
    }
}
