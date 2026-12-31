//! Changes to single occurrences of repeating events.
//!
//! A changed occurrence is an event of its own that names the event it came
//! from ([`Origin`]); that event lists the day as an exception.

use crate::record::{Event, Exception, Exceptions, Kind, Origin};
use crate::store::{Batch, Class, Env, Error, MAX_CONTENT, MOST_AT_ONCE, Store};
use embedded_storage_async::nor_flash::NorFlash;
use zeroize::Zeroize;

/// Work space for these changes, meant for PSRAM.
///
/// Between two calls the three large ones are anybody's.
pub struct Scratch {
    pub read: [u8; MAX_CONTENT],
    pub write: [u8; MAX_CONTENT],
    pub other: [u8; MAX_CONTENT],
    pub(crate) days: [u8; 4096],
}

impl Scratch {
    pub const NEW: Scratch =
        Scratch { read: [0; MAX_CONTENT], write: [0; MAX_CONTENT], other: [0; MAX_CONTENT], days: [0; 4096] };

    /// There may be something of private events in it: whoever forgets their
    /// key calls this as well.
    pub fn wipe(&mut self) {
        let Self { read, write, other, days } = self;
        [&mut read[..], write, other, days].into_iter().for_each(|b| b.zeroize());
    }
}

/// Take one occurrence out of a repeating event. `day` is
/// [`crate::query::Occurrence::day`].
pub async fn remove_occurrence<F: NorFlash>(
    store: &mut Store<'_, F>,
    id: u32,
    day: i32,
    scratch: &mut Scratch,
    env: &mut impl Env,
) -> Result<(), Error> {
    set_exception(store, id, Exception { day, changed: false }, scratch, env).await
}

async fn set_exception<F: NorFlash>(
    store: &mut Store<'_, F>,
    id: u32,
    exception: Exception,
    scratch: &mut Scratch,
    env: &mut impl Env,
) -> Result<(), Error> {
    let (meta, content) = store.read(id, &mut scratch.read).await?;
    let mut event = Event::decode(content)?;
    event.except = event.except.with(exception, &mut scratch.days)?;
    let class = Class { kind: meta.kind, category: meta.category, private: meta.private };
    store.put(id, class, event.encode(&mut scratch.write)?, env).await
}

/// Put `changed` in the place of one occurrence and return its id. After a
/// power cut either both events are changed or none.
pub async fn change_occurrence<F: NorFlash>(
    store: &mut Store<'_, F>,
    id: u32,
    day: i32,
    changed: &Event<'_>,
    scratch: &mut Scratch,
    env: &mut impl Env,
) -> Result<u32, Error> {
    change_as(store, id, day, changed, false, scratch, env).await
}

/// The same; the new event is private if its series is or `private` says so.
pub(crate) async fn change_as<F: NorFlash>(
    store: &mut Store<'_, F>,
    id: u32,
    day: i32,
    changed: &Event<'_>,
    private: bool,
    scratch: &mut Scratch,
    env: &mut impl Env,
) -> Result<u32, Error> {
    let (meta, content) = store.read(id, &mut scratch.read).await?;
    if meta.kind != Kind::EVENT {
        return Err(Error::NotFound);
    }
    let mut event = Event::decode(content)?;
    let single = Event { rule: None, other_rule: "", origin: Some(Origin { event: id, day }), ..*changed };
    let none = Exceptions::default();
    let single = Event { except: none, extra: none, uid: event.uid, ..single };
    event.except = event.except.with(Exception { day, changed: true }, &mut scratch.days)?;
    let class = Class { kind: Kind::EVENT, category: meta.category, private: meta.private || private };
    let (new, old) = (single.encode(&mut scratch.other)?, event.encode(&mut scratch.write)?);
    store.add_linked(class, new, id, old, env).await
}

/// Delete an event for good, the way its owner means it: a changed occurrence
/// does not come back as the old one, and a repeating event takes its changed
/// occurrences along.
///
/// After a power cut a repeating event is there with all its changed
/// occurrences or not at all (with more than [`MOST_AT_ONCE`] of them, some
/// may be gone already). A changed occurrence may still be there; deleting it
/// again finishes the work.
pub async fn delete_event<F: NorFlash>(
    store: &mut Store<'_, F>,
    id: u32,
    scratch: &mut Scratch,
    env: &mut impl Env,
) -> Result<(), Error> {
    remove(store, id, false, scratch, env).await
}

/// The same, but into the trash.
pub async fn trash_event<F: NorFlash>(
    store: &mut Store<'_, F>,
    id: u32,
    scratch: &mut Scratch,
    env: &mut impl Env,
) -> Result<(), Error> {
    remove(store, id, true, scratch, env).await
}

/// Bring an event back from the trash: a repeating one with the changed
/// occurrences that went along, a changed occurrence into its place, if its
/// repeating event is still there. If that day has another version by now, it
/// comes back as an event of its own. A private event needs the key.
///
/// An old version of a repeating event comes back beside the present one. The
/// changed days belong to that, so the old version has none of its own on them.
pub async fn restore_event<F: NorFlash>(
    store: &mut Store<'_, F>,
    id: u32,
    scratch: &mut Scratch,
    env: &mut impl Env,
) -> Result<(), Error> {
    let (meta, content) = store.read_trash(id, &mut scratch.read).await?;
    let event = Event::decode(content)?;
    if let Some(o) = event.origin {
        if is_changed(store, o, &mut scratch.write).await? {
            // Two for one day would be taken for one by whoever looks them up.
            let alone = Event { origin: None, uid: "", ..event };
            let private = store.comes_back_private(id).await?;
            let class = Class { kind: meta.kind, category: meta.category, private };
            return store.put(id, class, alone.encode(&mut scratch.write)?, env).await;
        }
        // First the day in the repeating event: if the power is cut in
        // between, doing it again ends well.
        match set_exception(store, o.event, Exception { day: o.day, changed: true }, scratch, env).await {
            Ok(()) | Err(Error::NotFound | Error::Malformed) => {}
            Err(e) => return Err(e),
        }
    }
    store.restore(id, env).await
}

/// Whether there is a record for this day of a repeating event.
async fn is_changed<F: NorFlash>(store: &mut Store<'_, F>, o: Origin, buf: &mut [u8]) -> Result<bool, Error> {
    let listed = match store.read(o.event, buf).await {
        Ok((_, series)) => Event::decode(series).is_ok_and(|e| e.except.iter().any(|x| x.day == o.day && x.changed)),
        Err(Error::NotFound) => false,
        Err(e) => return Err(e),
    };
    let mut seq = 0;
    while let Some((sector, s)) = if listed { store.next_sector(seq).await? } else { None } {
        seq = s;
        let mut offset = 0;
        while let Some((slot, content)) = store.next_record(sector, &mut offset) {
            if slot.kind() == Kind::EVENT && Event::decode(content).is_ok_and(|e| e.origin == Some(o)) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

async fn remove<F: NorFlash>(
    store: &mut Store<'_, F>,
    id: u32,
    trash: bool,
    scratch: &mut Scratch,
    env: &mut impl Env,
) -> Result<(), Error> {
    let (_, content) = store.read(id, &mut scratch.read).await?;
    let event = Event::decode(content)?;
    let has_changed = event.except.iter().any(|e| e.changed);
    if let Some(o) = event.origin {
        // Otherwise other programs would show the old occurrence again.
        match remove_occurrence(store, o.event, o.day, scratch, env).await {
            Ok(()) | Err(Error::NotFound | Error::Malformed) => {}
            Err(e) => return Err(e),
        }
    }
    let what = if trash { Batch::Trash(env.now(), id) } else { Batch::Delete };
    let mut ids = [0; MOST_AT_ONCE];
    let mut n = 0;
    let mut seq = 0;
    while let Some((sector, s)) = if has_changed { store.next_sector(seq).await? } else { None } {
        seq = s;
        let mut offset = 0;
        while let Some((slot, content)) = store.next_record(sector, &mut offset) {
            let one = slot.kind() == Kind::EVENT
                && Event::decode(content).is_ok_and(|e| e.origin.is_some_and(|o| o.event == id));
            if one && n < ids.len() - 1 {
                ids[n] = slot.id;
                n += 1;
            } else if one {
                // Very many: these first, then look again from the start.
                store.all_at_once(what, &ids[..n], env).await?;
                (n, seq) = (0, 0);
                break;
            }
        }
    }
    ids[n] = id;
    store.all_at_once(what, &ids[..=n], env).await
}

/// `event` with the changed occurrences of `old` added to its exceptions:
/// they are records of their own and stay.
pub(crate) fn keep_changed<'a>(
    event: &Event<'a>,
    old: Exceptions,
    days: &'a mut [u8],
) -> Result<Event<'a>, crate::wire::NoSpace> {
    let (mut a, mut b) = days.split_at_mut(days.len() / 2);
    let mut n = 0;
    for e in old.iter().filter(|e| e.changed) {
        let before = if n == 0 { event.except } else { Exceptions::from_stored(&a[..n]) };
        n = before.with(e, b)?.stored().len();
        core::mem::swap(&mut a, &mut b);
    }
    Ok(if n == 0 { *event } else { Event { except: Exceptions::from_stored(&a[..n]), ..*event } })
}
