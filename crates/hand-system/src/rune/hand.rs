//! What a running program gets from HandOS.

use super::shelf::{Bell, LONGEST, Part, Shelf, What};
use super::{Order, Side};
use crate::bare::Rest;
use crate::fetch::{Got, Line, reason};
use crate::keeper::Keeper;
use crate::map::Map;
use crate::organiser::Organiser;
use embassy_sync::blocking_mutex::raw::RawMutex;
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::{
    self, AppAsk, DateTime, Flag, LatLon, Lock, Maps as _, Moment, Permission, Pin, Pref, Radio, Report, Sense,
    Services, World,
};
use hand_apps::strings::Strings;
use hand_apps::{Id, app_by_name};
use hand_rune_abi::bytes::Text;
use hand_rune_abi::calls::Call;
use hand_rune_abi::host::{Answer, Kind, Later, Origin, Pick, Record, Sentence, Session};
use hand_rune_abi::msg::{Compiled, Problem, Trouble};
use hand_rune_abi::page::Place;
use hand_ui::{Str, text};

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
    /// Only its `wake` runs, without a screen.
    pub wakes: bool,
}

/// What a program waits for.
#[derive(Clone, Copy)]
pub(super) enum Wish {
    Place {
        since: u64,
    },
    /// The request with this number, which [`Web`] keeps.
    Web(u32),
    /// It cannot be done, for this reason.
    Refused(&'static str),
}

/// Requests that can wait for the network at once.
const ASKS: usize = 3;
/// The longest text to send.
const BODY: usize = 8 << 10;

struct Request {
    /// 0 for a free place.
    serial: u32,
    url: Str<1024>,
    body: Str<BODY>,
    post: bool,
    /// The task on the network has it.
    sent: bool,
}

/// What programs want from the network. There is one answer at a time.
pub(super) struct Web {
    asks: [Request; ASKS],
    serial: u32,
    pub online: bool,
}

impl Web {
    pub const fn new() -> Self {
        const FREE: Request = Request { serial: 0, url: Str::new(), body: Str::new(), post: false, sent: false };
        Self { asks: [FREE; ASKS], serial: 0, online: false }
    }

    fn add(&mut self, url: &str, body: Option<&str>) -> Wish {
        if url.len() > 1024 {
            return Wish::Refused("The address is too long");
        }
        if body.is_some_and(|b| b.len() > BODY) {
            return Wish::Refused("A text to send can have 8 KB");
        }
        let Some(free) = self.asks.iter_mut().find(|a| a.serial == 0) else {
            return Wish::Refused("Too many requests at once");
        };
        self.serial = self.serial.wrapping_add(1).max(1);
        free.url.clear();
        free.url.push_str(url);
        free.body.clear();
        free.body.push_str(body.unwrap_or(""));
        (free.serial, free.post, free.sent) = (self.serial, body.is_some(), false);
        Wish::Web(self.serial)
    }

    fn free(&mut self, serial: u32) {
        if let Some(a) = self.asks.iter_mut().find(|a| a.serial == serial) {
            a.serial = 0;
            // They can hold a password.
            a.url.wipe();
            a.body.wipe();
        }
    }
}

impl Side {
    fn waits_for(&self, serial: u32) -> Option<u32> {
        self.later.iter().flatten().find(|l| matches!(l.1, Wish::Web(n) if n == serial)).map(|l| l.0)
    }

    /// The program has its answer.
    fn finished(&mut self, number: u32, serial: u32) {
        self.web.free(serial);
        self.later.iter_mut().filter(|l| l.is_some_and(|l| l.0 == number)).for_each(|l| *l = None);
    }

    /// Brings requests to the network, and an answer back to `session`.
    pub fn browse<M: RawMutex>(&mut self, line: &Line<M>, online: bool, session: &mut Session<'_>, words: &Strings) {
        self.web.online = online;
        for i in 0..ASKS {
            let (serial, sent) = (self.web.asks[i].serial, self.web.asks[i].sent);
            if serial != 0 && self.waits_for(serial).is_none() {
                // The program is gone.
                self.web.free(serial);
                if sent {
                    line.forget();
                }
            }
        }
        line.answer(|serial, got, text| {
            let Some(number) = self.waits_for(serial) else { return true };
            let why: Str<120>;
            let answer = match got {
                Got::Text { status, .. } => Answer::Fetched { status, text },
                Got::LeadsAway { .. } => {
                    why = text!("The server leads on to {text}");
                    Answer::Failed(&why)
                }
                Got::TooLong => Answer::Failed("The answer is longer than 56 KB"),
                Got::NoText => Answer::Failed("The answer is not a text"),
                Got::Failed(e) => Answer::Failed(reason(e, words)),
            };
            let taken = session.answer(number, answer);
            if taken {
                self.finished(number, serial);
            }
            taken
        });
        let next = self.web.asks.iter_mut().filter(|a| a.serial != 0 && !a.sent).min_by_key(|a| a.serial);
        let Some(a) = next.filter(|_| online) else { return };
        match line.ask(a.serial, &a.url, a.post.then_some(&a.body)) {
            Ok(sent) => a.sent = sent,
            Err(why) => {
                let serial = a.serial;
                if let Some(number) = self.waits_for(serial)
                    && session.answer(number, Answer::Failed(why))
                {
                    self.finished(number, serial);
                }
            }
        }
    }
}

impl Wish {
    /// The answer, once there is one.
    pub fn answer(self, map: &Map<'_>, gps: bool, online: bool, ms: u64) -> Option<Answer<'static>> {
        let since = match self {
            Wish::Place { since } => since,
            Wish::Web(_) if online => return None,
            Wish::Web(_) => return Some(Answer::Failed("There is no network")),
            Wish::Refused(why) => return Some(Answer::Failed(why)),
        };
        match map.fix() {
            Some(f) => Some(Answer::Place(Place { lat: f.at.lat, lon: f.at.lon })),
            None if !gps => Some(Answer::Failed("GPS is off")),
            None if ms.saturating_sub(since) > SEARCH_MS => Some(Answer::Failed("No position was found")),
            None => None,
        }
    }
}

impl<F: NorFlash, R: Rest> Hand<'_, '_, F, R> {
    /// Notes a time at which the program wants to be heard.
    fn set_bell(&mut self, time: i64, wake: bool, text: &str) -> Result<(), Sentence> {
        if !self.around.rest.knows_time() {
            return Err("The clock is not set yet".into());
        }
        let at = self.around.organiser.utc_at(time)?;
        let at = u32::try_from(at).ok().filter(|at| *at > self.around.organiser.utc());
        let at = at.ok_or("This time is over")?;
        let p = self.shelf.get_mut(self.id).ok_or("Only an app can do this")?;
        if !p.set_bell(Bell { at, wake, text: text.into() }) {
            return Err("This app has set 8 times already".into());
        }
        Ok(())
    }

    /// A model without sound says nothing, and neither does a silent one.
    fn may_sound(&self) -> bool {
        self.around.rest.has(services::Part::Audio) && !self.around.rest.flag(Flag::Silent)
    }

    fn may_see_private(&self) -> bool {
        self.allowed(Permission::Private) == Some(true)
    }

    /// What the owner has said about a row, also only for this time.
    fn answer(&self, row: usize) -> Option<bool> {
        if self.side.not_now >> row & 1 != 0 {
            return Some(false);
        }
        self.shelf.get(self.reads)?.rows.get(row)?.as_ref()?.allowed
    }

    fn allowed(&self, p: Permission) -> Option<bool> {
        let program = self.shelf.get(self.reads)?;
        // Whatever the table says: never for someone else's.
        if p == Permission::Private && program.head.foreign {
            return Some(false);
        }
        // Nor the network as a whole: only host by host.
        if p == Permission::Http {
            return None;
        }
        self.answer(program.row(p, "")?)
    }
}

/// What is not built yet answers with an error, so that an app does not wait
/// for something that never comes.
fn can(call: Call, wakes: bool) -> bool {
    use Call::*;
    match call {
        // Without a screen nobody is there to answer, and nothing jumps up.
        UiAsk | UiInput | MapShow | NavApp => !wakes,
        FilesOpen | FilesSave | FilesFolder | FilesRead | MicRecord | MessagesWrite => !wakes,
        // Of all that takes long, only these are there.
        c => matches!(c, GpsHere | HttpGet | HttpPost | Permit) || !c.waits(),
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

impl<F: NorFlash, R: Rest> Services for Hand<'_, '_, F, R> {
    fn begins(&mut self, origin: Origin) {
        // Before a `wake` they are closed already, and it cannot see the
        // clipboard.
        if origin == Origin::Foreign && !self.wakes {
            shut(self.around.keeper, self.around.organiser, self.side);
        }
    }
    fn ended(&mut self, origin: Origin) {
        self.side.later = [None; super::LATER];
        self.side.asks.end();
        if origin == Origin::Foreign && !self.wakes {
            self.side.empty_clip();
        }
    }

    fn can(&self, call: Call) -> bool {
        can(call, self.wakes)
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
        let yes = self.answer(i);
        if yes == Some(true) {
            self.side.note_use(Some(i));
        }
        yes
    }
    fn allow(&mut self, p: Permission, what: &str, yes: bool) {
        // Without a screen it was not the owner who said no.
        if self.wakes {
            return;
        }
        // What the owner decides is stored at once. A console has no
        // questions. "Not now" is no answer for ever: that is the switch on
        // the app's page.
        if let Some(program) = self.shelf.get_mut(self.id) {
            if let Some(row) = program.allow(p, what, yes.then_some(true)) {
                self.side.not_now = self.side.not_now & !(1 << row) | u32::from(!yes) << row;
            }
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
        if self.side.cleared {
            return Err("The data of this app was cleared".into());
        }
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
        if self.shelf.get(self.id).is_some() && !self.side.cleared {
            if self.side.asks.lent {
                // There is something else in the buffer.
                self.shelf.put_state(self.around.organiser, self.id, state);
            } else {
                self.side.set_state(self.id, state, self.ms);
            }
        }
    }

    fn date(&self, day: i64) -> Text<32> {
        let day = services::Day::try_from(day).unwrap_or(0);
        self.around.words.short_date(&DateTime::at(Moment { day, minute: 0 })).as_str().into()
    }
    fn alarm(&mut self, time: i64, text: &str) -> Result<(), Sentence> {
        self.set_bell(time, false, text)?;
        self.side.alarm_news = true;
        Ok(())
    }
    fn cancel_alarms(&mut self) {
        if let Some(p) = self.shelf.get_mut(self.id).filter(|p| p.bells.iter().any(Option::is_some)) {
            (p.bells, p.dirty) = (Default::default(), true);
        }
    }
    fn wake(&mut self, time: i64) -> Result<(), Sentence> {
        self.set_bell(time, true, "")
    }

    fn last_place(&self) -> Option<Place> {
        self.around.map.fix().map(|f| Place { lat: f.at.lat, lon: f.at.lon })
    }
    fn show_place(&mut self, p: Place, text: &str) {
        let pin = Pin { at: World::new(LatLon { lat: p.lat, lon: p.lon }), name: text.into() };
        self.side.way = Some((Id::Maps, self.around.map.show(pin) + 1));
        self.side.told = true;
    }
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
    fn buzz(&mut self, times: &[u16]) {
        if self.around.rest.pref(Pref::Vibrate) == 0 {
            return;
        }
        let mut all = [0; 16];
        all.iter_mut().zip(times).for_each(|(to, t)| *to = *t);
        self.side.order(Order::Buzz(all));
    }
    fn beep(&mut self, hertz: u16, ms: u16) {
        if self.may_sound() {
            self.side.order(Order::Beep { hertz, ms });
        }
    }
    fn play(&mut self, name: &str) -> Result<(), Sentence> {
        if let Some(done) = self.play_recording(name, self.may_sound()) {
            return done.map_err(Into::into);
        }
        let part = self.shelf.file(self.reads, name).ok_or("There is no such sound")?;
        if self.may_sound() {
            self.side.order(Order::Play { program: part.owner, name: part.name });
        }
        Ok(())
    }
    fn clip(&self, put: &mut dyn FnMut(&str)) {
        if !self.wakes && !self.side.clip.is_empty() {
            put(&self.side.clip);
        }
    }
    fn set_clip(&mut self, text: &str) {
        if !self.wakes {
            self.side.set_clip(text);
        }
    }

    fn banner(&mut self, text: &str) {
        self.side.add_banner(self.reads, text);
    }
    fn badge(&mut self, n: u16) {
        if let Some(p) = self.shelf.get_mut(self.id).filter(|p| p.head.badge != n) {
            (p.head.badge, p.dirty) = (n, true);
        }
    }
    fn open_app(&mut self, name: &str) -> bool {
        let rest = self.around.rest;
        let is = |n: &str| n.chars().flat_map(char::to_lowercase).eq(name.trim().chars().flat_map(char::to_lowercase));
        let program = || self.shelf.all().find(|p| p.head.in_launcher && !p.waits && is(&p.head.name));
        let to = app_by_name(name, self.around.words, |p| rest.has(p));
        let to = to.or_else(|| program().map(|p| (Id::RuneApp, p.head.id)));
        self.side.way = to.or(self.side.way);
        self.side.told = true;
        to.is_some()
    }

    fn begin(&mut self, number: u32, what: Later<'_>) {
        let wish = match what {
            Later::Position => Some(Wish::Place { since: self.ms }),
            Later::Fetch { url, body } => Some(self.side.web.add(url, body)),
            Later::ReadFile { name } => self.read_chosen(number, name),
            Later::OpenFile => self.ask(number, AppAsk::File, ""),
            Later::OpenFolder => self.ask(number, AppAsk::Folder, ""),
            Later::SaveFile { name, text } => self.ask(number, AppAsk::Save(name.into()), text),
            Later::Record { seconds } => self.ask(number, AppAsk::Sound(seconds), ""),
            Later::WriteMessage { to, text } => self.ask(number, AppAsk::Message(to.into()), text),
        };
        let Some(wish) = wish else { return };
        // One that waits for more than this at once waits until it is closed.
        if let Some(free) = self.side.later.iter_mut().find(|l| l.is_none_or(|l| l.0 == number)) {
            *free = Some((number, wish));
        }
    }

    fn printed(&mut self, line: u32, text: &str) {
        // The report is about what was started by hand.
        if self.wakes {
            return;
        }
        self.report.printed(line, text);
    }
    fn problem(&mut self, p: &Problem<'_>) {
        if self.wakes {
            if p.trouble != Trouble::Warning && p.trouble != Trouble::Stopped {
                self.side.fault.get_or_insert((p.trouble, p.line));
            }
            return;
        }
        self.report.problem(p);
    }
    fn compiled(&mut self, c: &Compiled) {
        if self.wakes {
            return;
        }
        self.report.compiled = Some(*c);
        self.shelf.learn(self.id, c);
    }
}
