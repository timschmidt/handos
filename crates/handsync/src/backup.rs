//! Backups: made before each sync that changes something, put back on demand.

use crate::convert::{Converter, Rec};
use crate::disk::{self, Folders};
use crate::folder::Files;
use crate::plan::{Line, What, sorted};
use crate::state::{Backup, State};
use crate::sync::{
    BACKUP, Options, Place, READING, Report, count_one, files_of, forget_private, private_backups, room, room_for_old,
    send,
};
use crate::trouble::Trouble;
use crate::work::{Tell, Work};
use crate::world::World;
use embedded_io_async::{Read, Write};
use hand_pim::store::{FIRST_ID, LAST_IN_RANGE, is_category};
use hand_pim::time::Date;
use hand_pim::zone::ZoneRule;
use hand_sync::{Changes, Client, Started};
use std::path::{Path, PathBuf};

pub const DEVICE: &str = "device.hsb";
/// Lies in a backup whose copies of files have something private in them.
const PRIVATE: &str = "private";
/// And the copies.
const FILES: &str = "files";
const DAILY: usize = 7;
const WEEKLY: usize = 4;

/// `20261225-150054`, in UTC.
fn stamp(now: u64) -> String {
    let (day, secs) = ((now / 86_400) as i32, now % 86_400);
    let d = Date::from_number(day);
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", d.year, d.month, d.day, secs / 3600, secs / 60 % 60, secs % 60)
}

/// The day of a backup's name.
fn day(name: &str) -> Option<i32> {
    let n = |r: std::ops::Range<usize>| name.get(r)?.parse::<u16>().ok();
    let good = name.len() >= 15 && name.as_bytes()[8] == b'-';
    Date::new(n(0..4)?.into(), n(4..6)? as u8, n(6..8)? as u8).filter(|_| good).map(|d| d.number())
}

/// Copies of the folder's files and of the device's records. `private` says
/// that there is something private in the files. The last backup will do if it
/// is the same: then a sync broke off after it, and the next one gets further.
pub async fn make<S: Read + Write>(
    place: &Place,
    w: &World,
    here: ZoneRule,
    files: &Files,
    private: bool,
    now: u64,
    work: &mut Work<'_, '_, S>,
) -> Result<PathBuf, Trouble> {
    let all = place.backups();
    let records: Vec<&Rec> = w.records.values().collect();
    let device = Backup::bytes(&here, w.left_out, records.into_iter());
    let last = list(place).map_err(|e| Trouble::file(&all, &e))?.pop().map(|n| all.join(n));
    // One that cannot be read will not do.
    if let Some(last) = last
        && is_the_same(&last, &device, files, private, work).await.unwrap_or(false)
    {
        // The other sync may have come to its end before this.
        disk::sync_dir(&all).map_err(|e| Trouble::file(&all, &e))?;
        return Ok(last);
    }
    // It has this name only when it is complete.
    let part = all.join(".part");
    let trouble = |e| Trouble::file(&part, &e);
    if part.exists() {
        std::fs::remove_dir_all(&part).map_err(trouble)?;
    }
    let mut folders = Folders::default();
    disk::make_dir_in(&part, &mut folders).map_err(trouble)?;
    for (file, raw) in &files.raw {
        let path = part.join(FILES).join(file);
        path.parent().map_or(Ok(()), |dir| disk::make_dir_in(dir, &mut folders)).map_err(trouble)?;
        disk::create_in(&path, raw, &mut folders).map_err(trouble)?;
        work.step().await;
    }
    if private {
        disk::create_in(&part.join(PRIVATE), b"", &mut folders).map_err(trouble)?;
    }
    disk::create_in(&part.join(DEVICE), &device, &mut folders).map_err(trouble)?;
    // All of it is on the disk before it counts.
    while let Some(done) = folders.flush_one() {
        done.map_err(trouble)?;
        work.step().await;
    }
    let mut to = all.join(stamp(now));
    let mut n = 1;
    while to.exists() {
        n += 1;
        to = all.join(format!("{}-{n}", stamp(now)));
    }
    disk::name_dir(&part, &to).map_err(trouble)?;
    let old = list(place).map_err(|e| Trouble::file(&all, &e))?;
    for n in unneeded(&old) {
        std::fs::remove_dir_all(all.join(n)).map_err(|e| Trouble::file(&all, &e))?;
        work.step().await;
    }
    Ok(to)
}

/// Whether a backup holds just this.
async fn is_the_same<S: Read + Write>(
    backup: &Path,
    device: &[u8],
    files: &Files,
    private: bool,
    work: &mut Work<'_, '_, S>,
) -> std::io::Result<bool> {
    if backup.join(PRIVATE).exists() != private || disk::read(&backup.join(DEVICE))?.as_deref() != Some(device) {
        return Ok(false);
    }
    let (root, mut left) = (backup.join(FILES), files.raw.len());
    let mut dirs = vec![root.clone()];
    while let Some(dir) = dirs.pop().filter(|d| d.exists()) {
        for e in std::fs::read_dir(&dir)? {
            let path = e?.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            let ours = path.strip_prefix(&root).ok().and_then(Path::to_str).and_then(|n| files.raw.get(n));
            if ours.is_none() || disk::read(&path)?.as_ref() != ours {
                return Ok(false);
            }
            left -= 1;
            work.step().await;
        }
    }
    Ok(left == 0)
}

/// The names of all backups, oldest first.
pub fn list(place: &Place) -> std::io::Result<Vec<String>> {
    let dir = match std::fs::read_dir(place.backups()) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        d => d?,
    };
    let mut all: Vec<String> = dir.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect();
    all.retain(|n| day(n).is_some());
    all.sort();
    Ok(all)
}

/// The backups that have something private in them, or what is private or
/// hidden now.
pub fn with_private(place: &Place, state: &State) -> Result<Vec<String>, Trouble> {
    let now = |id: &u32| {
        let version = state.records.get(id).and_then(|b| b.base.as_ref());
        version.is_some_and(|v| v.rec.class.private || !v.is_whole())
    };
    let all = list(place).map_err(|e| Trouble::file(&place.backups(), &e))?;
    let has = |name: &String| {
        let dir = place.backups().join(name);
        dir.join(PRIVATE).exists()
            || Backup::load(&dir.join(DEVICE))
                .ok()
                .flatten()
                .is_some_and(|b| b.records.iter().any(|r| r.class.private || now(&r.id)))
    };
    Ok(all.into_iter().filter(has).collect())
}

/// Delete those. Returns how many there were.
pub fn remove_private(place: &Place) -> Result<usize, Trouble> {
    let names = with_private(place, &State::load(&place.state_file())?)?;
    let part = place.backups().join(".part");
    for n in &names {
        let trouble = |e| Trouble::file(&place.backups().join(n), &e);
        if part.exists() {
            std::fs::remove_dir_all(&part).map_err(trouble)?;
        }
        // If this breaks off, half a backup is none, and the next one clears it away.
        std::fs::rename(place.backups().join(n), &part).map_err(trouble)?;
        std::fs::remove_dir_all(&part).map_err(trouble)?;
    }
    Ok(names.len())
}

/// Of each of the last days the first backup, which is from before that day's
/// changes, and of each of the last weeks. Today's all stay.
fn unneeded(names: &[String]) -> Vec<&String> {
    let Some(today) = names.last().and_then(|n| day(n)) else { return Vec::new() };
    let (mut days, mut weeks) = (Vec::new(), Vec::new());
    let mut keep = std::collections::HashSet::new();
    let first_of = |same: &dyn Fn(i32) -> bool| names.iter().find(|n| day(n).is_some_and(same));
    for d in names.iter().rev().filter_map(|n| day(n)) {
        if !days.contains(&d) && days.len() < DAILY {
            days.push(d);
            keep.extend(first_of(&|x| x == d));
        }
        let week = d.div_euclid(7);
        if !weeks.contains(&week) && weeks.len() < WEEKLY {
            weeks.push(week);
            keep.extend(first_of(&|x| x.div_euclid(7) == week));
        }
    }
    names.iter().filter(|n| day(n) != Some(today) && !keep.contains(n)).collect()
}

/// Put back what is missing on the device or different there. Deletes nothing.
pub async fn restore<S: Read + Write>(
    mut device: Client<'_, S>,
    started: Started,
    place: &Place,
    backup: &Backup,
    options: Options,
    now: u64,
) -> Result<Report, Trouble> {
    let mut state = State::load(&place.state_file())?;
    let w = World::load(&mut device, &state, options.tell).await?;
    forget_private(&mut state, &w, started, place)?;
    let mut all: Vec<(&Rec, u32)> = Vec::new();
    let mut report = Report { left_out: w.left_out, ..Report::default() };
    for r in &backup.records {
        let there = w.records.get(&r.id);
        if there.is_some_and(|t| t.digest() == r.digest()) {
            continue;
        }
        let over = there.map(|t| t.change).or(w.deleted.get(&r.id).copied()).unwrap_or(0);
        let numbered = is_category(r.id) || (r.id >= FIRST_ID && r.id % FIRST_ID < LAST_IN_RANGE);
        if over == 0 && !numbered {
            let why = "has a number that no device gives";
            report.lines.push(Line { what: What::Held(why), kind: r.class.kind, title: r.title() });
            continue;
        }
        all.push((r, over));
        if !is_category(r.id) {
            let what = match there {
                _ if !r.class.private && w.is_closed(r.id) => What::OpenThere,
                Some(_) => What::ChangedThere,
                None => What::NewThere,
            };
            report.lines.push(Line { what, kind: r.class.kind, title: r.title() });
        }
    }
    all.sort_by_key(|(r, _)| (!is_category(r.id), r.id));
    if !options.dry && !all.is_empty() {
        let mut work = Work::new(&mut device, options.tell, READING, 0);
        let files = Files::read(&place.folder, &mut work).await?;
        drop(work);
        let private = files.scan(started.zone).found.iter().any(|f| f.read.private);
        let mut work = Work::new(&mut device, options.tell, BACKUP, files.raw.len());
        report.backup = Some(make(place, &w, started.zone, &files, private, now, &mut work).await?);
        drop(work);
        let mut c = Changes::default();
        for (r, _) in &all {
            count_one(&mut c, r, &w);
        }
        c.room = room(all.iter().map(|(r, _)| (*r, w.records.get(&r.id))));
        c.old = room_for_old(all.iter().map(|(r, over)| (*r, w.records.get(&r.id), *over)));
        let agreed = device.propose(&c).await?;
        report.refused = (1..5).map(hand_pim::record::Kind).filter(|k| agreed & 1 << k.0 == 0).collect();
        all.retain(|(r, _)| agreed & 1 << r.class.kind.0 != 0);
        let mut held = Vec::new();
        send(&mut device, &all, options.tell, |r, change| {
            if change.is_none() {
                let why = "not put back, because the device keeps something from this computer. Allow private entries \
                           there, and restore again";
                held.push(Line { what: What::Held(why), kind: r.class.kind, title: r.title() });
            }
        })
        .await?;
        report.lines.extend(held);
    }
    report.lines = sorted(report.lines);
    _ = device.finish(0).await;
    report.private_backups = private_backups(&state, started, place)?;
    Ok(report)
}

/// Write a backup as ordinary files into an empty folder.
pub fn export(backup: &Backup, to: &Path, tell: Option<Tell>) -> Result<usize, Trouble> {
    disk::make_dir(to).map_err(|e| Trouble::file(to, &e))?;
    if std::fs::read_dir(to).map_err(|e| Trouble::file(to, &e))?.next().is_some() {
        return Err(Trouble::File(to.display().to_string(), "is not empty".into()));
    }
    let mut w = World { records: backup.records.iter().map(|r| (r.id, r.clone())).collect(), ..World::default() };
    w.link();
    files_of(&w, Converter::new(backup.here), to, tell)
}
