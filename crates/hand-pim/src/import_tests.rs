//! Files into the store, again and again, without doubles or lost edits,
//! and with the power cut at every step.

use crate::calendar::*;
use crate::csv;
use crate::ics::{IcsWriter, Item, Reader};
use crate::import::*;
use crate::record::*;
use crate::rule::{End, Rule};
use crate::store::*;
use crate::testing::*;
use crate::time::{Date, Local};
use crate::zone::{Zone, ZoneRule};
use std::collections::BTreeMap;

type S<'m, 'f> = Store<'m, &'f mut Flash>;

fn here() -> ZoneRule {
    Zone::by_name("Europe/Berlin").unwrap().rule(&ZoneRule::UTC)
}

fn formatted(sectors: usize) -> Flash {
    let mut f = Flash::new(sectors);
    run(Store::<&mut Flash>::format(&mut &mut f, &mut Box::new(Work::NEW))).unwrap();
    f
}

fn open<'m, 'f>(flash: &'f mut Flash, arena: &'m mut Small) -> Result<S<'m, 'f>, Error> {
    let mut s = run(Store::mount(flash, arena.memory(), 1))?.0;
    // The file has private events; without the key the import would stop there.
    run(s.unlock(&[5; 32], &mut TestEnv::new()))?;
    Ok(s)
}

/// Give `f` each item of a calendar.
fn items(file: &str, mut f: impl FnMut(Item) -> Result<(), Error>) -> Result<(), Error> {
    let (mut a, mut b) = (vec![0; 9000], vec![0; 9000]);
    let mut r = Reader::new(&mut a, &mut b, here());
    let mut rest = file.as_bytes();
    loop {
        let n = r.push(rest);
        rest = &rest[n..];
        if rest.is_empty() {
            r.end();
        }
        while let Some(i) = r.item() {
            f(i)?;
        }
        if rest.is_empty() {
            return Ok(());
        }
    }
}

fn import(s: &mut S, file: &str, doubt: Doubt, now: u32) -> Result<(Counts, Vec<Outcome>), Error> {
    let mut table = vec![(0, 0); 500];
    let (mut scratch, mut env) = (Box::new(Scratch::NEW), TestEnv::new());
    env.0 = now;
    let mut to = run(Importer::new(s, &mut table, here(), doubt))?;
    let mut outcomes = Vec::new();
    items(file, |i| {
        outcomes.push(match i {
            Item::Event(e) => {
                let c = run(category_for(s, e.category, &mut env))?;
                run(to.event(s, &e, c, &mut scratch, &mut env))?
            }
            Item::Task(t) => run(to.task(s, &t, 0, &mut scratch, &mut env))?,
        });
        Ok(())
    })?;
    Ok((to.counts, outcomes))
}

fn read(s: &mut S, file: &str) -> Counts {
    import(s, file, Doubt::default(), 1_798_000_000).unwrap().0
}

fn events(s: &mut S) -> Vec<(u32, String, Option<Origin>)> {
    let mut b = vec![0; MAX_CONTENT];
    let listed = (0..).map_while(|i| s.nth(i)).filter(|e| e.record && !e.deleted && e.kind == Kind::EVENT);
    let ids: Vec<u32> = listed.map(|e| e.id).collect();
    let mut v = Vec::new();
    for id in ids {
        let e = Event::decode(run(s.read(id, &mut b)).unwrap().1).unwrap();
        v.push((id, e.title.to_string(), e.origin));
    }
    v.sort_by_key(|e| e.0);
    v
}

fn except(s: &mut S, id: u32) -> Vec<Exception> {
    let mut b = vec![0; MAX_CONTENT];
    Event::decode(run(s.read(id, &mut b)).unwrap().1).unwrap().except.iter().collect()
}

const MOVED: &str = "BEGIN:VEVENT\nUID:abc123@google.com\nSUMMARY:Moved again\nDTSTART:20261218T160000Z\n\
    RECURRENCE-ID;TZID=America/New_York:20261217T093000\nEND:VEVENT\n";
const NONE: Counts = Counts { added: 0, updated: 0, same: 0, kept: 0, skipped: 0, early: 0 };

#[test]
fn twice_is_once() {
    let (mut flash, mut arena, mut env, mut scratch) = (formatted(64), small(), TestEnv::new(), Box::new(Scratch::NEW));
    let mut s = open(&mut flash, &mut arena).unwrap();
    let file = include_str!("../tests/data/other.ics");
    assert_eq!(read(&mut s, file), Counts { added: 5, skipped: 1, ..NONE });
    let first = events(&mut s);
    // The one without a name of its own cannot be known again.
    assert_eq!(read(&mut s, file), Counts { added: 1, same: 4, skipped: 1, ..NONE });
    assert_eq!(events(&mut s)[..5], first);
    let series = first.iter().find(|e| e.1 == "Stand-up call").unwrap().0;
    let moved = first.iter().find(|e| e.1.contains("(moved)")).unwrap();
    let day = Date::new(2026, 12, 17).unwrap().number();
    assert_eq!(moved.2, Some(Origin { event: series, day }));
    // The file has no dates, so the caller says what to do.
    let go = |s: &mut S, file: &str, doubt| import(s, file, doubt, 1_798_000_100).unwrap();
    assert_eq!(go(&mut s, MOVED, Doubt::Ask), (NONE, vec![Outcome::Ask(moved.0)]));
    assert_eq!(go(&mut s, MOVED, Doubt::KeepOurs).0, Counts { kept: 1, ..NONE });
    assert_eq!(events(&mut s)[..5], first);
    assert_eq!(go(&mut s, MOVED, Doubt::TakeTheirs), (Counts { updated: 1, ..NONE }, vec![Outcome::Updated(moved.0)]));
    assert_eq!(events(&mut s).iter().find(|e| e.0 == moved.0).unwrap().1, "Moved again");
    // Only the series, without its exceptions: the changed occurrence stays.
    let series_only = "BEGIN:VEVENT\nUID:abc123@google.com\nSUMMARY:Stand-up\nDTSTART:20261207T143000Z\n\
        RRULE:FREQ=WEEKLY\nEND:VEVENT\n";
    assert_eq!(go(&mut s, series_only, Doubt::TakeTheirs).0.updated, 1);
    assert_eq!(except(&mut s, series), [Exception { day, changed: true }]);
    // Called off: the event goes and the day stays empty.
    let off = MOVED.replace("SUMMARY:", "STATUS:CANCELLED\nSUMMARY:");
    assert_eq!(go(&mut s, &off, Doubt::KeepBoth).0, Counts { kept: 1, ..NONE });
    go(&mut s, &off, Doubt::TakeTheirs);
    assert!(events(&mut s).iter().all(|e| e.0 != moved.0));
    assert_eq!(except(&mut s, series), [Exception { day, changed: false }]);
    assert_eq!(go(&mut s, &off, Doubt::TakeTheirs).0, Counts { same: 1, ..NONE });
    // Deleting a changed occurrence here does the same.
    let one = Event { title: "x", start: Local::new(day + 8, 9, 0), ..Event::default() };
    let id = run(change_occurrence(&mut s, series, day + 7, &one, &mut scratch, &mut env)).unwrap();
    run(delete_event(&mut s, id, &mut scratch, &mut env)).unwrap();
    assert_eq!(except(&mut s, series).len(), 2);
    assert!(except(&mut s, series).iter().all(|e| !e.changed));
    // The whole series takes its changed occurrences along, however many.
    for i in 2..260 {
        run(change_occurrence(&mut s, series, day + 7 * i, &one, &mut scratch, &mut env)).unwrap();
    }
    let n = events(&mut s).len();
    run(delete_event(&mut s, series, &mut scratch, &mut env)).unwrap();
    assert_eq!(events(&mut s).len(), n - 259);
    let mut b = [0; BODY];
    assert_eq!(run(s.category_name(1, &mut b)).unwrap(), "Birthdays");
}

fn dated(title: &str, modified: &str) -> String {
    format!("BEGIN:VEVENT\nUID:d\nSUMMARY:{title}\nDTSTART:20261207T143000Z\nLAST-MODIFIED:{modified}\nEND:VEVENT\n")
}

/// The later change wins, whichever side made it.
#[test]
fn dates_decide() {
    let (mut flash, mut arena, mut env) = (formatted(64), small(), TestEnv::new());
    let mut s = open(&mut flash, &mut arena).unwrap();
    let at = |t: &str| crate::lines::utc_stamp(t).unwrap();
    let go = |s: &mut S, title: &str, modified: &str, now: &str| {
        import(s, &dated(title, modified), Doubt::Ask, at(now)).unwrap().1[0]
    };
    let Outcome::Added(id) = go(&mut s, "a", "20261201T090000Z", "20261201T120000Z") else { panic!() };
    // The file's own date is kept, not that of the import.
    assert_eq!(run(s.meta(id)).unwrap().modified, at("20261201T090000Z"));
    assert_eq!(go(&mut s, "a", "20261201T090000Z", "20261201T130000Z"), Outcome::Same(id));
    // Changed there before the first import, but exported only later.
    assert_eq!(go(&mut s, "b", "20261201T100000Z", "20261202T120000Z"), Outcome::Updated(id));
    // Changed here on the 3rd.
    let edit = |s: &mut S, env: &mut TestEnv, title: &str, when: &str| {
        env.0 = at(when);
        let mut b = [0; 200];
        let e = Event { title, start: Local::new(20_794, 14, 30), zone: Zone::Utc, uid: "d", ..Event::default() };
        run(s.put(id, Class::new(Kind::EVENT), e.encode(&mut b).unwrap(), env)).unwrap();
    };
    edit(&mut s, &mut env, "mine", "20261203T080000Z");
    assert_eq!(go(&mut s, "c", "20261202T090000Z", "20261204T120000Z"), Outcome::Kept(id));
    assert_eq!(events(&mut s)[0].1, "mine");
    assert_eq!(go(&mut s, "c", "20261203T090000Z", "20261204T120000Z"), Outcome::Updated(id));
    // A clock that runs ahead over there must not shield the record from now on.
    assert_eq!(go(&mut s, "future", "20300101T000000Z", "20261205T120000Z"), Outcome::Updated(id));
    edit(&mut s, &mut env, "mine again", "20261206T080000Z");
    assert_eq!(go(&mut s, "d", "20261206T070000Z", "20261207T120000Z"), Outcome::Kept(id));
    // Without a date nobody knows. Both are kept, but only once.
    let undated = dated("e", "").replace("LAST-MODIFIED:\n", "");
    let both = |s: &mut S| import(s, &undated, Doubt::KeepBoth, at("20261208T120000Z")).unwrap().1[0];
    assert!(matches!(both(&mut s), Outcome::Added(_)));
    assert!(matches!(both(&mut s), Outcome::Same(_)));
    assert_eq!(events(&mut s).iter().map(|e| &*e.1).collect::<Vec<_>>(), ["mine again", "e"]);
    // An occurrence deleted here stays deleted.
    let series = "BEGIN:VEVENT\nUID:s\nSUMMARY:s\nDTSTART:20261207T143000Z\nRRULE:FREQ=DAILY\n\
        LAST-MODIFIED:20261201T090000Z\nEND:VEVENT\n";
    let one = "BEGIN:VEVENT\nUID:s\nSUMMARY:one\nDTSTART:20261209T160000Z\nRECURRENCE-ID:20261209T143000Z\n\
        LAST-MODIFIED:20261201T100000Z\nEND:VEVENT\n";
    let now = at("20261208T120000Z");
    let Outcome::Added(id) = import(&mut s, series, Doubt::Ask, now).unwrap().1[0] else { panic!() };
    env.0 = now;
    run(remove_occurrence(&mut s, id, 20_796, &mut Box::new(Scratch::NEW), &mut env)).unwrap();
    assert_eq!(import(&mut s, one, Doubt::Ask, now).unwrap().1, [Outcome::Kept(id)]);
}

#[test]
fn ours_comes_back() {
    let (mut flash, mut arena, mut env) = (formatted(64), small(), TestEnv::new());
    let mut s = open(&mut flash, &mut arena).unwrap();
    let rule = Rule::parse("FREQ=DAILY;COUNT=3");
    let e = Event { title: "Mine", start: Local::new(20_000, 9, 0), rule, ..Event::default() };
    let mut b = [0; 500];
    let id = run(s.add(Class::new(Kind::EVENT), e.encode(&mut b).unwrap(), &mut env)).unwrap();
    let one = Event { title: "One", start: Local::new(20_001, 12, 0), ..Event::default() };
    let single = run(change_occurrence(&mut s, id, 20_001, &one, &mut Box::new(Scratch::NEW), &mut env)).unwrap();
    let export = |s: &mut S| {
        let mut file = String::new();
        let mut w = IcsWriter::begin(&mut file, here()).unwrap();
        let (mut b, mut c) = ([0; 500], [0; 500]);
        let (m, content) = run(s.read(id, &mut b)).unwrap();
        let e = Event::decode(content).unwrap();
        w.event(&mut file, &m, &e, "", None).unwrap();
        let (m, content) = run(s.read(single, &mut c)).unwrap();
        w.event(&mut file, &m, &Event::decode(content).unwrap(), "", Some((&e, id))).unwrap();
        w.end(&mut file).unwrap();
        file
    };
    let file = export(&mut s);
    assert_eq!(read(&mut s, &file), Counts { same: 2, ..NONE });
    let newer = file.replace("Mine", "Edited").replace("LAST-MODIFIED:2026", "LAST-MODIFIED:2027");
    assert_eq!(import(&mut s, &newer, Doubt::Ask, 1_900_000_000).unwrap().0, Counts { updated: 1, same: 1, ..NONE });
    let all = events(&mut s);
    assert_eq!((all[0].0, &*all[0].1, all[1].0, all.len()), (id, "Edited", single, 2));
    // Still ours: no foreign name has been stored.
    assert_eq!(Event::decode(run(s.read(id, &mut b)).unwrap().1).unwrap().uid, "");
    // In doubt about our own record the copy is known again too.
    let other = file.replace("Mine", "Other").replace("LAST-MODIFIED", "X-NOTHING");
    assert_eq!(read(&mut s, &other).added, 1);
    assert_eq!(read(&mut s, &other).added, 0);
}

/// Some files give a changed occurrence before its series.
#[test]
fn occurrence_before_its_series() {
    let (mut flash, mut arena) = (formatted(64), small());
    let mut s = open(&mut flash, &mut arena).unwrap();
    let series = "BEGIN:VEVENT\nUID:abc123@google.com\nSUMMARY:All\nDTSTART:20261207T143000Z\n\
        RRULE:FREQ=DAILY\nEND:VEVENT\n";
    let file = format!("{MOVED}{series}");
    assert_eq!(read(&mut s, &file), Counts { added: 2, early: 1, ..NONE });
    assert_eq!(read(&mut s, &file), Counts { added: 1, same: 1, ..NONE });
    let all = events(&mut s);
    assert_eq!(all.len(), 2, "{all:?}");
    assert_eq!(all.iter().find(|e| e.2.is_some()).unwrap().1, "Moved again");
    assert_eq!(read(&mut s, &file), Counts { same: 2, ..NONE });
}

#[test]
fn refused_before_the_first_record() {
    let (mut flash, mut arena, mut env) = (formatted(12), small(), TestEnv::new());
    let mut s = open(&mut flash, &mut arena).unwrap();
    let mut table = String::from("title,category,notes,uid\n");
    for i in 0..150 {
        table += &format!("Task {i},c{},{},u{i}\n", i % 7, "x".repeat(100));
    }
    let mut scratch = Box::new(Scratch::NEW);
    let mut names = vec![(0, 0); 300];
    let each = |f: &mut dyn FnMut(&crate::ics::ReadTask)| {
        let (mut a, mut b) = ([0; 500], [0; 500]);
        let mut r = csv::Reader::new(&mut a, &mut b);
        let mut rest = table.as_bytes();
        while !rest.is_empty() {
            let n = r.push(rest);
            rest = &rest[n..];
            if let Some(t) = r.item() {
                f(&t);
            }
        }
    };
    let mut estimate = Estimate::default();
    each(&mut |t| estimate.task(t, &mut scratch));
    assert_eq!((estimate.items, estimate.needed.records), (150, 157));
    let mut to = run(Importer::new(&mut s, &mut names, here(), Doubt::Ask)).unwrap();
    assert_eq!(to.fits(&s, &estimate), Ok(()));
    let before = s.room();
    each(&mut |t| {
        let c = run(category_for(&mut s, t.category, &mut env)).unwrap();
        run(to.task(&mut s, t, c, &mut scratch, &mut env)).unwrap();
    });
    // The estimate is right to the byte.
    let after = s.room();
    assert_eq!(before.bytes - after.bytes, estimate.needed.bytes);
    assert_eq!(before.records - after.records, estimate.needed.records);
    // Again under other names it does not fit, and the answer says by how much.
    let Err(Error::Full(missing)) = to.fits(&s, &estimate) else { panic!() };
    assert_eq!(missing.bytes, estimate.needed.bytes - after.bytes);
    let mut small = [(0, 0); 10];
    assert_eq!(run(Importer::new(&mut s, &mut small, here(), Doubt::Ask)).err(), Some(Error::Memory));
}

type Shape = BTreeMap<(String, Option<i32>), (Vec<Exception>, String)>;

/// What the calendar shows, without ids.
fn shape(s: &mut S) -> Shape {
    let mut b = vec![0; MAX_CONTENT];
    let mut v = BTreeMap::new();
    for (id, title, origin) in events(s) {
        if let Some(o) = origin {
            // A changed occurrence always belongs to a series that knows of it.
            let there = except(s, o.event).contains(&Exception { day: o.day, changed: true });
            assert!(there, "{title} is not known to its series");
        }
        let (m, c) = run(s.read(id, &mut b)).unwrap();
        let e = Event::decode(c).unwrap();
        let rest = format!("{:?}", (m.category, m.private, e.start, e.rule, e.notes, e.uid));
        let one = v.insert((title, origin.map(|o| o.day)), (e.except.iter().collect(), rest));
        assert!(one.is_none(), "a double");
    }
    v
}

/// Do something with the power cut at each step in turn; `check` gets the
/// store after the restart.
fn cut_everywhere(before: &Flash, act: impl Fn(&mut S) -> Result<(), Error>, mut check: impl FnMut(&mut S)) -> u32 {
    let mut arena = small();
    let mut whole = before.clone();
    act(&mut open(&mut whole, &mut arena).unwrap()).unwrap();
    let mut cuts = 0;
    for step in before.steps + 1..=whole.steps {
        for tear in TEARS {
            let mut f = before.clone();
            f.cut = Some((step, tear));
            if let Ok(mut s) = open(&mut f, &mut arena) {
                // Done, but for the wiping of old copies: that is known.
                assert!(act(&mut s).is_err() || s.remains() == Remains::Left);
            }
            f.power_on();
            check(&mut open(&mut f, &mut arena).unwrap());
            cuts += 1;
        }
    }
    cuts
}

/// Cut anywhere, a second import of the same file ends like one without a cut.
#[test]
fn power_cut_during_import() {
    let mut arena = small();
    // The entry without a name of its own would come twice.
    let file = include_str!("../tests/data/other.ics").replace("SUMMARY:Every hour", "UID:hours\r\nSUMMARY:Every hour");
    let newer = file
        .replace("SUMMARY:Stand-up call\r", "SUMMARY:Renamed\r")
        .replace("SUMMARY:Stand-up call (moved)", "SUMMARY:Stand-up call (moved)\r\nSTATUS:CANCELLED");
    let go = |s: &mut S, file: &str| import(s, file, Doubt::TakeTheirs, 1_798_000_000).map(drop);
    let (mut cuts, mut collected) = (0, 0);
    for start in 0..12 {
        // Few sectors, filled with other records, so that collecting is part of it.
        let mut empty = formatted(12);
        {
            let (mut s, mut env) = (open(&mut empty, &mut arena).unwrap(), TestEnv::new());
            let class = Class::new(Kind::NOTE);
            let ids: Vec<u32> = (0..85).map(|_| run(s.add(class, &[1; 300], &mut env)).unwrap()).collect();
            for i in 0..200 + start {
                run(s.put(ids[i % 85], class, &[i as u8; 300], &mut env)).unwrap();
            }
        }
        let mut first = empty.clone();
        {
            let mut s = open(&mut first, &mut arena).unwrap();
            go(&mut s, &file).unwrap();
            collected += s.usage().collected;
        }
        let want = shape(&mut open(&mut first, &mut arena).unwrap());
        assert_eq!(want.len(), 5);
        cuts += cut_everywhere(
            &empty,
            |s| go(s, &file),
            |s| {
                shape(s);
                go(s, &file).unwrap();
                assert_eq!(shape(s), want);
            },
        );
        // The same for an import that changes what is there.
        let mut second = first.clone();
        go(&mut open(&mut second, &mut arena).unwrap(), &newer).unwrap();
        let want = shape(&mut open(&mut second, &mut arena).unwrap());
        assert_eq!(want.len(), 4);
        cuts += cut_everywhere(
            &first,
            |s| go(s, &newer),
            |s| {
                go(s, &newer).unwrap();
                assert_eq!(shape(s), want);
            },
        );
    }
    println!("{cuts} cuts, {collected} sectors collected");
    assert!(cuts > 1000 && collected > 3, "{cuts} {collected}");
}

/// A series goes with all its changed occurrences or not at all.
#[test]
fn power_cut_during_delete_event() {
    let mut arena = small();
    for private in [false, true] {
        let mut flash = formatted(12);
        let mut ids = Vec::new();
        {
            let (mut s, mut env, mut scratch) =
                (open(&mut flash, &mut arena).unwrap(), TestEnv::new(), Box::new(Scratch::NEW));
            let mut b = [0; 500];
            let rule = Rule::parse("FREQ=DAILY");
            let e = Event { title: "All", start: Local::new(20_000, 9, 0), rule, ..Event::default() };
            let class = Class { private, ..Class::new(Kind::EVENT) };
            let content = e.encode(&mut b).unwrap().to_vec();
            ids.push(run(s.add(class, &content, &mut env)).unwrap());
            for i in 1..12 {
                let title = format!("{i} {}", "x".repeat(50 * i as usize));
                let one = Event { title: &title, start: Local::new(20_000 + i, 12, 0), ..Event::default() };
                ids.push(run(change_occurrence(&mut s, ids[0], 20_000 + i, &one, &mut scratch, &mut env)).unwrap());
            }
            // Another series that must stay.
            run(s.add(class, &content, &mut env)).unwrap();
        }
        let delete = |s: &mut S, id| run(delete_event(s, id, &mut Box::new(Scratch::NEW), &mut TestEnv::new()));
        let mut seen = [0; 2];
        let cuts = cut_everywhere(
            &flash,
            |s| delete(s, ids[0]),
            |s| {
                let n = events(s).len();
                assert!(n == 13 || n == 1, "{n} events left");
                seen[usize::from(n == 1)] += 1;
                if n == 13 {
                    delete(s, ids[0]).unwrap();
                }
                assert_eq!(events(s).len(), 1);
                // The list of what to delete is done with: later edits are safe.
                run(s.add(Class::new(Kind::NOTE), b"\x01", &mut TestEnv::new())).unwrap();
            },
        );
        println!("{cuts} cuts, {seen:?} before and after");
        assert!(seen[0] > 0 && seen[1] > 20);
        // One occurrence: there or gone, and deleting it again always ends well.
        let cuts = cut_everywhere(
            &flash,
            |s| delete(s, ids[3]),
            |s| {
                let there = s.slot(ids[3]).is_ok();
                let known = except(s, ids[0]).contains(&Exception { day: 20_003, changed: true });
                assert!(there || !known);
                if there {
                    delete(s, ids[3]).unwrap();
                }
                assert!(except(s, ids[0]).contains(&Exception { day: 20_003, changed: false }));
                assert_eq!(events(s).len(), 12);
            },
        );
        assert!(cuts > 10);
    }
}

/// A series becomes two at once or stays one.
#[test]
fn power_cut_during_split_series() {
    let mut arena = small();
    let mut flash = formatted(12);
    let mut id = 0;
    {
        let (mut s, mut env) = (open(&mut flash, &mut arena).unwrap(), TestEnv::new());
        let mut b = [0; 500];
        let rule = Rule::parse("FREQ=DAILY;COUNT=9");
        let e = Event { title: "All", start: Local::new(20_000, 9, 0), rule, ..Event::default() };
        for _ in 0..3 {
            id = run(s.add(Class::new(Kind::EVENT), e.encode(&mut b).unwrap(), &mut env)).unwrap();
        }
    }
    let split = |s: &mut S| run(split_series(s, id, 20_004, &mut Box::new(Scratch::NEW), &mut TestEnv::new()));
    let ends = |s: &mut S| {
        let mut b = [0; 500];
        let mut all: Vec<_> = events(s)
            .iter()
            .map(|(id, ..)| {
                let e = Event::decode(run(s.read(*id, &mut b)).unwrap().1).unwrap();
                (e.start.day - 20_000, e.rule.unwrap().end)
            })
            .collect();
        all.sort_by_key(|(day, end)| (*day, *end != End::Count(4)));
        all
    };
    let mut seen = [0; 2];
    let cuts = cut_everywhere(
        &flash,
        |s| split(s).map(drop),
        |s| {
            let now = ends(s);
            seen[usize::from(now.len() == 4)] += 1;
            if now.len() == 3 {
                assert!(now.iter().all(|e| *e == (0, End::Count(9))), "{now:?}");
                split(s).unwrap();
            }
            let nine = (0, End::Count(9));
            assert_eq!(ends(s), [(0, End::Count(4)), nine, nine, (4, End::Count(5))]);
        },
    );
    println!("{cuts} cuts, {seen:?} before and after");
    assert!(seen[0] > 5 && seen[1] > 0);
}

/// Into the trash and back, cut anywhere: a repeating event goes and comes
/// with all its changed occurrences or not at all.
#[test]
fn power_cut_with_the_trash() {
    let mut arena = small();
    let mut flash = formatted(12);
    let mut ids = Vec::new();
    {
        let (mut s, mut env, mut scratch) =
            (open(&mut flash, &mut arena).unwrap(), TestEnv::new(), Box::new(Scratch::NEW));
        let mut b = [0; 500];
        let rule = Rule::parse("FREQ=DAILY");
        let e = Event { title: "All", start: Local::new(20_000, 9, 0), rule, ..Event::default() };
        ids.push(run(s.add(Class::new(Kind::EVENT), e.encode(&mut b).unwrap(), &mut env)).unwrap());
        for i in 1..8 {
            let title = format!("{i}");
            let one = Event { title: &title, start: Local::new(20_000 + i, 12, 0), ..Event::default() };
            ids.push(run(change_occurrence(&mut s, ids[0], 20_000 + i, &one, &mut scratch, &mut env)).unwrap());
        }
    }
    let env = TestEnv::new;
    let trash = |s: &mut S, id| run(trash_event(s, id, &mut Box::new(Scratch::NEW), &mut env()));
    let restore = |s: &mut S, id| run(restore_event(s, id, &mut Box::new(Scratch::NEW), &mut env()));
    let whole = shape(&mut open(&mut flash, &mut arena).unwrap());
    assert_eq!(whole.len(), 8);
    let mut seen = [0; 2];
    let mut either = |s: &mut S, id| {
        let n = events(s).len();
        assert!((n, s.trash_size().records) == (8, 0) || (n, s.trash_size().records) == (0, 8), "{n} events");
        seen[usize::from(n == 0)] += 1;
        if n == 8 {
            trash(s, id).unwrap();
        }
        restore(s, id).unwrap();
        assert!(shape(s) == whole && s.trash_size().records == 0);
    };
    let mut cuts = cut_everywhere(&flash, |s| trash(s, ids[0]), |s| either(s, ids[0]));
    let mut gone = flash.clone();
    trash(&mut open(&mut gone, &mut arena).unwrap(), ids[0]).unwrap();
    cuts += cut_everywhere(&gone, |s| restore(s, ids[0]), |s| either(s, ids[0]));
    assert!(seen[0] > 20 && seen[1] > 20, "{seen:?}");
    // One changed occurrence: out of its series, and back into it.
    let one = |s: &mut S| {
        let there = s.slot(ids[3]).is_ok();
        let known = except(s, ids[0]).contains(&Exception { day: 20_003, changed: true });
        if there {
            trash(s, ids[3]).unwrap();
        } else {
            assert!(!known || s.trashed(ids[3]).is_ok());
        }
        assert!(except(s, ids[0]).contains(&Exception { day: 20_003, changed: false }) || known);
        assert_eq!(events(s).len(), 7);
        restore(s, ids[3]).unwrap();
        assert!(shape(s) == whole);
    };
    cuts += cut_everywhere(&flash, |s| trash(s, ids[3]), one);
    let mut gone = flash.clone();
    trash(&mut open(&mut gone, &mut arena).unwrap(), ids[3]).unwrap();
    cuts += cut_everywhere(&gone, |s| restore(s, ids[3]), one);
    println!("{cuts} cuts, {seen:?} before and after");
    // Its series is gone for good: it comes back alone.
    let mut s = open(&mut gone, &mut arena).unwrap();
    run(delete_event(&mut s, ids[0], &mut Box::new(Scratch::NEW), &mut env())).unwrap();
    restore(&mut s, ids[3]).unwrap();
    assert_eq!(events(&mut s).len(), 1);
}

/// A file in which every entry has the same name took a time that grew with
/// the third power of its length. All that differ come in, once.
#[test]
fn one_name_for_everything() {
    let entry = |i: usize, title: &str| {
        format!(
            "BEGIN:VEVENT\r\nUID:same\r\nDTSTART:20261224T{:02}{:02}00Z\r\nSUMMARY:{title}\r\nEND:VEVENT\r\n",
            i / 60,
            i % 60
        )
    };
    let file = |f: &dyn Fn(usize) -> String| {
        format!("BEGIN:VCALENDAR\r\n{}END:VCALENDAR\r\n", (0..400).map(f).collect::<String>())
    };
    let (mut flash, mut arena) = (formatted(64), small());
    let mut s = open(&mut flash, &mut arena).unwrap();
    let titles = file(&|i| entry(i, &format!("Event {i}")));
    assert_eq!(read(&mut s, &titles).added, 400);
    let before = s.flash().reads;
    assert_eq!(read(&mut s, &titles).same, 400);
    let reads = s.flash().reads - before;
    assert!(reads < 400 * 40, "{reads} reads");

    // With one title too, nobody can tell them apart: a few, and it says so.
    let (mut flash, mut arena) = (formatted(64), small());
    let mut s = open(&mut flash, &mut arena).unwrap();
    let alike = file(&|i| entry(i, "Event"));
    let c = read(&mut s, &alike);
    assert_eq!((c.added + c.skipped, c.added >= 8 && c.added < 30), (400, true), "{c:?}");
    let again = read(&mut s, &alike);
    assert_eq!((again.added, again.same), (0, c.added));
}

/// A program that drops the CLASS line does not make a private entry public;
/// a file that says so does.
#[test]
fn a_lost_line_makes_nothing_public() {
    let file = |class: &str, title: &str, time: u32| {
        format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:p@x\r\nDTSTART:20261224T100000Z\r\nSUMMARY:{title}\r\n\
             LAST-MODIFIED:20270{time}01T000000Z\r\n{class}END:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    };
    let (mut flash, mut arena) = (formatted(16), small());
    let mut s = open(&mut flash, &mut arena).unwrap();
    let private = |s: &mut S| {
        let id = events(s)[0].0;
        run(s.meta(id)).unwrap().private
    };
    assert_eq!(
        import(&mut s, &file("CLASS:PRIVATE\r\n", "One", 1), Doubt::TakeTheirs, 1_810_000_000).unwrap().0.added,
        1
    );
    let r = import(&mut s, &file("", "Two", 2), Doubt::TakeTheirs, 1_820_000_000).unwrap().0;
    assert_eq!((r.updated, private(&mut s)), (1, true));
    assert_eq!(import(&mut s, &file("", "Two", 3), Doubt::TakeTheirs, 1_820_000_000).unwrap().0.same, 1);
    let r = import(&mut s, &file("CLASS:PUBLIC\r\n", "Two", 4), Doubt::TakeTheirs, 1_830_000_000).unwrap().0;
    assert_eq!((r.updated, private(&mut s)), (1, false));
    // Two lines that contradict each other.
    for (i, class) in ["CLASS:PRIVATE\r\nCLASS:PUBLIC\r\n", "CLASS:PUBLIC\r\nCLASS:PRIVATE\r\n"].iter().enumerate() {
        let r = import(&mut s, &file(class, &format!("{i}"), 5 + i as u32), Doubt::TakeTheirs, 1_840_000_000).unwrap();
        assert_eq!((r.0.updated, private(&mut s)), (1, true), "{class}");
        let id = events(&mut s)[0].0;
        let (_, content) = run(s.read(id, &mut [0; 500])).map(|(m, c)| (m, c.to_vec())).unwrap();
        run(s.put(id, Class::new(Kind::EVENT), &content, &mut TestEnv::new())).unwrap();
    }
}

/// One day of a repeating event that is private is private too, and a private
/// day of an open one stays so.
#[test]
fn a_changed_day_opens_nothing() {
    let file = |series: &str, day: &str, title: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:p@x\r\nDTSTART:20261224T100000Z\r\nRRULE:FREQ=DAILY\r\n\
             SUMMARY:All\r\n{series}END:VEVENT\r\nBEGIN:VEVENT\r\nUID:p@x\r\nRECURRENCE-ID:20261226T100000Z\r\n\
             DTSTART:20261226T120000Z\r\nSUMMARY:{title}\r\n{day}END:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    };
    const PRIVATE: &str = "CLASS:PRIVATE\r\n";
    for (series, day, want) in [("", "", 0), (PRIVATE, "", 2), ("", PRIVATE, 1), (PRIVATE, "CLASS:PUBLIC\r\n", 2)] {
        let (mut flash, mut arena) = (formatted(16), small());
        let mut s = open(&mut flash, &mut arena).unwrap();
        for title in ["Day", "Day", "Other"] {
            import(&mut s, &file(series, day, title), Doubt::TakeTheirs, 1_810_000_000).unwrap();
            let all = events(&mut s);
            let private = all.iter().filter(|e| run(s.meta(e.0)).unwrap().private).count();
            assert_eq!((all.len(), private), (2, want), "{series}{day}{title}");
        }
        // Public here, private in the file.
        let day_id = events(&mut s).iter().find(|e| e.2.is_some()).unwrap().0;
        import(&mut s, &file(series, PRIVATE, "Other"), Doubt::TakeTheirs, 1_810_000_000).unwrap();
        assert!(run(s.meta(day_id)).unwrap().private, "{series}{day}");
        // Kept beside the one that is here.
        import(&mut s, &file(series, PRIVATE, "Third"), Doubt::KeepBoth, 1_810_000_000).unwrap();
        let third = events(&mut s).into_iter().find(|e| e.1 == "Third").unwrap().0;
        assert!(run(s.meta(third)).unwrap().private, "{series}{day}");
    }
}

/// A changed day may stand before its repeating event. Until that says that it
/// is public, nobody knows whether the day is.
#[test]
fn a_day_before_its_series() {
    const PRIVATE: &str = "CLASS:PRIVATE\r\n";
    const PUBLIC: &str = "CLASS:PUBLIC\r\n";
    let series = |uid: &str, class: &str| {
        format!(
            "BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:20261224T100000Z\r\nRRULE:FREQ=DAILY\r\nSUMMARY:All\r\n\
             {class}END:VEVENT\r\n"
        )
    };
    let day = |uid: &str, n: usize, class: &str| {
        format!(
            "BEGIN:VEVENT\r\nUID:{uid}\r\nRECURRENCE-ID:202612{n}T100000Z\r\nDTSTART:202612{n}T120000Z\r\n\
             LAST-MODIFIED:20260101T000000Z\r\nSUMMARY:Day {n}\r\n{class}END:VEVENT\r\n"
        )
    };
    let calendar = |all: &str| format!("BEGIN:VCALENDAR\r\n{all}END:VCALENDAR\r\n");
    let class_of = |s: &mut S, title: &str| {
        let id = events(s).into_iter().find(|e| e.1 == title).unwrap().0;
        let m = run(s.meta(id)).unwrap();
        (m.private, m.modified)
    };
    let written = 1_767_225_600;
    for (of_series, of_day, alone, after) in [
        ("", "", true, false),
        (PUBLIC, "", true, false),
        (PRIVATE, "", true, true),
        ("", PRIVATE, true, true),
        ("", PUBLIC, false, false),
        // As by the other order.
        (PRIVATE, PUBLIC, false, true),
    ] {
        let days = |s: &mut S| (25..=31).map(|n| class_of(s, &format!("Day {n}"))).collect::<Vec<_>>();
        let early: String = (25..=31).map(|n| day("p@x", n, of_day)).collect();
        // Another one waits for longer.
        let early = early + &day("q@x", 20, "");
        let (mut flash, mut arena) = (formatted(16), small());
        let mut s = open(&mut flash, &mut arena).unwrap();
        assert_eq!(read(&mut s, &calendar(&early)).early, 8);
        assert_eq!(days(&mut s), [(alone, written); 7], "{of_series}{of_day}");

        let (mut flash, mut arena) = (formatted(16), small());
        let mut s = open(&mut flash, &mut arena).unwrap();
        let all = calendar(&(early + &series("r@x", "") + &series("p@x", of_series)));
        assert_eq!(read(&mut s, &all).early, 8);
        let once = if (of_series, of_day) == (PRIVATE, PUBLIC) { false } else { after };
        assert_eq!(days(&mut s), [(once, written); 7], "{of_series}{of_day}");
        assert!(class_of(&mut s, "Day 20").0);
        // The second time they find their places.
        read(&mut s, &all);
        assert_eq!(days(&mut s), [(after, written); 7], "{of_series}{of_day}");
        assert_eq!(events(&mut s).iter().filter(|e| e.2.is_some()).count(), 7);
    }
}

/// A file with very many of them is not slow by that, and a full table is an
/// error and no endless search.
#[test]
fn many_days_before_their_series() {
    let day = |n: usize| {
        let (month, day) = (1 + n / 28, 1 + n % 28);
        format!(
            "BEGIN:VEVENT\r\nUID:p@x\r\nRECURRENCE-ID:2027{month:02}{day:02}T100000Z\r\n\
             DTSTART:2027{month:02}{day:02}T120000Z\r\nSUMMARY:{n}\r\nEND:VEVENT\r\n"
        )
    };
    let all: String = (0..150).map(day).collect();
    let series = "BEGIN:VEVENT\r\nUID:p@x\r\nDTSTART:20270101T100000Z\r\nRRULE:FREQ=DAILY\r\nEND:VEVENT\r\n";
    let (mut flash, mut arena) = (formatted(40), small());
    let mut s = open(&mut flash, &mut arena).unwrap();
    read(&mut s, &format!("BEGIN:VCALENDAR\r\n{all}{series}END:VCALENDAR\r\n"));
    let ids: Vec<u32> = events(&mut s).iter().map(|e| e.0).collect();
    assert_eq!(ids.len(), 151);
    assert!(ids.iter().all(|id| !run(s.meta(*id)).unwrap().private));
    let (mut flash, mut arena) = (formatted(40), small());
    let mut s = open(&mut flash, &mut arena).unwrap();
    let more: String = (150..300).map(day).collect();
    let r = import(&mut s, &format!("BEGIN:VCALENDAR\r\n{all}{more}END:VCALENDAR\r\n"), Doubt::KeepBoth, 1);
    assert_eq!(r.err(), Some(Error::Memory));
}

/// A day that was changed anew while its old version lay in the trash.
#[test]
fn two_versions_of_a_day() {
    let (mut flash, mut arena) = (formatted(16), small());
    let mut s = open(&mut flash, &mut arena).unwrap();
    let (mut env, mut scratch, mut b) = (TestEnv::new(), Box::new(Scratch::NEW), [0; 500]);
    let rule = Rule::parse("FREQ=DAILY");
    let e = Event { title: "All", start: Local::new(20_000, 9, 0), rule, uid: "all@x", ..Event::default() };
    let series = run(s.add(Class::new(Kind::EVENT), e.encode(&mut b).unwrap(), &mut env)).unwrap();
    let mut change = |s: &mut S, title: &str| {
        let one = Event { title, start: Local::new(20_003, 12, 0), ..Event::default() };
        run(change_occurrence(s, series, 20_003, &one, &mut scratch, &mut env)).unwrap()
    };
    let old = change(&mut s, "Old");
    let mut scratch = Box::new(Scratch::NEW);
    let mut env = TestEnv::new();
    run(trash_event(&mut s, old, &mut scratch, &mut env)).unwrap();
    let new = change(&mut s, "New");
    run(restore_event(&mut s, old, &mut scratch, &mut env)).unwrap();
    let all = events(&mut s);
    let of = |id| all.iter().find(|e| e.0 == id).unwrap().clone();
    assert_eq!((of(old).1, of(old).2), ("Old".into(), None));
    assert_eq!(of(new).2, Some(Origin { event: series, day: 20_003 }));
    assert_eq!((s.trash_size().records, uid_of(Kind::EVENT, run(s.read(old, &mut b)).unwrap().1)), (0, None));
    assert_eq!(except(&mut s, series), [Exception { day: 20_003, changed: true }]);
}

/// Names from outside cannot write lines into the owner's files.
#[test]
fn names_stay_on_their_line() {
    const EVIL: &str = "a\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nX;y,z\\\"\u{b}\u{85}\nuid: q";
    let meta = |kind| Meta {
        id: 0x0100_0001,
        kind,
        category: 0,
        private: false,
        deleted: false,
        trashed: None,
        was_open: false,
        change: 1,
        modified: 1_800_000_000,
    };
    let mut ics = String::new();
    let mut w = IcsWriter::begin(&mut ics, here()).unwrap();
    let e = Event { uid: EVIL, title: "t", start: Local::new(20_800, 1, 0), ..Event::default() };
    w.event(&mut ics, &meta(Kind::EVENT), &e, EVIL, None).unwrap();
    w.task(&mut ics, &meta(Kind::TASK), &Task { uid: EVIL, title: "t", ..Task::default() }, EVIL).unwrap();
    w.end(&mut ics).unwrap();
    let mut vcf = String::new();
    let c = Contact { uid: EVIL, family: "f", ..Contact::default() };
    crate::vcard::write(&mut vcf, crate::vcard::Version::V3, &meta(Kind::CONTACT), &c, EVIL).unwrap();
    let mut md = String::new();
    crate::notes::write(&mut md, &meta(Kind::NOTE), "text", EVIL, EVIL).unwrap();
    let mut table = String::new();
    csv::write(&mut table, &meta(Kind::TASK), &Task { uid: "a\",b\r\"", title: "t", ..Task::default() }, "").unwrap();

    let begins = |t: &str| t.split(['\n', '\r', '\u{b}', '\u{85}']).filter(|l| l.starts_with("BEGIN:VEVENT")).count();
    assert_eq!((begins(&ics), begins(&vcf)), (1, 0), "{ics}{vcf}");
    assert_eq!(md, "---\ncategory: a\nuid: a\nmodified: 20270115T080000Z\n---\ntext");
    assert!(table.contains(",\"a\"\",b\"\"\",") && table.matches('\r').count() == 1, "{table}");
    // And they come back as they were, but for what no line can hold.
    let mut uids = Vec::new();
    items(&ics, |i| {
        uids.push(match i {
            Item::Event(e) => e.event.uid.to_owned(),
            Item::Task(t) => t.task.uid.to_owned(),
        });
        Ok(())
    })
    .unwrap();
    let kept: String = EVIL.chars().filter(|c| !c.is_control() || *c == '\n').collect();
    assert_eq!(uids, [kept.clone(), kept]);
}

/// The old version of a changed day is private again if its repeating event is,
/// whatever the day itself says by now.
#[test]
fn an_old_day_follows_its_event() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Then {
        Open,
        Closed,
        Trashed,
        Gone,
    }
    for then in [Then::Open, Then::Closed, Then::Trashed, Then::Gone] {
        for text in ["short", &"long ".repeat(2000)] {
            let (mut flash, mut arena, mut env) = (formatted(40), small(), TestEnv::new());
            let mut s = open(&mut flash, &mut arena).unwrap();
            let (mut b, mut scratch) = (vec![0; MAX_CONTENT], Box::new(Scratch::NEW));
            let rule = Rule::parse("FREQ=DAILY");
            let e = Event { title: "All", start: Local::new(20_000, 9, 0), rule, ..Event::default() };
            let class = Class::new(Kind::EVENT);
            let series = run(s.add(class, e.encode(&mut b).unwrap(), &mut env)).unwrap();
            let one = Event { title: "One", start: Local::new(20_003, 12, 0), notes: text, ..Event::default() };
            let day = run(change_occurrence(&mut s, series, 20_003, &one, &mut scratch, &mut env)).unwrap();
            let origin = Some(Origin { event: series, day: 20_003 });
            let new = Event { title: "New", origin, ..one };
            run(s.replace(day, class, new.encode(&mut b).unwrap(), true, 0, &mut env)).unwrap();
            let copy = (0..).map_while(|i| s.nth(i)).find(|e| e.trashed).unwrap().id;
            if then != Then::Open {
                let content = run(s.read(series, &mut b)).unwrap().1.to_vec();
                run(s.put(series, Class { private: true, ..class }, &content, &mut env)).unwrap();
            }
            match then {
                Then::Trashed => run(s.trash(series, &[], &mut env)).unwrap(),
                Then::Gone => run(s.delete(series, &mut env)).unwrap(),
                _ => {}
            }
            let private = then != Then::Open;
            assert_eq!(run(s.comes_back_private(copy)), Ok(private), "{then:?}");
            run(restore_event(&mut s, copy, &mut scratch, &mut env)).unwrap();
            assert!(!run(s.meta(day)).unwrap().private);
            let old = (0..).map_while(|i| s.nth(i)).filter(|e| e.record && !e.deleted && e.kind == Kind::EVENT);
            let old: Vec<_> = old.map(|e| e.id).filter(|id| ![day, series].contains(id)).collect();
            let [old] = old[..] else { panic!("{then:?} {old:?}") };
            let (m, content) = run(s.read(old, &mut b)).unwrap();
            assert_eq!((m.private, Event::decode(content).unwrap().title), (private, "One"), "{then:?}");
        }
    }
}

const MARK: u64 = 0x1234;

/// A file of any device, read with pauses: after each few bytes the readers and
/// the importer are without their memory.
fn import_any(s: &mut S, file: &str, dry: bool) -> Counts {
    let (mut table, mut a, mut b) = (vec![(0, 0); 500], vec![0; 9000], vec![0; 9000]);
    let (mut scratch, mut env) = (Box::new(Scratch::NEW), TestEnv::new());
    env.0 = 1_798_000_000;
    let mut to = Importer::begin(&mut table, here(), Doubt::default(), MARK);
    let mut seq = 0;
    while run(to.scan(s, &mut seq)).unwrap() {}
    to.dry = dry;
    let mut to = to.with(&mut []);
    let mut r = Reader::new(&mut [], &mut [], here());
    for piece in file.as_bytes().chunks(37).map(Some).chain([None]) {
        let mut rest = piece.unwrap_or(&[]);
        loop {
            let mut reader = r.with(&mut a, &mut b);
            rest = &rest[reader.push(rest)..];
            if piece.is_none() {
                reader.end();
            }
            let mut store = to.with(&mut table);
            if let Some(Item::Event(e)) = reader.item() {
                let c = if dry {
                    run(known_category(s, Kind::EVENT, e.category)).unwrap().unwrap_or(u8::MAX)
                } else {
                    run(category_for_kind(s, Kind::EVENT, e.category, &mut env)).unwrap()
                };
                run(store.event(s, &e, c, &mut scratch, &mut env)).unwrap();
            }
            (to, r) = (store.with(&mut []), reader.with(&mut [], &mut []));
            if rest.is_empty() {
                break;
            }
        }
    }
    to.counts
}

/// Also the entry without a name, and looking changes nothing.
#[test]
fn a_file_from_anywhere_comes_once() {
    let (mut flash, mut arena) = (formatted(64), small());
    let mut s = open(&mut flash, &mut arena).unwrap();
    let file = include_str!("../tests/data/other.ics");
    let want = Counts { added: 5, skipped: 1, ..NONE };
    for _ in 0..2 {
        assert_eq!(Counts { early: 0, ..import_any(&mut s, file, true) }, want);
        assert_eq!(events(&mut s), []);
    }
    assert_eq!(import_any(&mut s, file, false), want);
    let first = events(&mut s);
    for dry in [true, false] {
        assert_eq!(import_any(&mut s, file, dry), Counts { same: 5, skipped: 1, ..NONE });
        assert_eq!(events(&mut s), first);
    }
}

/// What another device calls its entry number 1000001 is not ours of that
/// number, and what we have written ourselves is.
#[test]
fn names_of_another_device_hit_nothing_here() {
    let (mut flash, mut arena, mut env) = (formatted(64), small(), TestEnv::new());
    let mut s = open(&mut flash, &mut arena).unwrap();
    let mut b = vec![0; MAX_CONTENT];
    let start = Local { day: 20_800, secs: 3600 };
    let content = Event { title: "Dentist", start, length: 3600, ..Event::default() }.encode(&mut b).unwrap().to_vec();
    env.0 = 1_700_000_000;
    let id = run(s.add(Class::new(Kind::EVENT), &content, &mut env)).unwrap();
    let file = |uid: &str| {
        format!(
            "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:{uid}\nLAST-MODIFIED:20260101T000000Z\nSUMMARY:Party\n\
             DTSTART:20261218T160000\nEND:VEVENT\nBEGIN:VEVENT\nUID:{uid}\nSUMMARY:Party, later\n\
             RECURRENCE-ID:20261214T010000\nDTSTART:20261219T160000\nSTATUS:CANCELLED\nEND:VEVENT\nEND:VCALENDAR\n"
        )
    };
    let names = [format!("{id:08x}@handos"), name_with_mark(id, MARK + 1).to_string(), format!("{id:08x}.1234@handos")];
    for (n, uid) in names.iter().enumerate() {
        import_any(&mut s, &file(uid), false);
        let all = events(&mut s);
        assert_eq!((all.len(), &*all[0].1), (n + 2, "Dentist"), "{uid}");
        assert_eq!(run(s.read(id, &mut b)).unwrap().1, content, "{uid}");
    }
    // The dry run says so before.
    let own = file(&name_with_mark(id, MARK));
    let own = own.split_once("END:VEVENT").unwrap().0.to_owned() + "END:VEVENT\nEND:VCALENDAR\n";
    assert_eq!(import_any(&mut s, &own, true).updated, 1);
    assert_eq!(events(&mut s)[0].1, "Dentist");
    assert_eq!(import_any(&mut s, &own, false).updated, 1);
    let all = events(&mut s);
    assert_eq!((all.len(), &*all[0].1), (names.len() + 1, "Party"));
}

#[test]
fn contacts_and_notes_too() {
    let (mut flash, mut arena) = (formatted(64), small());
    let mut s = open(&mut flash, &mut arena).unwrap();
    // The name and the text of it, and when it was changed in the other program.
    let mut read = |person: &str, text: &str, modified: u32| {
        let mut table = vec![(0, 0); 100];
        let (mut scratch, mut env) = (Box::new(Scratch::NEW), TestEnv::new());
        let card = format!(
            "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:one@example\r\nFN:{person}\r\nN:;{person};;;\r\nTEL:+49 30 1\r\nREV:{}\r\nEND:VCARD\r\n",
            if modified == 1_798_000_000 { "20261223T042640Z" } else { "20261223T042820Z" }
        );
        let mut to = run(Importer::new(&mut s, &mut table, here(), Doubt::Ask)).unwrap();
        let (mut a, mut b) = (vec![0; 9000], vec![0; 9000]);
        let mut r = crate::vcard::Reader::new(&mut a, &mut b);
        assert_eq!(r.push(card.as_bytes()), card.len());
        r.end();
        let c = r.item().unwrap();
        assert_eq!(c.modified, Some(modified));
        let first = run(to.contact(&mut s, &c, 0, &mut scratch, &mut env)).unwrap();
        let note = crate::notes::ReadNote {
            text,
            category: "",
            private: false,
            public: false,
            uid: "two@example",
            modified: Some(modified),
        };
        let second = run(to.note(&mut s, &note, 0, &mut scratch, &mut env)).unwrap();
        let of = |o| match o {
            Outcome::Added(id) | Outcome::Updated(id) | Outcome::Same(id) | Outcome::Kept(id) => id,
            o => panic!("{o:?}"),
        };
        let mut b = vec![0; MAX_CONTENT];
        let name = Contact::decode(run(s.read(of(first), &mut b)).unwrap().1).unwrap().given.to_string();
        let kept = Note::decode(run(s.read(of(second), &mut b)).unwrap().1).unwrap().text.to_string();
        (first, second, name, kept)
    };
    let (Outcome::Added(c), Outcome::Added(n), name, text) = read("Ada", "Milk", 1_798_000_000) else { panic!() };
    assert_eq!((&*name, &*text), ("Ada", "Milk"));
    let all = |a, b, name: &str, text: &str| (a, b, name.to_string(), text.to_string());
    assert_eq!(read("Ada", "Milk", 1_798_000_000), all(Outcome::Same(c), Outcome::Same(n), "Ada", "Milk"));
    assert_eq!(read("Ada L.", "Tea", 1_798_000_100), all(Outcome::Updated(c), Outcome::Updated(n), "Ada L.", "Tea"));
    // A file that is older takes nothing back.
    assert_eq!(read("Ada", "Milk", 1_798_000_000), all(Outcome::Kept(c), Outcome::Kept(n), "Ada L.", "Tea"));
}
