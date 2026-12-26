//! Backups: made before each sync that changes something, put back on demand.

use crate::convert::{Converter, Rec};
use crate::disk;
use crate::folder::Files;
use crate::plan::{Line, What, sorted};
use crate::state::{Backup, State};
use crate::sync::{Place, Report, count_one, files_of, forget_private, private_backups, room, room_for_old, send};
use crate::trouble::Trouble;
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
/// that there is something private in the files.
pub fn make(
    place: &Place,
    w: &World,
    here: ZoneRule,
    files: &Files,
    private: bool,
    now: u64,
) -> Result<PathBuf, Trouble> {
    let all = place.backups();
    // It has this name only when it is complete.
    let part = all.join(".part");
    let trouble = |e| Trouble::file(&part, &e);
    if part.exists() {
        std::fs::remove_dir_all(&part).map_err(trouble)?;
    }
    for (file, raw) in &files.raw {
        let path = part.join("files").join(file);
        path.parent().map_or(Ok(()), disk::make_dir).map_err(trouble)?;
        disk::replace(&path, raw, false).map_err(trouble)?;
    }
    disk::make_dir(&part).map_err(trouble)?;
    if private {
        disk::replace(&part.join(PRIVATE), b"", false).map_err(trouble)?;
    }
    let records: Vec<&Rec> = w.records.values().collect();
    Backup::save(&part.join(DEVICE), &here, w.left_out, records.into_iter())?;
    let mut to = all.join(stamp(now));
    let mut n = 1;
    while to.exists() {
        n += 1;
        to = all.join(format!("{}-{n}", stamp(now)));
    }
    std::fs::rename(&part, &to).map_err(trouble)?;
    prune(&all).map_err(|e| Trouble::file(&all, &e))?;
    Ok(to)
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

fn prune(all: &Path) -> std::io::Result<()> {
    let place = Place { folder: PathBuf::new(), state: all.parent().unwrap_or(all).to_owned() };
    for n in unneeded(&list(&place)?) {
        std::fs::remove_dir_all(all.join(n))?;
    }
    Ok(())
}

/// Put back what is missing on the device or different there. Deletes nothing.
pub async fn restore<S: Read + Write>(
    mut device: Client<'_, S>,
    started: Started,
    place: &Place,
    backup: &Backup,
    dry: bool,
    now: u64,
) -> Result<Report, Trouble> {
    let mut state = State::load(&place.state_file())?;
    let w = World::load(&mut device, &state).await?;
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
                Some(t) if t.class.private && !r.class.private => What::OpenThere,
                Some(_) => What::ChangedThere,
                None => What::NewThere,
            };
            report.lines.push(Line { what, kind: r.class.kind, title: r.title() });
        }
    }
    all.sort_by_key(|(r, _)| (!is_category(r.id), r.id));
    if !dry && !all.is_empty() {
        let files = Files::read(&place.folder)?;
        let private = files.scan(started.zone).found.iter().any(|f| f.read.private);
        report.backup = Some(make(place, &w, started.zone, &files, private, now)?);
        let mut c = Changes::default();
        for (r, _) in &all {
            count_one(&mut c, r, w.records.get(&r.id));
        }
        c.room = room(all.iter().map(|(r, _)| (*r, w.records.get(&r.id))));
        c.old = room_for_old(all.iter().map(|(r, over)| (*r, w.records.get(&r.id), *over)));
        let agreed = device.propose(&c).await?;
        report.refused = (1..5).map(hand_pim::record::Kind).filter(|k| agreed & 1 << k.0 == 0).collect();
        all.retain(|(r, _)| agreed & 1 << r.class.kind.0 != 0);
        let mut held = Vec::new();
        send(&mut device, &all, |r, change| {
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
    report.private_backups = private_backups(&state, started, place)?;
    _ = device.finish(0).await;
    Ok(report)
}

/// Write a backup as ordinary files into an empty folder.
pub fn export(backup: &Backup, to: &Path) -> Result<usize, Trouble> {
    disk::make_dir(to).map_err(|e| Trouble::file(to, &e))?;
    if std::fs::read_dir(to).map_err(|e| Trouble::file(to, &e))?.next().is_some() {
        return Err(Trouble::File(to.display().to_string(), "is not empty".into()));
    }
    let mut w = World { records: backup.records.iter().map(|r| (r.id, r.clone())).collect(), ..World::default() };
    w.link();
    files_of(&w, Converter::new(backup.here), to)
}
