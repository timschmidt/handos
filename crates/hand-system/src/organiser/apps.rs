//! What programs in Rune see and change of the organiser's records, and the
//! records in which HandOS keeps the programs themselves.

use super::{DAY, Inner, Organiser, at_times, class_of, moment, texts_of, times_of, with_texts};
use crate::finish;
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::{Moment, Times};
use hand_pim::query::{Agenda, Filter, Occurrence, Order, Sorted, Step};
use hand_pim::record::{self, Kind};
use hand_pim::store::{Class, Env as _, Error, Room};
use hand_pim::text::Query;
use hand_pim::time::{Local, MAX_DAY, MIN_DAY};
use hand_pim::zone::ZoneRule;
use hand_rune_abi::host::{Kind as Sort, Pick, Record as Entry, Sentence};
use hand_ui::Str;
use zeroize::Zeroize;

/// The programs and all that belongs to them.
const RUNE: Kind = Kind::PROGRAM;
/// Happenings of one day that an app gets.
const HAPPENINGS: usize = 64;
/// The longest that an event from an app may take: 30 days, in minutes.
const LONGEST: i64 = 30 * 1440;

/// Where an app is in a list that it takes in several batches, so that the
/// next one does not begin at the front again.
#[derive(Clone, Copy)]
pub(super) struct Walk {
    kind: Kind,
    epoch: u32,
    private: bool,
    what: Str<64>,
    /// Records given so far, and the place in the list behind them.
    from: usize,
    at: usize,
}

fn kind_of(k: Sort) -> Kind {
    match k {
        Sort::Event => Kind::EVENT,
        Sort::Contact => Kind::CONTACT,
        Sort::Task => Kind::TASK,
        Sort::Note => Kind::NOTE,
    }
}

fn why(e: Error) -> Sentence {
    match e {
        // That there is a private one is nothing that an app should learn.
        Error::NotFound | Error::Locked => "There is no such record",
        Error::Full(_) => "The device has no room left for this",
        Error::TooLong => "This record is too long",
        _ => "This could not be stored",
    }
    .into()
}

fn seconds(l: Local) -> i64 {
    i64::from(l.day) * DAY + i64::from(l.secs)
}

fn local_at(t: i64) -> Result<Local, Sentence> {
    let day = i32::try_from(t.div_euclid(DAY)).ok().filter(|d| (MIN_DAY..=MAX_DAY).contains(d));
    let day = day.ok_or("This time is not on the calendar")?;
    Ok(Local { day, secs: t.rem_euclid(DAY) as u32 })
}

/// Whether each word of `what` begins a word in one of the texts, as in Find.
fn has(what: &str, texts: &[&str]) -> bool {
    what.split_whitespace().take(4).all(|w| {
        let q = Query::new(w);
        texts.iter().any(|t| q.matches(t))
    })
}

/// As the contact is called on its page, but whole.
fn whole_name(t: &[&str]) -> Str<256> {
    let mut n = Str::new();
    match *t {
        ["", "", company, ..] => n.push_str(company),
        [given, family, ..] => {
            n.push_str(given);
            n.push_str(if given.is_empty() || family.is_empty() { "" } else { " " });
            n.push_str(family);
        }
        _ => {}
    }
    n
}

/// The last word is the family's.
fn split_name(name: &str) -> (&str, &str) {
    let name = name.trim();
    name.rsplit_once(' ').map_or((name, ""), |(given, family)| (given.trim_end(), family))
}

/// The line with a note's title as it stands there, the title, and the rest.
fn split_note(text: &str) -> (&str, &str, &str) {
    let title = record::Note { text, uid: "" }.title();
    // The title is a part of the text.
    let end = if title.is_empty() { 0 } else { title.as_ptr() as usize - text.as_ptr() as usize + title.len() };
    let line = text[end..].find('\n').map_or(text.len(), |i| end + i + 1);
    if title.is_empty() { ("", "", text) } else { (&text[..line], title, &text[line..]) }
}

/// Writes one behind the other.
fn join<'b>(parts: [&str; 3], buf: &'b mut [u8]) -> Result<&'b str, Error> {
    let mut n = 0;
    for p in parts {
        buf.get_mut(n..n + p.len()).ok_or(Error::TooLong)?.copy_from_slice(p.as_bytes());
        n += p.len();
    }
    core::str::from_utf8(&buf[..n]).map_err(|_| Error::Malformed)
}

/// What became of a record on its way to an app.
#[derive(Eq, PartialEq)]
enum Shown {
    /// Not one of those that were asked for.
    Passed,
    Given,
    Full,
}

impl<F: NorFlash> Inner<'_, F> {
    /// Gives record `id` to an app if it may have it and `what` is in it.
    /// `when`: on another day than the event itself says.
    fn show(
        &mut self,
        (kind, id): (Kind, u32),
        private: bool,
        what: &str,
        when: Option<(i64, i64)>,
        put: &mut dyn FnMut(&Entry<'_>) -> bool,
    ) -> Shown {
        let Ok((meta, content)) = finish(self.store.read(id, self.read)) else { return Shown::Passed };
        if meta.kind != kind || meta.private && !private {
            return Shown::Passed;
        }
        let Some(t) = texts_of(kind, content).filter(|t| has(what, t)) else { return Shown::Passed };
        let id = i64::from(id);
        let taken = match kind {
            Kind::EVENT => {
                let Ok(e) = record::Event::decode(content) else { return Shown::Passed };
                let (from, to) = when.unwrap_or_else(|| e.span(e.start.day, &self.here));
                let [start, end] = [from, to.max(from)].map(|t| seconds(self.here.to_local(t)));
                put(&Entry::Event { id, title: t[0], start, end, place: t[1], note: t[2] })
            }
            Kind::CONTACT => {
                let name = whole_name(&t);
                put(&Entry::Contact { id, name: &name, phone: t[3], email: t[4], mesh: t[5], note: t[6] })
            }
            Kind::TASK => {
                let Ok(k) = record::Task::decode(content) else { return Shown::Passed };
                let (done, due, priority) = (k.done.is_some(), k.due.map(i64::from), k.priority.into());
                put(&Entry::Task { id, title: t[0], done, due, priority, note: t[1] })
            }
            _ => {
                let (_, title, text) = split_note(t[0]);
                put(&Entry::Note { id, title, text })
            }
        };
        if taken { Shown::Given } else { Shown::Full }
    }

    /// The id at a place of the list of all records of a kind: people by
    /// name, tasks by day, notes with the last changed first. `Some(None)`
    /// for a place without one, `None` at the end.
    fn place(&self, kind: Kind, at: usize) -> Option<Option<u32>> {
        match kind {
            Kind::EVENT => {
                let l = self.store.nth(at)?;
                Some((l.record && !l.deleted && l.kind == kind).then_some(l.id))
            }
            Kind::CONTACT => self.contacts.ids().get(at).copied().map(Some),
            Kind::TASK => self.tasks.all().get(at).copied().map(Some),
            _ => self.notes.all().get(at).copied().map(Some),
        }
    }

    fn walk(&mut self, kind: Kind, private: bool, what: &str, from: usize, put: &mut dyn FnMut(&Entry<'_>) -> bool) {
        match kind {
            Kind::CONTACT => while !matches!(self.contacts.step(&self.store), Step::Done) {},
            Kind::TASK => self.tasks.refresh(&self.store, Filter::all(kind), Order::Due),
            Kind::NOTE => self.notes.refresh(&self.store, Filter::all(kind), Order::Newest),
            _ => {}
        }
        let start = Walk { kind, epoch: self.store.epoch_of(kind), private, what: what.into(), from: 0, at: 0 };
        let same = |w: &Walk| {
            let key = |w: &Walk| (w.kind, w.epoch, w.private, w.what);
            key(w) == key(&start) && w.from == from && what.len() <= start.what.len()
        };
        let mut w = self.walk.filter(same).unwrap_or(start);
        while let Some(id) = self.place(kind, w.at) {
            let shown = match id {
                Some(id) if w.from < from => self.show((kind, id), private, what, None, &mut |_| true),
                Some(id) => self.show((kind, id), private, what, None, put),
                None => Shown::Passed,
            };
            if shown == Shown::Full {
                break;
            }
            w.from += usize::from(shown == Shown::Given);
            w.at += 1;
        }
        self.walk = Some(w);
    }

    /// The events of a day by time, repeats included, whatever category the
    /// calendar shows.
    fn show_day(&mut self, day: i32, private: bool, from: usize, put: &mut dyn FnMut(&Entry<'_>) -> bool) {
        let mut found = [Occurrence::default(); HAPPENINGS];
        let mut sorted = Sorted::new(&mut found);
        let mut agenda = Agenda::days(day, 1, self.here, None);
        loop {
            match finish(agenda.step(&mut self.store, &mut self.read[..])) {
                Ok(Step::Item(o)) => sorted.push(o),
                Ok(Step::More) => {}
                Ok(Step::Done | Step::Stale) | Err(_) => break,
            }
        }
        let mut n = 0;
        for o in sorted.as_slice() {
            let when = Some((o.start, o.end));
            let shown = if n < from {
                self.show((Kind::EVENT, o.id), private, "", when, &mut |_| true)
            } else {
                self.show((Kind::EVENT, o.id), private, "", when, put)
            };
            if shown == Shown::Full {
                return;
            }
            n += usize::from(shown == Shown::Given);
        }
    }

    /// Writes the record of an app into `write`, from what is in `read` as
    /// `len` bytes. `happens`: the start that the app has is that of one of
    /// the days on which the event repeats.
    fn rewrite(&mut self, len: usize, e: &Entry<'_>, happens: bool) -> Result<usize, Error> {
        let old = &self.read[..len];
        let buf = &mut self.write[..];
        match *e {
            Entry::Event { title, start, end, place, note, .. } => {
                let e = record::Event::decode(old)?;
                let was = times_of(&e, &self.here);
                let (from, to) = e.span(e.start.day, &self.here);
                let [from, to] = [from, to].map(|t| seconds(self.here.to_local(t)));
                let length = end - start;
                let mut new = e;
                // An app that changed only the text gives the times back.
                if (start.rem_euclid(DAY), length) != (from.rem_euclid(DAY), to - from) || (start != from && !happens) {
                    let at = local_at(start).map_err(|_| Error::Malformed)?;
                    let minute = (at.secs / 60) as u16;
                    let all_day = e.all_day && at.secs == 0 && length > 0 && length % DAY == 0;
                    let times = Times {
                        day: if happens { was.day } else { at.day },
                        from: minute,
                        to: minute + (length / 60).clamp(0, LONGEST) as u16,
                        all_day,
                        ..was
                    };
                    new = at_times(&e, &times, self.zone, &self.here);
                    if all_day {
                        new.length = length.clamp(0, LONGEST * 60) as u32;
                    }
                }
                Ok(record::Event { title, place, notes: note, ..new }.encode(buf)?.len())
            }
            Entry::Contact { name, phone, email, mesh, note, .. } => {
                let mut t = texts_of(Kind::CONTACT, old).ok_or(Error::Malformed)?;
                if *name != *whole_name(&t) {
                    match t {
                        ["", "", company, ..] if !company.is_empty() => t[2] = name,
                        _ => (t[0], t[1]) = split_name(name),
                    }
                }
                (t[3], t[4], t[5], t[6]) = (phone, email, mesh, note);
                Ok(with_texts(Kind::CONTACT, old, t, buf)?.len())
            }
            Entry::Task { title, done, due, priority, note, .. } => {
                let old = record::Task::decode(old)?;
                let due = due.and_then(|d| i32::try_from(d).ok()).filter(|d| (MIN_DAY..=MAX_DAY).contains(d));
                let priority = priority.clamp(0, 3) as u8;
                let mut new = record::Task { title, notes: note, due, priority, ..old };
                match (done, old.done) {
                    (true, None) => new = new.ticked(self.writer.now, self.here.to_local(self.now).day),
                    (false, Some(_)) => new.done = None,
                    _ => {}
                }
                Ok(new.encode(buf)?.len())
            }
            Entry::Note { title, text, .. } => {
                let old = record::Note::decode(old)?;
                let (line, was, _) = split_note(old.text);
                let end = if title.is_empty() || text.is_empty() { "" } else { "\n" };
                let (line, end) = match title == was {
                    true if line.ends_with('\n') || text.is_empty() => (line, ""),
                    true => (line, end),
                    false => (title, end),
                };
                self.gone = None;
                let text = join([line, end, text], self.last)?;
                let done = record::Note { text, uid: old.uid }.encode(buf).map(<[u8]>::len);
                self.last.zeroize();
                Ok(done?)
            }
        }
    }
}

fn parts<'a>(e: &Entry<'a>) -> (Kind, i64) {
    match *e {
        Entry::Event { id, .. } => (Kind::EVENT, id),
        Entry::Contact { id, .. } => (Kind::CONTACT, id),
        Entry::Task { id, .. } => (Kind::TASK, id),
        Entry::Note { id, .. } => (Kind::NOTE, id),
    }
}

/// What an event from an app has to fulfil.
fn sound(e: &Entry<'_>) -> Result<(), Sentence> {
    if let Entry::Event { start, end, .. } = *e {
        local_at(start)?;
        if start == 0 {
            return Err("An event needs a start".into());
        }
        if !(0..=LONGEST * 60).contains(&end.saturating_sub(start)) {
            return Err("An event can take 30 days".into());
        }
    }
    Ok(())
}

impl<F: NorFlash> Organiser<'_, F> {
    // -- records for apps -------------------------------------------------------

    /// See [`records`](hand_rune_abi::host::Services::records).
    pub(crate) fn show_app(
        &self,
        kind: Sort,
        pick: Pick<'_>,
        private: bool,
        from: usize,
        put: &mut dyn FnMut(&Entry<'_>) -> bool,
    ) {
        let s = &mut *self.0.borrow_mut();
        s.settle();
        let kind = kind_of(kind);
        match pick {
            Pick::All => s.walk(kind, private, "", from, put),
            Pick::Find(what) => s.walk(kind, private, what, from, put),
            Pick::Id(id) => {
                if let Ok(id) = u32::try_from(id) {
                    s.show((kind, id), private, "", None, put);
                }
            }
            Pick::Day(day) => {
                if let Some(day) = i32::try_from(day).ok().filter(|d| (MIN_DAY..MAX_DAY).contains(d)) {
                    s.show_day(day, private, from, put);
                }
            }
        }
    }

    /// A new record from an app. It is not private.
    pub(crate) fn add_for_app(&mut self, e: &Entry<'_>) -> Result<i64, Sentence> {
        sound(e)?;
        let s = self.0.get_mut();
        s.settle();
        let kind = parts(e).0;
        let empty = match kind {
            Kind::EVENT => {
                let Entry::Event { start, end, .. } = *e else { return Err(why(Error::NotFound)) };
                let start = s.zone.rule(&s.here).to_local(s.here.to_utc(local_at(start)?));
                let length = (end - seconds(start)).clamp(0, LONGEST * 60) as u32;
                record::Event { start, length, zone: s.zone, ..record::Event::default() }.encode(&mut s.read[..])
            }
            Kind::CONTACT => record::Contact::default().encode(&mut s.read[..]),
            Kind::TASK => record::Task::default().encode(&mut s.read[..]),
            _ => record::Note::default().encode(&mut s.read[..]),
        };
        let len = empty.map_err(|e| why(e.into()))?.len();
        let len = s.rewrite(len, e, false).map_err(why)?;
        let (class, content) = (Class::new(kind), s.write.get(..len).unwrap_or(&[]));
        // An app does not get room from the owner's trash.
        s.store.fits(Room::of(class, content)).map_err(why)?;
        s.tidy = true;
        finish(s.store.add(class, content, &mut s.writer)).map(i64::from).map_err(why)
    }

    /// Changes a record as an app wants it. What apps do not know of stays.
    pub(crate) fn change_for_app(&mut self, e: &Entry<'_>, private: bool) -> Result<(), Sentence> {
        sound(e)?;
        let s = self.0.get_mut();
        s.settle();
        let (kind, id) = parts(e);
        let id = u32::try_from(id).map_err(|_| why(Error::NotFound))?;
        let happens = match *e {
            Entry::Event { start, .. } => s.happens(id, local_at(start)?.day).is_some(),
            _ => false,
        };
        let done = (|| {
            let (meta, content) = finish(s.store.read(id, s.read))?;
            if meta.kind != kind || meta.private && !private {
                return Err(Error::NotFound);
            }
            let len = content.len();
            let len = s.rewrite(len, e, happens)?;
            let new = s.write.get(..len).unwrap_or(&[]);
            finish(s.store.put(id, class_of(&meta), new, &mut s.writer))
        })();
        s.tidy = true;
        // Whoever has it open reads it again.
        s.forget(id);
        done.map_err(why)
    }

    /// Puts a record into the trash for an app.
    pub(crate) fn remove_for_app(&mut self, kind: Sort, id: i64, private: bool) -> Result<(), Sentence> {
        let s = self.0.get_mut();
        s.settle();
        let id = u32::try_from(id).map_err(|_| why(Error::NotFound))?;
        let meta = finish(s.store.meta(id)).map_err(why)?;
        let locked = meta.private && (!private || s.store.is_locked());
        if meta.kind != kind_of(kind) || meta.deleted || meta.trashed.is_some() || locked {
            return Err(why(Error::NotFound));
        }
        s.trash(id);
        Ok(())
    }

    // -- the programs themselves --------------------------------------------------

    /// Each record of a program: its id and its start.
    pub(crate) fn each_of_rune(&self, f: impl FnMut(u32, &[u8])) {
        self.each(RUNE, f);
    }

    pub(crate) fn of_rune<T>(&self, id: u32, f: impl FnOnce(&[u8]) -> T) -> Option<T> {
        self.whole(RUNE, id, f)
    }

    /// Stores what `write` puts into its argument, as a new record for 0.
    pub(crate) fn put_of_rune(&mut self, id: u32, write: impl FnOnce(&mut [u8]) -> Option<usize>) -> Option<u32> {
        self.put(RUNE, id, write)
    }

    /// The same, from what is in the record `from`.
    pub(crate) fn copy_of_rune(
        &mut self,
        from: u32,
        to: u32,
        write: impl FnOnce(&[u8], &mut [u8]) -> Option<usize>,
    ) -> Option<u32> {
        let s = self.0.get_mut();
        let (_, old) = finish(s.store.read(from, s.read)).ok()?;
        let len = write(old, &mut s.write[..])?;
        let (class, content) = (Class::new(RUNE), s.write.get(..len)?);
        let done = match to {
            0 => finish(s.store.add(class, content, &mut s.writer)),
            id => finish(s.store.put(id, class, content, &mut s.writer)).map(|()| id),
        };
        s.note(done)
    }

    /// Whether so much more fits without taking room from the trash.
    pub(crate) fn has_room(&self, len: usize) -> bool {
        // Only its length counts.
        let s = &*self.0.borrow();
        s.write.get(..len).is_some_and(|c| s.store.fits(Room::of(Class::new(RUNE), c)).is_ok())
    }

    /// Into the trash, together with all that belongs to it.
    pub(crate) fn trash_of_rune(&mut self, id: u32, others: &[u32]) -> bool {
        let s = self.0.get_mut();
        let done = finish(s.store.trash(id, others, &mut s.writer));
        s.note(done).is_some()
    }

    pub(crate) fn restore_of_rune(&mut self, id: u32) -> bool {
        let s = self.0.get_mut();
        let done = finish(s.store.restore(id, &mut s.writer));
        s.note(done).is_some()
    }

    /// For good.
    pub(crate) fn delete_of_rune(&mut self, id: u32) {
        let s = self.0.get_mut();
        let done = finish(s.store.delete(id, &mut s.writer));
        s.note(done);
    }

    pub(crate) fn is_program(&self, id: u32) -> bool {
        finish(self.0.borrow_mut().store.meta(id)).is_ok_and(|m| m.kind == RUNE)
    }

    /// Whether there is, or was, no record of this id that could come back.
    pub(crate) fn is_gone(&self, id: u32) -> bool {
        let s = &mut *self.0.borrow_mut();
        match finish(s.store.meta(id)) {
            Ok(m) => m.deleted,
            Err(e) => e == Error::NotFound,
        }
    }

    /// Seconds since 1970, 0 if nobody knows.
    pub(crate) fn utc(&self) -> u32 {
        self.0.borrow_mut().writer.now()
    }

    /// The time that a program or the clock means, in seconds since 1970 by
    /// the owner's clock.
    ///
    /// # Errors
    /// It is not on the calendar.
    pub(crate) fn utc_at(&self, local: i64) -> Result<i64, Sentence> {
        let here = &self.0.borrow().here;
        Ok(here.to_utc(local_at(local)?))
    }

    /// The rule of the owner's zone.
    pub(crate) fn here(&self) -> ZoneRule {
        self.0.borrow().here
    }

    /// The owner's clock at a time.
    pub(crate) fn moment_at(&self, utc: u32) -> Moment {
        moment(self.0.borrow().here.to_local(utc.into()))
    }

    pub(crate) fn seed(&self) -> u64 {
        let mut b = [0; 8];
        self.0.borrow_mut().writer.random(&mut b);
        u64::from_le_bytes(b)
    }
}
