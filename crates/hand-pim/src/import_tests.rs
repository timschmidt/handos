//! Files into the store, again and again, without doubles.

use crate::calendar::*;
use crate::ics::{IcsWriter, Item, Reader};
use crate::import::*;
use crate::record::*;
use crate::rule::Rule;
use crate::store::*;
use crate::testing::*;
use crate::time::{Date, Local};
use crate::zone::{Zone, ZoneRule};

type S<'m> = Store<'m, Flash>;

fn here() -> ZoneRule {
    Zone::by_name("Europe/Berlin").unwrap().rule(&ZoneRule::UTC)
}

fn store(arena: &mut Small) -> S<'_> {
    let mut f = Flash::new(64);
    run(S::format(&mut f, &mut Box::new(Work::NEW))).unwrap();
    let mut s = run(Store::mount(f, arena.memory(), 1)).unwrap().0;
    // The file has private events; without the key the import would stop there.
    run(s.unlock(&[5; 32], &mut TestEnv::new())).unwrap();
    s
}

fn read(s: &mut S, file: &str) -> Counts {
    let (mut a, mut b, mut table) = (vec![0; 9000], vec![0; 9000], vec![(0, 0); 500]);
    let (mut scratch, mut env) = (Box::new(Scratch::NEW), TestEnv::new());
    let mut to = run(Importer::new(s, &mut table, here())).unwrap();
    let mut r = Reader::new(&mut a, &mut b, here());
    let mut rest = file.as_bytes();
    loop {
        let n = r.push(rest);
        rest = &rest[n..];
        if rest.is_empty() {
            r.end();
        }
        while let Some(i) = r.item() {
            match i {
                Item::Event(e) => {
                    let c = run(category_for(s, e.category, &mut env)).unwrap();
                    run(to.event(s, &e, c, &mut scratch, &mut env)).unwrap()
                }
                Item::Task(t) => run(to.task(s, &t, 0, &mut scratch, &mut env)).unwrap(),
            }
        }
        if rest.is_empty() {
            return to.counts;
        }
    }
}

fn titles(s: &mut S) -> Vec<(u32, String, Option<Origin>)> {
    let mut b = vec![0; MAX_CONTENT];
    let ids: Vec<u32> = (0..)
        .map_while(|i| s.nth(i))
        .filter(|e| e.record && !e.deleted && e.kind == Kind::EVENT)
        .map(|e| e.id)
        .collect();
    let mut v = Vec::new();
    for id in ids {
        let e = Event::decode(run(s.read(id, &mut b)).unwrap().1).unwrap();
        v.push((id, e.title.to_string(), e.origin));
    }
    v.sort_by_key(|e| e.0);
    v
}

const MOVED: &str = "BEGIN:VEVENT\nUID:abc123@google.com\nSUMMARY:Moved again\nDTSTART:20261218T160000Z\n\
    RECURRENCE-ID;TZID=America/New_York:20261217T093000\nEND:VEVENT\n";

#[test]
fn twice_is_once() {
    let (mut arena, mut env, mut scratch) = (small(), TestEnv::new(), Box::new(Scratch::NEW));
    let mut s = store(&mut arena);
    let file = include_str!("../tests/data/other.ics");
    assert_eq!(read(&mut s, file), Counts { added: 5, updated: 0, skipped: 1 });
    let first = titles(&mut s);
    // The one without a name of its own cannot be known again.
    assert_eq!(read(&mut s, file), Counts { added: 1, updated: 4, skipped: 1 });
    assert_eq!(titles(&mut s)[..5], first);
    let series = first.iter().find(|e| e.1 == "Stand-up call").unwrap().0;
    let moved = first.iter().find(|e| e.1.contains("(moved)")).unwrap();
    let day = Date::new(2026, 12, 17).unwrap().number();
    assert_eq!(moved.2, Some(Origin { event: series, day }));
    assert_eq!(read(&mut s, MOVED), Counts { added: 0, updated: 1, skipped: 0 });
    assert_eq!(titles(&mut s).iter().find(|e| e.0 == moved.0).unwrap().1, "Moved again");
    // Only the series, without its exceptions: the changed occurrence stays.
    let series_only = "BEGIN:VEVENT\nUID:abc123@google.com\nSUMMARY:Stand-up\nDTSTART:20261207T143000Z\n\
        RRULE:FREQ=WEEKLY\nEND:VEVENT\n";
    assert_eq!(read(&mut s, series_only).updated, 1);
    let mut b = [0; 2000];
    let except = |s: &mut S, b: &mut [u8]| -> Vec<Exception> {
        Event::decode(run(s.read(series, b)).unwrap().1).unwrap().except.iter().collect()
    };
    assert_eq!(except(&mut s, &mut b), [Exception { day, changed: true }]);
    // Called off: the event goes and the day stays empty.
    read(&mut s, &MOVED.replace("SUMMARY:", "STATUS:CANCELLED\nSUMMARY:"));
    assert!(titles(&mut s).iter().all(|e| e.0 != moved.0));
    assert_eq!(except(&mut s, &mut b), [Exception { day, changed: false }]);
    // Deleting a changed occurrence here does the same.
    let one = Event { title: "x", start: Local::new(day + 8, 9, 0), ..Event::default() };
    let id = run(change_occurrence(&mut s, series, day + 7, &one, &mut scratch, &mut env)).unwrap();
    run(delete_event(&mut s, id, &mut scratch, &mut env)).unwrap();
    assert_eq!(except(&mut s, &mut b).len(), 2);
    assert!(except(&mut s, &mut b).iter().all(|e| !e.changed));
    // The whole series takes its changed occurrences along.
    for i in 2..5 {
        run(change_occurrence(&mut s, series, day + 7 * i, &one, &mut scratch, &mut env)).unwrap();
    }
    let n = titles(&mut s).len();
    run(delete_event(&mut s, series, &mut scratch, &mut env)).unwrap();
    assert_eq!(titles(&mut s).len(), n - 4);
    let mut b = [0; BODY];
    assert_eq!(run(s.category_name(1, &mut b)).unwrap(), "Birthdays");
}

#[test]
fn ours_comes_back() {
    let (mut arena, mut env) = (small(), TestEnv::new());
    let mut s = store(&mut arena);
    let rule = Rule::parse("FREQ=DAILY;COUNT=3");
    let e = Event { title: "Mine", start: Local::new(20_000, 9, 0), rule, ..Event::default() };
    let mut b = [0; 500];
    let id = run(s.add(Class::new(Kind::EVENT), e.encode(&mut b).unwrap(), &mut env)).unwrap();
    let mut file = String::new();
    let mut w = IcsWriter::begin(&mut file, here()).unwrap();
    w.event(&mut file, &run(s.meta(id)).unwrap(), &e, "", None).unwrap();
    w.end(&mut file).unwrap();
    assert_eq!(read(&mut s, &file.replace("Mine", "Edited")), Counts { added: 0, updated: 1, skipped: 0 });
    assert_eq!(titles(&mut s), [(id, "Edited".to_string(), None)]);
}
