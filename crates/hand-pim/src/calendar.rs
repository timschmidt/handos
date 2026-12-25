//! Changes to single occurrences of repeating events.
//!
//! A changed occurrence is an event of its own that names the event it came
//! from ([`Origin`]); that event lists the day as an exception.

use crate::record::{Event, Exception, Exceptions, Kind, Origin};
use crate::store::{Class, Env, Error, MAX_CONTENT, Store};
use embedded_storage_async::nor_flash::NorFlash;

/// Work space for these changes, meant for PSRAM.
pub struct Scratch {
    pub(crate) read: [u8; MAX_CONTENT],
    pub(crate) write: [u8; MAX_CONTENT],
    other: [u8; MAX_CONTENT],
    pub(crate) days: [u8; 4096],
}

impl Scratch {
    pub const NEW: Scratch =
        Scratch { read: [0; MAX_CONTENT], write: [0; MAX_CONTENT], other: [0; MAX_CONTENT], days: [0; 4096] };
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
    let (meta, content) = store.read(id, &mut scratch.read).await?;
    let mut event = Event::decode(content)?;
    event.except = event.except.with(Exception { day, changed: false }, &mut scratch.days)?;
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
    let (meta, content) = store.read(id, &mut scratch.read).await?;
    if meta.kind != Kind::EVENT {
        return Err(Error::NotFound);
    }
    let mut event = Event::decode(content)?;
    let single = Event { rule: None, other_rule: "", origin: Some(Origin { event: id, day }), ..*changed };
    let single = Event { except: Default::default(), uid: event.uid, ..single };
    event.except = event.except.with(Exception { day, changed: true }, &mut scratch.days)?;
    let class = Class { kind: Kind::EVENT, category: meta.category, private: meta.private };
    let (new, old) = (single.encode(&mut scratch.other)?, event.encode(&mut scratch.write)?);
    store.add_linked(class, new, id, old, env).await
}

/// Delete an event the way its owner means it: a changed occurrence is gone
/// for good, and a repeating event takes its changed occurrences along.
pub async fn delete_event<F: NorFlash>(
    store: &mut Store<'_, F>,
    id: u32,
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
    if has_changed {
        let mut seq = 0;
        while let Some((sector, s)) = store.next_sector(seq).await? {
            let mut offset = 0;
            let found = core::iter::from_fn(|| {
                let (slot, content) = store.next_record(sector, &mut offset)?;
                let of = Event::decode(content).ok().filter(|_| slot.kind() == Kind::EVENT).and_then(|e| e.origin);
                Some((slot.id, of.is_some_and(|o| o.event == id)))
            })
            .find(|f| f.1);
            match found {
                // The same sector again: there may be more.
                Some((id, _)) => store.delete(id, env).await?,
                None => seq = s,
            }
        }
    }
    store.delete(id, env).await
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
