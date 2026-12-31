//! One sync: look, back up, ask the owner, change the device, then the folder.
//!
//! What is about to be done is written down before it is done, so a sync may
//! break off anywhere. The next one sees how far it got.

use crate::backup;
use crate::convert::{Converter, Rec, origin};
use crate::disk::{self, Folders};
use crate::doc::{Doc, Form};
use crate::folder::{Files, NOTES, Scan, form};
use crate::plan::{Input, Line, Plan, Seen, Step, plan, sorted, version};
use crate::state::{Based, Key, Next, State, Version};
use crate::trouble::Trouble;
use crate::work::{Progress, Tell, Work};
use crate::world::World;
use embassy_futures::block_on;
use embedded_io_async::{Read, Write};
use hand_pim::record::Kind;
use hand_pim::store::{Room, is_category, room_for_copy};
use hand_sync::{Changes, Client, KINDS, Record, Started};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Where things are.
#[derive(Clone, Debug)]
pub struct Place {
    pub folder: PathBuf,
    /// For what handsync remembers, and for backups.
    pub state: PathBuf,
}

impl Place {
    pub fn state_file(&self) -> PathBuf {
        self.state.join("state")
    }

    pub fn pairing_file(&self) -> PathBuf {
        self.state.join("pairing")
    }

    pub fn backups(&self) -> PathBuf {
        self.state.join("backups")
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// Only say what would be done.
    pub dry: bool,
    /// Many deletions are fine.
    pub delete: bool,
    /// Shows a person how far it is.
    pub tell: Option<Tell>,
}

pub(crate) const READING: &str = "Reading the folder";
pub(crate) const BACKUP: &str = "Backup from before";
const SENDING: &str = "Sending to the device";
const WRITING: &str = "Writing into the folder";

#[derive(Debug, Default)]
pub struct Report {
    pub lines: Vec<Line>,
    pub backup: Option<PathBuf>,
    /// The device kept something back.
    pub left_out: bool,
    /// Something changed while it was running; another sync is needed.
    pub again: bool,
    /// Files that others could read and that now hold something private: only
    /// their owner can read them from now on.
    pub closed: Vec<PathBuf>,
    /// Backups with something private in them, though the owner has let no
    /// private entries go this time.
    pub private_backups: usize,
    /// Kinds that the owner did not agree to.
    pub refused: Vec<Kind>,
}

/// Records on their way to the device, in this order.
pub async fn send<S: Read + Write>(
    device: &mut Client<'_, S>,
    all: &[(&Rec, u32)],
    tell: Option<Tell>,
    mut done: impl FnMut(&Rec, Option<u32>),
) -> Result<(), Trouble> {
    let mut waiting = 0;
    let mut progress = Progress::new(tell.filter(|_| !all.is_empty()), SENDING, all.len());
    for (i, (r, over)) in all.iter().enumerate() {
        let r = Record { id: r.id, change: *over, modified: r.modified, class: r.class, content: &r.content };
        device.put(&r).await?;
        waiting += 1;
        if waiting == Client::<S>::AHEAD || i + 1 == all.len() {
            for (r, _) in &all[i + 1 - waiting..=i] {
                done(r, device.stored(r.id).await?);
                progress.step();
            }
            waiting = 0;
        }
    }
    Ok(())
}

/// Add one record on its way to the device, over what is there now, as the
/// device will count it.
pub fn count_one(c: &mut Changes, new: &Rec, w: &World) {
    let Some(k) = c.kinds.get_mut(usize::from(new.class.kind.0)) else { return };
    let there = w.records.get(&new.id);
    k.changed += u32::from(there.is_some());
    k.new += u32::from(there.is_none());
    k.open += u32::from(!new.class.private && w.is_closed(new.id));
}

/// Room for the copies that the device makes of what is replaced. Of what is
/// in its trash nobody here knows the size; it is taken for as long as the
/// new version, or as what was there at the last sync.
pub fn room_for_old<'a>(all: impl Iterator<Item = (&'a Rec, Option<&'a Rec>, u32)>) -> Room {
    all.filter(|(new, _, over)| *over != 0 && !is_category(new.id))
        .map(|(new, old, _)| {
            let old = old.unwrap_or(new);
            room_for_copy(old.class, &old.content)
        })
        .fold(Room::default(), Room::and)
}

/// The most room that is needed at once: a new version is written before the
/// old one can go.
pub fn room<'a>(all: impl Iterator<Item = (&'a Rec, Option<&'a Rec>)>) -> Room {
    let of = |r: &Rec| Room::of(r.class, &r.content);
    let (mut now, mut most) = ([0i64; 3], [0i64; 3]);
    for (new, old) in all {
        let parts = |r: Room| [r.bytes, r.records, r.names].map(i64::from);
        let (new, old) = (parts(of(new)), old.map(|r| parts(of(r))).unwrap_or_default());
        for i in 0..3 {
            most[i] = most[i].max(now[i] + new[i]);
            now[i] += new[i] - old[i];
        }
    }
    let [bytes, records, names] = most.map(|n| n.clamp(0, i64::from(u32::MAX)) as u32);
    Room { bytes, records, names }
}

fn before(files: &Files, state: &State, here: hand_pim::zone::ZoneRule) -> Seen {
    match state.here {
        Some(z) if z != here => files.scan(z).found.into_iter().map(|f| ((f.file, f.at), (f.key, f.seen))).collect(),
        _ => HashMap::new(),
    }
}

/// `now` in seconds since 1970.
pub async fn sync<S: Read + Write>(
    mut device: Client<'_, S>,
    started: Started,
    place: &Place,
    options: Options,
    now: u64,
) -> Result<Report, Trouble> {
    let here = started.zone;
    let mut state = State::load(&place.state_file())?;
    let files = Files::read(&place.folder, &mut Work::new(&mut device, options.tell, READING, 0)).await?;
    let scan = files.scan(here);
    let mut w = World::load(&mut device, &state, options.tell).await?;
    forget_private(&mut state, &w, started, place)?;
    let mut on_disk = state.clone();
    let input = Input {
        world: &w,
        files: &files,
        scan: &scan,
        before: &before(&files, &state, here),
        state: &mut state,
        replica: started.replica,
        now: now.min(u32::MAX.into()) as u32,
        delete: options.delete,
    };
    let mut p = plan(input, Converter::new(here))?;
    let mut report = Report { lines: sorted(std::mem::take(&mut p.lines)), left_out: w.left_out, ..Report::default() };
    if options.dry {
        _ = device.finish(0).await;
        report.private_backups = private_backups(&state, started, place)?;
        return Ok(report);
    }
    let mut failed: HashSet<u32> = HashSet::new();
    if !p.steps.is_empty() {
        let private = p.private.contains(&true);
        let mut work = Work::new(&mut device, options.tell, BACKUP, files.raw.len());
        report.backup = Some(backup::make(place, &w, here, &files, private, now, &mut work).await?);
        drop(work);
        let agreed = ask(&mut device, &p, &w).await?;
        for kind in [Kind::EVENT, Kind::CONTACT, Kind::TASK, Kind::NOTE] {
            if agreed & 1 << kind.0 == 0 {
                report.refused.push(kind);
            }
        }
        let kind_of = |id: &u32, s: &Step| {
            let r = s.up.as_ref().map(|u| &u.0).or(w.records.get(id));
            r.map(|r| r.class.kind).or(s.found.map(|i| scan.found[i].kind()))
        };
        let refused: Vec<u32> = p
            .steps
            .iter()
            .filter(|(id, s)| kind_of(id, s).is_some_and(|k| agreed & 1 << k.0 == 0))
            .map(|s| *s.0)
            .collect();
        failed.extend(&refused);
        refused.iter().for_each(|id| _ = p.steps.remove(id));

        // Written down first, then done.
        note_ups(&mut state, &p, &scan, &w);
        state.last = p.last;
        if !started.private {
            state.forget_private(|_| false);
        }
        state.save(&place.state_file())?;
        on_disk = state.clone();
        change_device(&mut device, &p, &mut w, &mut failed, &mut report, options.tell).await?;
        for id in p.again.iter().filter(|id| failed.contains(id) && p.steps.contains_key(id)) {
            let Some(b) = state.records.get_mut(id) else { continue };
            // The number is ours, and still not free: so the last sync has got
            // there with it, and the owner has closed the entry since.
            if let Some(Next::Up(v)) = std::mem::take(&mut b.next).into_iter().next() {
                (b.base, b.agreed) = (Some(v), true);
            }
        }
        w.link();
    }
    // The folder as it is to become.
    let (new, private) = files_after(&files, &scan, &mut p, &w, &mut failed);
    let mut after = settled(&new, &p, &scan, &w, &state, &failed, here);
    if !started.private {
        after.forget_private(|_| false);
    }
    let mut half = between(&state, &after, &p, &failed);
    if half != on_disk {
        half.save(&place.state_file())?;
    }
    drop(on_disk);
    let all = changed(&files, &new);
    let mut work = Work::new(&mut device, options.tell.filter(|_| !all.is_empty()), WRITING, all.len());
    let mut moved = write(&place.folder, all, &files, &private, &mut report.closed, &mut work).await?;
    drop(work);
    let mut last = after;
    if !moved.is_empty() {
        report.again = true;
        // Names of private notes are not readable in there.
        moved.extend(moved.clone().iter().map(|m| last.salt.name(m)));
        // What was to be written there is still open.
        for (id, b) in std::mem::take(&mut half.records) {
            let file = last.records.get(&id).map_or(&b.file, |l| &l.file);
            if moved.contains(file) || moved.contains(&b.file) {
                last.records.insert(id, b);
            }
        }
    }
    if last != half {
        last.save(&place.state_file())?;
    }
    // Only now may the device forget what was deleted.
    let all = failed.is_empty() && !report.again;
    // All is done; if this gets lost, the next sync says it.
    _ = device.finish(if all { w.change } else { 0 }).await;
    // This can take long, and the device has nothing to do with it.
    report.private_backups = private_backups(&last, started, place)?;
    Ok(report)
}

/// If the owner lets no private records go, none of their contents stay in
/// what handsync remembers. This is written at once, whatever comes next.
pub fn forget_private(state: &mut State, w: &World, started: Started, place: &Place) -> Result<(), Trouble> {
    let shown = |id: &u32| w.records.contains_key(id) || w.deleted.contains_key(id);
    if !started.private && state.forget_private(|id| w.left_out && !shown(&id)) {
        state.save(&place.state_file())?;
    }
    Ok(())
}

/// How many backups still have what the owner lets go no more.
pub fn private_backups(state: &State, started: Started, place: &Place) -> Result<usize, Trouble> {
    if started.private { Ok(0) } else { Ok(backup::with_private(place, state)?.len()) }
}

/// Ask the owner, if anything on the device is to change. Returns the kinds.
async fn ask<S: Read + Write>(device: &mut Client<'_, S>, p: &Plan, w: &World) -> Result<u8, Trouble> {
    let mut c = Changes::default();
    let mut change = false;
    for (id, s) in &p.steps {
        let kind = s.up.as_ref().map(|u| &u.0).or(w.records.get(id)).map(|r| r.class.kind.0);
        let Some(count) = kind.and_then(|k| c.kinds.get_mut(usize::from(k))) else { continue };
        count.delete += u32::from(s.delete_there.is_some());
        count.get += u32::from(s.down || s.delete_here);
        change |= s.up.is_some() || s.delete_there.is_some();
        if let Some((r, _)) = &s.up {
            count_one(&mut c, r, w);
        }
    }
    if !change {
        return Ok(u8::MAX);
    }
    const { assert!(KINDS <= 8) };
    let all = order(p);
    c.room = room(all.iter().map(|(r, _)| (*r, w.records.get(&r.id))));
    c.old = room_for_old(all.iter().map(|(r, over)| (*r, w.records.get(&r.id), *over)));
    Ok(device.propose(&c).await?)
}

/// Names of categories first, then the changed days of repeating events: if
/// it breaks off then, a day shows twice for a while, and none is missing.
fn order(p: &Plan) -> Vec<(&Rec, u32)> {
    let mut all: Vec<(&Rec, u32)> = p.steps.values().filter_map(|s| s.up.as_ref()).map(|(r, o)| (r, *o)).collect();
    all.sort_by_key(|(r, _)| {
        let rank = if is_category(r.id) {
            0
        } else if r.class.kind == Kind::EVENT && origin(&r.content).is_some() {
            1
        } else {
            2
        };
        (rank, r.id)
    });
    all
}

fn note_ups(state: &mut State, p: &Plan, scan: &Scan, w: &World) {
    for (id, s) in &p.steps {
        // Without an entry of its own it is a copy, which is known by its id.
        let (Some((r, _)), Some(found)) = (&s.up, s.found) else { continue };
        // The device's own version, closed. Until the folder's has got there as
        // a copy, both count as changed, or the folder's would be lost.
        if s.needs.is_some() {
            continue;
        }
        let f = &scan.found[found];
        let mut v = version(w, r, f.seen);
        if s.merged {
            // No category has this name, so it counts as changed there.
            v.category = "\0".into();
        }
        let new = || Based {
            key: f.key.clone(),
            file: f.file.clone(),
            base: None,
            next: Vec::new(),
            agreed: false,
            gone: false,
        };
        let b = state.records.entry(*id).or_insert_with(new);
        if let Some(d) = w.records.get(id).filter(|_| b.base.is_none()) {
            // Without this the number would count as a new one, and what is
            // there now for this one. Its entry in the folder is another.
            (b.base, b.agreed) = (Some(version(w, d, !f.seen)), true);
        }
        // One that is sent again may have arrived the first time.
        b.next.truncate(1);
        b.next.push(Next::Up(v));
    }
}

async fn change_device<S: Read + Write>(
    device: &mut Client<'_, S>,
    p: &Plan,
    w: &mut World,
    failed: &mut HashSet<u32>,
    report: &mut Report,
    tell: Option<Tell>,
) -> Result<(), Trouble> {
    let mut new = Vec::new();
    let all = order(p);
    send(device, &all, tell, |r, change| match change {
        Some(change) => new.push(Rec { change, ..r.clone() }),
        None => {
            failed.insert(r.id);
            report.again = true;
        }
    })
    .await?;
    // As long as one of its days is open, the closing of a repeating event is
    // not done.
    let days = p.steps.iter().filter(|(id, _)| failed.contains(id));
    let days = days.filter_map(|(_, s)| origin(&s.up.as_ref()?.0.content));
    let open: Vec<u32> = days.map(|o| o.event).filter(|s| p.closing.contains(s)).collect();
    failed.extend(open);
    w.records.extend(new.into_iter().map(|r| (r.id, r)));

    // A repeating event and its changed days leave together, and could be
    // brought back together.
    let mut groups: BTreeMap<u32, Vec<(u32, u32)>> = BTreeMap::new();
    for (id, s) in &p.steps {
        let Some(change) = s.delete_there else { continue };
        let series = w.records.get(id).and_then(|r| w.series(r)).map(|(s, _)| s.id);
        let first = series.filter(|s| p.steps.get(s).is_some_and(|s| s.delete_there.is_some())).unwrap_or(*id);
        let group = groups.entry(first).or_default();
        if first == *id { group.insert(0, (*id, change)) } else { group.push((*id, change)) }
    }
    for group in groups.values().flat_map(|g| g.chunks(Client::<S>::TOGETHER)) {
        let gone = |id, change: Option<u32>| match change {
            Some(change) => {
                w.records.remove(&id);
                w.deleted.insert(id, change);
            }
            None => {
                failed.insert(id);
                report.again = true;
            }
        };
        device.delete(group, gone).await?;
    }
    Ok(())
}

fn default_file(kind: Kind) -> &'static str {
    match kind {
        Kind::CONTACT => "Contacts.vcf",
        Kind::TASK => "Tasks.ics",
        _ => "Calendar.ics",
    }
}

/// Also gives the files into which something private is written.
fn files_after(
    files: &Files,
    scan: &Scan,
    p: &mut Plan,
    w: &World,
    failed: &mut HashSet<u32>,
) -> (Files, HashSet<String>) {
    let mut new = files.clone();
    let mut private = HashSet::new();
    let mut paths: HashSet<String> = files.raw.keys().map(|f| f.to_lowercase()).collect();
    let mut put_in: HashMap<u32, String> = HashMap::new();
    let ids: Vec<u32> = p.steps.keys().copied().collect();
    for id in ids {
        let s = &p.steps[&id];
        let waits = s.needs.is_some_and(|n| failed.contains(&n) || !w.records.contains_key(&n));
        if failed.contains(&id) || waits {
            failed.insert(id);
            continue;
        }
        let f = s.found.map(|i| &scan.found[i]);
        if s.delete_here
            && let Some(f) = f
        {
            match f.at.and_then(|at| Some((at, new.docs.get_mut(&f.file)?))) {
                Some((at, doc)) => doc.remove(at),
                None => _ = new.raw.remove(&f.file),
            }
        }
        let (true, Some(r)) = (s.down, w.records.get(&id)) else { continue };
        let old = f.and_then(|f| f.at.and_then(|at| new.docs.get(&f.file)?.entry(at))).map(<[u8]>::to_vec);
        let Some(text) = p.maker.text(w, r, old.as_deref()) else {
            failed.insert(id);
            continue;
        };
        if r.class.kind == Kind::NOTE {
            let path = f.map(|f| f.file.clone()).unwrap_or_else(|| note_path(r, &mut paths));
            p.new_notes.insert(path.clone(), id);
            if r.class.private {
                private.insert(path.clone());
            }
            new.raw.insert(path, text);
            continue;
        }
        let series = w.series(r).map(|(s, _)| s.id);
        let beside =
            |id: u32| put_in.get(&id).cloned().or_else(|| p.place.get(&id).map(|i| scan.found[*i].file.clone()));
        let file = f.map(|f| f.file.clone()).or_else(|| series.and_then(beside));
        let file = file.unwrap_or_else(|| {
            // In the owner's own spelling, if there is one.
            let name = default_file(r.class.kind);
            new.docs.keys().find(|f| f.eq_ignore_ascii_case(name)).cloned().unwrap_or(name.into())
        });
        if r.class.private {
            private.insert(file.clone());
        }
        let empty = Doc::new(form(&file).unwrap_or(Form::Calendar));
        new.docs.entry(file.clone()).or_insert(empty).put(f.and_then(|f| f.at), &text);
        put_in.insert(id, file);
    }
    (new, private)
}

fn note_path(r: &Rec, taken: &mut HashSet<String>) -> String {
    let title = hand_pim::record::Note::decode(&r.content).map(|n| n.title().to_owned()).unwrap_or_default();
    let mut b = [0; 100];
    let name = hand_pim::notes::file_name(&title, &mut b);
    let name = name.strip_suffix(".md").unwrap_or(name);
    let mut path = format!("{NOTES}/{name}.md");
    let mut n = 1;
    // Some file systems take no notice of case.
    while !taken.insert(path.to_lowercase()) {
        n += 1;
        path = format!("{NOTES}/{name} {n}.md");
    }
    path
}

/// Write all records into an empty folder. Returns how many there are.
pub fn files_of(w: &World, convert: Converter, to: &Path, tell: Option<Tell>) -> Result<usize, Trouble> {
    let mut p = Plan::empty(convert);
    p.steps = w.entries().map(|r| (r.id, Step { down: true, ..Step::default() })).collect();
    let old = Files::default();
    let mut failed = HashSet::new();
    let (new, private) = files_after(&old, &Scan::default(), &mut p, w, &mut failed);
    let all = changed(&old, &new);
    let mut work = Work::alone(tell, WRITING, all.len());
    block_on(write(to, all, &old, &private, &mut Vec::new(), &mut work))?;
    Ok(p.steps.len() - failed.len())
}

/// The state after all is written.
fn settled(
    new: &Files,
    p: &Plan,
    scan: &Scan,
    w: &World,
    state: &State,
    failed: &HashSet<u32>,
    here: hand_pim::zone::ZoneRule,
) -> State {
    let mut read = new.clone();
    for (file, doc) in &mut read.docs {
        // As it will be read next time.
        if let Some(form) = form(file)
            && let Ok(d) = Doc::read(form, &doc.text())
        {
            *doc = d;
        }
    }
    let now = read.scan(here);
    let places: HashMap<&Key, usize> = now.found.iter().enumerate().map(|(i, f)| (&f.key, i)).collect();
    let notes: HashMap<u32, &String> = p.new_notes.iter().map(|(file, id)| (*id, file)).collect();
    let mut s = State { here: Some(here), last: p.last, salt: state.salt, records: BTreeMap::new() };
    let stays = |id: &u32| failed.contains(id) || p.held.contains(id);
    for (id, b) in state.records.iter().filter(|(id, _)| stays(id)) {
        let mut b = b.clone();
        // If something was not done, it is looked at again next time.
        b.gone = !p.place.contains_key(id) && (b.gone || failed.is_empty());
        s.records.insert(*id, b);
    }
    for r in w.entries().filter(|r| !stays(&r.id)) {
        let found = p.place.get(&r.id).map(|i| &scan.found[*i]);
        let key = if r.class.kind == Kind::NOTE {
            let path = found.map(|f| &f.file).or(notes.get(&r.id).copied()).cloned();
            Key { kind: r.class.kind.0, uid: path.unwrap_or_default(), day: None }
        } else {
            let series = w.series(r);
            let uid = p.maker.named(series.map_or(r.id, |s| s.0.id)).unwrap_or_default().to_owned();
            Key { kind: r.class.kind.0, uid, day: series.map(|s| s.1) }
        };
        let place = places.get(&key).or_else(|| places.get(&found?.key));
        let Some(f) = place.map(|i| &now.found[*i]) else { continue };
        let base = Some(version(w, r, f.seen));
        let (key, file) = (f.key.clone(), f.file.clone());
        s.records.insert(r.id, Based { key, file, base, next: Vec::new(), agreed: true, gone: false });
    }
    s
}

/// The state while files are being written: what is new in them is noted as
/// begun, all else as done.
fn between(state: &State, after: &State, p: &Plan, failed: &HashSet<u32>) -> State {
    let mut s = State { here: state.here, last: after.last, salt: after.salt, records: BTreeMap::new() };
    for (id, a) in &after.records {
        let Some(step) = p.steps.get(id).filter(|s| s.down && !failed.contains(id)) else {
            s.records.insert(*id, a.clone());
            continue;
        };
        let mut b = state.records.get(id).cloned().unwrap_or(Based { base: None, agreed: false, ..a.clone() });
        for n in std::mem::take(&mut b.next) {
            let Next::Up(v) = n else { continue };
            if step.up.is_some() {
                // The device has it by now.
                (b.base, b.agreed) = (Some(v), true);
            }
        }
        let begun: Option<Version> = a.base.clone();
        b.next.extend(begun.map(Next::Down));
        s.records.insert(*id, b);
    }
    for (id, b) in &state.records {
        if p.steps.get(id).is_some_and(|s| s.delete_here && !failed.contains(id)) {
            s.records.insert(*id, b.clone());
        }
    }
    if state.here.is_none() {
        s.here = after.here;
    }
    s
}

/// The files that are to become other ones; `None`: that go.
fn changed<'a>(old: &'a Files, new: &'a Files) -> BTreeMap<&'a String, Option<Vec<u8>>> {
    let mut all: BTreeMap<&String, Option<Vec<u8>>> = BTreeMap::new();
    for file in new.docs.keys() {
        // Only those with changes were touched.
        let text = new.docs[file].text();
        let same = old.docs.get(file).is_some_and(|d| d.text() == text);
        if !same {
            all.insert(file, Some(text));
        }
    }
    for (file, text) in new.raw.iter().filter(|(f, _)| !new.docs.contains_key(*f)) {
        if old.raw.get(file) != Some(text) {
            all.insert(file, Some(text.clone()));
        }
    }
    for file in old.raw.keys().filter(|f| !new.raw.contains_key(*f)) {
        all.insert(file, None);
    }
    all
}

/// Returns the files that somebody else has changed since they were read, and
/// that were therefore left alone. When it returns, all of it is on the disk.
async fn write<S: Read + Write>(
    root: &Path,
    all: BTreeMap<&String, Option<Vec<u8>>>,
    old: &Files,
    private: &HashSet<String>,
    closed: &mut Vec<PathBuf>,
    work: &mut Work<'_, '_, S>,
) -> Result<HashSet<String>, Trouble> {
    let mut moved = HashSet::new();
    let mut folders = Folders::default();
    for (file, text) in all {
        let path = root.join(file);
        let trouble = |e| Trouble::file(&path, &e);
        disk::within(root, file).map_err(trouble)?;
        if disk::read(&path).map_err(trouble)?.as_ref() != old.raw.get(file) {
            moved.insert(file.clone());
            continue;
        }
        match text {
            Some(text) => {
                if let Some(dir) = path.parent() {
                    disk::make_dir_in(dir, &mut folders).map_err(trouble)?;
                }
                if disk::replace_in(&path, &text, private.contains(file), &mut folders).map_err(trouble)? {
                    closed.push(path.clone());
                }
            }
            None => disk::remove_in(&path, &mut folders).map_err(trouble)?,
        }
        work.step().await;
    }
    while let Some(done) = folders.flush_one() {
        done.map_err(|e| Trouble::file(root, &e))?;
        work.step().await;
    }
    Ok(moved)
}
