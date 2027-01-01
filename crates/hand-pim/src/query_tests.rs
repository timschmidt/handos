//! Queries against the slow way: read everything, decide one by one.

use crate::calendar::{Scratch, change_occurrence, remove_occurrence, split_series};
use crate::phone::Digits;
use crate::query::*;
use crate::record::*;
use crate::rule::Rule;
use crate::store::*;
use crate::testing::*;
use crate::text::Query;
use crate::time::{DAY, Date, Local};
use crate::zone::{Zone, ZoneRule};
use std::collections::{BTreeMap, BTreeSet};

type S<'m> = Store<'m, Flash>;
type Big = Arena<6000, 8192, 512, 100_000>;
const KEY: [u8; 32] = [9; 32];

fn store(arena: &mut Big) -> S<'_> {
    let mut f = Flash::new(400);
    run(S::format(&mut f, &mut Box::new(Work::NEW))).unwrap();
    let mut s = run(Store::mount(f, arena.memory(), 1)).unwrap().0;
    run(s.unlock(&KEY, &mut TestEnv::new())).unwrap();
    s
}

fn arena() -> Box<Big> {
    Box::new(Arena::new())
}

fn here() -> ZoneRule {
    Zone::by_name("America/New_York").unwrap().rule(&ZoneRule::UTC)
}

fn day(y: i32, m: u8, d: u8) -> i32 {
    Date::new(y, m, d).unwrap().number()
}

fn random_event<'a>(x: &mut Random, notes: &'a str, days: &'a mut [u8]) -> Event<'a> {
    let zones = ["America/New_York", "Europe/Berlin", "Asia/Tokyo", "Pacific/Auckland", "UTC"];
    let rules = [
        "FREQ=DAILY;COUNT=20",
        "FREQ=WEEKLY;BYDAY=MO,WE",
        "FREQ=WEEKLY;INTERVAL=2;UNTIL=20270301T000000Z",
        "FREQ=MONTHLY;BYDAY=-1FR",
        "FREQ=YEARLY",
        "FREQ=DAILY;INTERVAL=3;UNTIL=20261225",
        "FREQ=WEEKLY;COUNT=5;BYDAY=TU,TH",
        "FREQ=MONTHLY;BYMONTHDAY=31;COUNT=4",
    ];
    let (days, more) = days.split_at_mut(64);
    let mut e = Event { title: "Meeting", notes, ..Event::default() };
    e.start = Local::new(day(2026, 1, 1) + x.below(700) as i32, x.below(24) as u8, x.below(4) as u8 * 15);
    e.all_day = x.below(5) == 0;
    if !e.all_day && x.below(6) > 0 {
        e.zone = Zone::by_name(zones[x.below(5)]).unwrap();
    }
    e.length = match (e.all_day, x.below(8)) {
        (true, n) => (1 + n as u32 / 3) * DAY as u32,
        (_, 0) => 0,
        (_, 1) => 200_000,
        (_, n) => n as u32 * 1800,
    };
    if x.below(3) == 0 {
        e.rule = Rule::parse(rules[x.below(8)]);
        if x.below(2) == 0 {
            let mut list = Vec::new();
            for _ in 0..4 {
                list.push(e.start.day + x.below(30) as i32);
            }
            let mut b = vec![0; 64];
            let mut n = 0;
            for d in list {
                let e = Exceptions::default();
                let old = if n > 0 { b[..n].to_vec() } else { vec![] };
                let old = if n > 0 { exceptions_from(&old) } else { e };
                n = with_len(&old, d, &mut b);
            }
            days[..n].copy_from_slice(&b[..n]);
            e.except = exceptions_from(&days[..n]);
        }
    }
    if x.below(8) == 0 {
        // Few, or so many that they lie beyond the first part of the record.
        let n = if x.below(3) == 0 { 300 } else { 1 + x.below(4) };
        let mut list: Vec<i32> = (0..n).map(|_| e.start.day - 20 + x.below(500) as i32).collect();
        list.sort();
        let list: Vec<_> = list.iter().map(|d| Exception { day: *d, changed: false }).collect();
        e.extra = Exceptions::from_days(&list, more).0;
    }
    for _ in 0..x.below(3) {
        e.alarms.add([0, 5, 15, 60, 1440, 10_080, -30][x.below(7)]);
    }
    e
}

/// Through an event's stored form, the only way to get a list from bytes.
fn exceptions_from(b: &[u8]) -> Exceptions<'_> {
    Exceptions::from_stored(b)
}

fn with_len(old: &Exceptions, day: i32, b: &mut [u8]) -> usize {
    let mut c = [0; 64];
    let n = old.with(Exception { day, changed: false }, &mut c).unwrap().stored().len();
    b[..n].copy_from_slice(&c[..n]);
    n
}

fn all<T>(mut step: impl FnMut() -> Step<T>) -> Vec<T> {
    let mut v = Vec::new();
    loop {
        match step() {
            Step::Item(i) => v.push(i),
            Step::More => {}
            Step::Done => return v,
            Step::Stale => panic!("stale"),
        }
    }
}

#[test]
fn agenda_and_alarms() {
    let (mut a, mut env, mut x) = (arena(), TestEnv::new(), Random(11));
    let mut s = store(&mut a);
    let mut contents: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    let mut b = vec![0; MAX_CONTENT];
    let long = "Bring the long rope. ".repeat(100);
    for i in 0..1500 {
        let mut days = [0; 700];
        let e = random_event(&mut x, if i % 20 == 0 { &long } else { "" }, &mut days);
        let c = e.encode(&mut b).unwrap().to_vec();
        let class = Class { private: i % 7 == 0, ..Class::new(Kind::EVENT) };
        contents.insert(run(s.add(class, &c, &mut env)).unwrap(), c);
    }
    let here = here();
    // The slow way: every occurrence of every event over three years.
    let mut every = Vec::new();
    let mut rings = Vec::new();
    for (id, c) in &contents {
        let e = Event::decode(c).unwrap();
        for d in e.days(day(2025, 12, 1), day(2028, 3, 1), &here) {
            let (start, end) = e.span(d, &here);
            every.push(Occurrence { start, end, timed: !e.all_day, id: *id, day: d, repeats: e.repeats() });
            rings.extend(e.alarms.as_slice().iter().map(|m| Alarm {
                at: start - i64::from(*m) * 60,
                start,
                id: *id,
                day: d,
            }));
        }
    }
    let t = Task { remind: Some(Local::new(day(2026, 6, 1), 9, 0)), ..Task::default() };
    let id = run(s.add(Class::new(Kind::TASK), t.encode(&mut b).unwrap(), &mut env)).unwrap();
    let at = here.to_utc(t.remind.unwrap());
    rings.push(Alarm { at, start: at, id, day: day(2026, 6, 1) });
    let done = Task { done: Some(1), ..t };
    run(s.add(Class::new(Kind::TASK), done.encode(&mut b).unwrap(), &mut env)).unwrap();

    let mut found = 0;
    for i in 0..150 {
        let (first, n) = (day(2026, 1, 1) + x.below(720) as i32, [1, 7, 31][i % 3]);
        let (from, to) = (here.to_utc(Local { day: first, secs: 0 }), here.to_utc(Local { day: first + n, secs: 0 }));
        let mut q = Agenda::days(first, n, here, None);
        let mut got = all(|| run(q.step(&mut s, &mut b)).unwrap());
        got.sort();
        let touches = |o: &&Occurrence| o.start < to && (o.end > from || (o.start == o.end && o.start == from));
        let mut want: Vec<_> = every.iter().filter(touches).copied().collect();
        want.sort();
        assert_eq!(got, want);
        found += got.len();
        if i % 5 == 0 {
            let (after, until) = (from + x.below(90_000) as i64, to);
            let mut q = Ringing::new(after, until, here);
            let mut got = all(|| run(q.step(&mut s, &mut b)).unwrap());
            got.sort();
            let mut want: Vec<_> = rings.iter().filter(|r| r.at > after && r.at <= until).copied().collect();
            want.sort();
            assert_eq!(got, want);
            let mut few = [Alarm::default(); 5];
            let mut sorted = Sorted::new(&mut few);
            got.iter().rev().for_each(|a| sorted.push(*a));
            assert_eq!(sorted.as_slice(), &want[..want.len().min(5)]);
            assert_eq!(sorted.cut, want.len() > 5);
        }
    }
    assert!(found > 5000);
    // Locked, the private ones are gone; after a change a running query says so.
    s.lock();
    let mut q = Agenda::days(day(2026, 3, 1), 31, here, None);
    let got = all(|| run(q.step(&mut s, &mut b)).unwrap());
    assert!(!got.is_empty() && got.iter().all(|o| !run(s.meta(o.id)).unwrap().private));
    let mut q = Agenda::days(day(2026, 3, 1), 31, here, None);
    let _ = run(q.step(&mut s, &mut b)).unwrap();
    // A task does not matter to it.
    run(s.delete(id, &mut env)).unwrap();
    assert_ne!(run(q.step(&mut s, &mut b)).unwrap(), Step::Stale);
    run(s.delete(*contents.keys().next().unwrap(), &mut env)).unwrap();
    assert_eq!(run(q.step(&mut s, &mut b)).unwrap(), Step::Stale);
}

#[test]
fn bars_of_a_day() {
    let here = here();
    let d = day(2026, 12, 24);
    let at = |h: u8, m: u8| here.to_utc(Local::new(d, h, m));
    let bars =
        |start, end, timed| parts_of_day(&Occurrence { start, end, timed, id: 0, day: d, repeats: false }, d, &here);
    assert_eq!(bars(at(9, 30), at(10, 0), true), 1);
    assert_eq!(bars(at(11, 30), at(13, 0), true), 3);
    assert_eq!(bars(at(12, 0), at(12, 0), true), 2);
    assert_eq!(bars(at(8, 0), at(20, 0), true), 7);
    assert_eq!(bars(at(0, 0), at(0, 0) + DAY, false), 1);
    assert_eq!(bars(at(0, 0) - 3600, at(0, 0), true), 0);
}

#[test]
fn single_occurrences() {
    let (mut a, mut env) = (arena(), TestEnv::new());
    let mut s = store(&mut a);
    let (mut b, mut scratch) = (vec![0; MAX_CONTENT], Box::new(Scratch::NEW));
    let first = day(2026, 12, 7);
    let e = Event {
        title: "Stand-up call",
        start: Local::new(first, 9, 30),
        length: 1800,
        rule: Rule::parse("FREQ=WEEKLY;BYDAY=MO,TH"),
        uid: "u",
        ..Event::default()
    };
    let id = run(s.add(Class::new(Kind::EVENT), e.encode(&mut b).unwrap(), &mut env)).unwrap();
    run(remove_occurrence(&mut s, id, first + 7, &mut scratch, &mut env)).unwrap();
    let later = Event { start: Local::new(first + 11, 15, 0), title: "Moved", ..e };
    let new = run(change_occurrence(&mut s, id, first + 10, &later, &mut scratch, &mut env)).unwrap();
    let mut q = Agenda::days(first, 14, here(), None);
    let mut got = all(|| run(q.step(&mut s, &mut b)).unwrap());
    got.sort();
    let got: Vec<_> = got.iter().map(|o| (o.id, o.day - first)).collect();
    assert_eq!(got, [(id, 0), (id, 3), (new, 11)]);
    let (_, c) = run(s.read(new, &mut b)).unwrap();
    assert_eq!(Event::decode(c).unwrap().origin, Some(Origin { event: id, day: first + 10 }));
}

/// All that happens, without saying which record it is from.
fn happenings(s: &mut S<'_>, first: i32) -> Vec<(i64, i64, i32)> {
    let mut b = vec![0; MAX_CONTENT];
    let mut q = Agenda::days(first, 900, here(), None);
    let mut got: Vec<_> = all(|| run(q.step(s, &mut b)).unwrap()).iter().map(|o| (o.start, o.end, o.day)).collect();
    got.sort_unstable();
    got
}

/// A series cut in two at any of its days happens on the same days as before,
/// in each half its own, and neither part knows of the other.
#[test]
fn a_series_in_two_is_on_the_same_days() {
    let first = day(2026, 12, 7);
    let mut done = [0; 2];
    for (n, rule) in [
        "FREQ=DAILY;COUNT=20",
        "FREQ=WEEKLY;BYDAY=MO,TH",
        "FREQ=WEEKLY;INTERVAL=3;BYDAY=MO,WE,SU;UNTIL=20270701T000000Z",
        "FREQ=WEEKLY;INTERVAL=2;WKST=SU;BYDAY=MO,SU;COUNT=30",
        "FREQ=MONTHLY;BYDAY=1MO",
        "FREQ=MONTHLY;INTERVAL=2;BYDAY=1MO,-1FR;COUNT=9",
        "FREQ=MONTHLY;BYMONTHDAY=7,31",
        "FREQ=YEARLY;UNTIL=20280101",
    ]
    .into_iter()
    .enumerate()
    {
        for nth in [0, 1, 2, 3, 7] {
            let (mut a, mut env, mut scratch) = (arena(), TestEnv::new(), Box::new(Scratch::NEW));
            let (mut s, mut b) = (store(&mut a), vec![0; MAX_CONTENT]);
            let zone = Zone::by_name("Europe/Berlin").unwrap();
            let (title, rule) = ("All", Rule::parse(rule));
            let start = Local::new(first, 23, 30);
            let e = Event { title, start, zone, length: 1800, rule, uid: "u", ..Event::default() };
            let class = Class { private: n % 2 == 1, category: 3, ..Class::new(Kind::EVENT) };
            let id = run(s.add(class, e.encode(&mut b).unwrap(), &mut env)).unwrap();
            let days: Vec<_> = e.days(0, first + 900, &here()).collect();
            // One left out and one changed, before or after the cut.
            let at = |i: usize| days[i.min(days.len() - 1)];
            run(remove_occurrence(&mut s, id, at(4), &mut scratch, &mut env)).unwrap();
            let one = Event { start: Local::new(at(5) + 1, 12, 0), rule: None, ..e };
            let own = run(change_occurrence(&mut s, id, at(5), &one, &mut scratch, &mut env)).unwrap();
            let before = happenings(&mut s, first);
            if nth >= days.len() {
                continue;
            }
            let new = run(split_series(&mut s, id, days[nth], &mut scratch, &mut env)).unwrap();
            assert_eq!(happenings(&mut s, first), before, "{rule:?} {nth}");
            assert_eq!(new == id, nth == 0);
            done[usize::from(nth > 0)] += 1;
            let meta = run(s.meta(new)).unwrap();
            assert_eq!((meta.private, meta.category), (class.private, 3));
            let mut of = |id| {
                let c = run(s.read(id, &mut b)).unwrap().1;
                let e = Event::decode(c).unwrap();
                (e.start.day, e.days(0, first + 900, &here()).collect::<Vec<_>>(), e.uid == "u")
            };
            assert!(of(own).2);
            if nth > 0 {
                let left = |part: &[i32]| part.iter().copied().filter(|d| ![at(4), at(5)].contains(d)).collect();
                assert_eq!(of(id), (first, left(&days[..nth]), true), "{rule:?} {nth}");
                assert_eq!(of(new), (days[nth], left(&days[nth..]), false), "{rule:?} {nth}");
            }
            // Not on a day between two, nor what does not repeat.
            for (id, day) in [(new, days[nth] - 300), (own, at(5) + 1)] {
                let no = run(split_series(&mut s, id, day, &mut scratch, &mut env));
                assert!(matches!(no, Err(Error::NotFound)), "{no:?}");
            }
        }
    }
    assert!(done[0] == 8 && done[1] > 25, "{done:?}");
}

fn person(x: &mut Random) -> (String, String, String) {
    let given = ["Priya", "Jonas", "Sam", "Marina", "Chidi", "Yui", "Élodie", "Олег", "", "Ann-Kathrin"];
    let family = [
        "Devi",
        "Amsel",
        "Bright",
        "Costa",
        "Okafor",
        "Tanaka",
        "Dévi",
        "Anders",
        "Andersen",
        "Anderson",
        "O'Neil",
        "van der Berg",
        "Ёлкин",
        "",
    ];
    let company = ["", "", "", "Café Lindqvist", "Ridge Repeater", "Hut warden", "Lindqvist Instruments"];
    let mut pick = |l: &[&str]| l[x.below(l.len())].to_string();
    (pick(&given), pick(&family), pick(&company))
}

fn list<'b>(s: &S, ids: &'b mut [u32], filter: Filter, order: Order) -> List<'b> {
    let mut l = List::new(ids, filter, order);
    while l.step(s) != Step::Done {}
    l
}

#[test]
fn contacts_look_up_and_order() {
    let (mut a, mut env, mut x) = (arena(), TestEnv::new(), Random(12));
    let mut s = store(&mut a);
    let mut b = vec![0; MAX_CONTENT];
    let mut people = BTreeMap::new();
    for i in 0..3000 {
        let (given, family, company) = person(&mut x);
        let c =
            Contact { given: &given, family: &family, company: &company, star: x.below(9) == 0, ..Contact::default() };
        let class = Class { category: x.below(3) as u8, private: i % 50 == 0, ..Class::new(Kind::CONTACT) };
        let id = run(s.add(class, c.encode(&mut b).unwrap(), &mut env)).unwrap();
        let star = c.star;
        people.insert(id, (family, given, company, star, class));
    }
    // Change some, so that names in memory are replaced and packed.
    for _ in 0..3000 {
        let id = *people.keys().nth(x.below(people.len())).unwrap();
        let (given, family, company) = person(&mut x);
        let c = Contact { given: &given, family: &family, company: &company, ..Contact::default() };
        let class = people[&id].4;
        run(s.put(id, class, c.encode(&mut b).unwrap(), &mut env)).unwrap();
        people.insert(id, (family, given, company, false, class));
    }
    let fold = |s: &str| {
        let mut b = [0; 100];
        let n = crate::text::fold_into(s, &mut b);
        String::from_utf8(b[..n].to_vec()).unwrap()
    };
    let key = |p: &(String, String, String, bool, Class)| {
        let names: Vec<String> = [&p.0, &p.1, &p.2].iter().map(|n| fold(n)).filter(|n| !n.is_empty()).collect();
        (names.is_empty(), names.join("\x01"))
    };
    let mut ids = vec![0; 4000];
    let l = list(&s, &mut ids, Filter::all(Kind::CONTACT), Order::Name);
    let mut want: Vec<_> = people.iter().map(|(id, p)| (key(p), *id)).collect();
    want.sort();
    assert!(l.ids().iter().eq(want.iter().map(|w| &w.1)));
    for typed in ["a", "an", "andersen", "and e", "de", "dé", "ridge", "lind caf", "ел", "berg", "zzz", ""] {
        let q = Query::new(typed);
        let mut at = 0;
        let got: Vec<u32> = all(|| l.look_up(&s, &q, &mut at)).iter().map(|i| l.ids()[*i]).collect();
        let hit = |id: &u32| {
            let p = &people[id];
            q.matches(&format!("{} {} {}", p.0, p.1, p.2))
        };
        assert_eq!(got, l.ids().iter().copied().filter(hit).collect::<Vec<_>>(), "{typed}");
    }
    let stars = Filter { marked: Some(true), category: Some(1), ..Filter::all(Kind::CONTACT) };
    let mut ids = vec![0; 4000];
    let l = list(&s, &mut ids, stars, Order::Name);
    let want: BTreeSet<_> = people.iter().filter(|(_, p)| p.3 && p.4.category == 1).map(|(id, _)| *id).collect();
    assert_eq!(l.ids().iter().copied().collect::<BTreeSet<_>>(), want);
    // Too little room says so.
    let mut few = [0; 10];
    let l = list(&s, &mut few, Filter::all(Kind::CONTACT), Order::Name);
    assert!(l.cut && l.ids().len() == 10);
    s.lock();
    let mut ids = vec![0; 4000];
    let l = list(&s, &mut ids, Filter::all(Kind::CONTACT), Order::Name);
    assert!(l.ids()[l.ids().len() - 60..].iter().all(|id| people[id].4.private || key(&people[id]).0));
}

#[test]
fn tasks_and_notes_in_order() {
    let (mut a, mut env, mut x) = (arena(), TestEnv::new(), Random(13));
    let mut s = store(&mut a);
    let mut b = vec![0; MAX_CONTENT];
    let mut tasks = BTreeMap::new();
    for i in 0..1200 {
        let t = Task {
            title: "t",
            priority: x.below(4) as u8,
            due: (x.below(3) > 0).then(|| 20_800 + x.below(30) as i32),
            done: (x.below(4) == 0).then_some(5),
            ..Task::default()
        };
        let class = Class { category: x.below(3) as u8, ..Class::new(Kind::TASK) };
        tasks.insert(run(s.add(class, t.encode(&mut b).unwrap(), &mut env)).unwrap(), (t, class));
        let n = Note { text: "n", uid: "" };
        let class = Class { private: i % 9 == 0, ..Class::new(Kind::NOTE) };
        run(s.add(class, n.encode(&mut b).unwrap(), &mut env)).unwrap();
    }
    let due = |t: &Task| (t.done.is_some(), t.due.unwrap_or(i32::MAX));
    let priority = |t: &Task| if t.priority == 0 { 4 } else { t.priority };
    for (filter, order) in [
        (Filter::all(Kind::TASK), Order::Due),
        (Filter { marked: Some(false), ..Filter::all(Kind::TASK) }, Order::Priority),
        (Filter { due_by: Some(20_810), category: Some(2), ..Filter::all(Kind::TASK) }, Order::Due),
    ] {
        let wanted = |t: &Task, c: &Class| {
            filter.marked.is_none_or(|m| m == t.done.is_some())
                && filter.category.is_none_or(|k| k == c.category)
                && filter.due_by.is_none_or(|d| t.due.is_some_and(|t| t <= d))
        };
        let mut want: Vec<_> = tasks.iter().filter(|(_, (t, c))| wanted(t, c)).map(|(id, (t, _))| (*id, t)).collect();
        want.sort_by_key(|(id, t)| {
            let (done, day) = due(t);
            let p = i32::from(priority(t));
            if order == Order::Due { (done, day, p, *id) } else { (done, p, day, *id) }
        });
        let mut ids = vec![0; 2000];
        let l = list(&s, &mut ids, filter, order);
        assert!(l.ids().iter().eq(want.iter().map(|w| &w.0)));
    }
    s.lock();
    let mut ids = vec![0; 2000];
    let l = list(&s, &mut ids, Filter::all(Kind::NOTE), Order::Newest);
    let times: Vec<_> = l.ids().iter().map(|id| run(s.meta(*id)).unwrap().modified).collect();
    assert!(times.len() == 1200 && times.is_sorted_by(|a, b| a > b));
}

#[test]
fn find_everything() {
    let (mut a, mut env, mut x) = (arena(), TestEnv::new(), Random(14));
    let mut s = store(&mut a);
    let mut b = vec![0; MAX_CONTENT];
    let words = ["ridge", "antenna", "Priya", "battery", "Café", "noon", "whip", "library", "Übung", "rope"];
    let mut texts: BTreeMap<u32, (String, String)> = BTreeMap::new();
    for i in 0..2500 {
        let mut some = |n: usize| (0..n).map(|_| words[x.below(10)]).collect::<Vec<_>>().join(" ");
        let (title, text) =
            (some(1 + i % 2), some([0, 3, 5, 400][i % 4 / (1 + i % 2)] + usize::from(i % 90 == 0) * 3000));
        let mut kind = Kind::EVENT;
        let c = match i % 4 {
            0 => Event { title: &title, notes: &text, ..Event::default() }.encode(&mut b).unwrap(),
            1 => {
                kind = Kind::CONTACT;
                Contact { family: &title, notes: &text, ..Contact::default() }.encode(&mut b).unwrap()
            }
            2 => {
                kind = Kind::TASK;
                Task { title: &title, notes: &text, ..Task::default() }.encode(&mut b).unwrap()
            }
            _ => {
                kind = Kind::NOTE;
                Note { text: &format!("{title}\n{text}"), uid: "" }.encode(&mut b).unwrap()
            }
        };
        let id = run(s.add(Class { private: i % 11 == 0, ..Class::new(kind) }, c, &mut env)).unwrap();
        texts.insert(id, (title, text));
    }
    for typed in ["ridge", "cafe ridge", "ant", "ubung whip noon rope", "xyz", "tenna"] {
        let q = Query::new(typed);
        for locked in [false, true] {
            if locked {
                s.lock();
            } else {
                run(s.unlock(&KEY, &mut env)).unwrap();
            }
            let mut f = Find::new(q);
            let mut got = all(|| run(f.step(&mut s)).unwrap());
            got.sort_by_key(|h| h.id);
            let mut want = Vec::new();
            for (id, (title, text)) in &texts {
                if !(locked && run(s.meta(*id)).unwrap().private) && q.matches(&format!("{title} {text}")) {
                    want.push((*id, q.matches(title)));
                }
            }
            assert_eq!(got.iter().map(|h| (h.id, h.in_title)).collect::<Vec<_>>(), want, "{typed}");
        }
    }
    // Edits and collecting while the search goes on: nothing is missed.
    run(s.unlock(&KEY, &mut env)).unwrap();
    let (mut f, mut seen) = (Find::new(Query::new("ridge")), BTreeSet::new());
    let mut turn = 0u32;
    loop {
        match run(f.step(&mut s)).unwrap() {
            Step::Item(h) => {
                seen.insert(h.id);
            }
            Step::Done => break,
            _ => {}
        }
        turn += 1;
        if turn.is_multiple_of(2) {
            let id = *texts.keys().nth(x.below(texts.len())).unwrap();
            run(s.set_category(id, turn as u8, &mut env)).unwrap();
        }
        run(s.tidy()).unwrap();
    }
    for (id, (title, text)) in &texts {
        assert_eq!(seen.contains(id), Query::new("ridge").matches(&format!("{title} {text}")));
    }
}

/// Digits in the many ways people write them.
fn written(x: &mut Random) -> String {
    let country = ["49", "33"][x.below(2)];
    // Few areas and close numbers, so that ends agree by chance.
    let rest = &format!("17{}{:07}", x.below(3), x.below(2000) * 7);
    let (a, b) = rest.split_at(3);
    match x.below(6) {
        0 => format!("+{country} {a} {b}"),
        1 => format!("0{a}/{b}"),
        2 => format!("00{country}{rest}"),
        3 => format!("+{country} (0){a}-{b}"),
        4 => format!("(0{a}) {}-{}", &b[..3], &b[3..]),
        _ => rest.to_string(),
    }
}

#[test]
fn who_is_calling() {
    let (mut a, mut env, mut x) = (arena(), TestEnv::new(), Random(14));
    let mut s = store(&mut a);
    let mut b = vec![0; MAX_CONTENT];
    let mut people: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    let mut private = BTreeSet::new();
    let long = "Knows the way. ".repeat(100);
    for i in 0..2000 {
        let n = if i % 100 == 0 { 12 } else { x.below(4) };
        let numbers: Vec<String> = (0..n).map(|_| written(&mut x)).collect();
        let list: Vec<Reach> = numbers
            .iter()
            .map(|value| Reach { kind: ReachKind::Phone, label: Label::None, value })
            .chain([Reach { kind: ReachKind::Email, label: Label::None, value: "0170 0000007" }])
            .collect();
        let notes = if i % 50 == 0 { &long } else { "" };
        let c = Contact { family: "Costa", notes, reach: Reaches::List(&list), ..Contact::default() };
        let class = Class { private: i % 9 == 0, ..Class::new(Kind::CONTACT) };
        let id = run(s.add(class, c.encode(&mut b).unwrap(), &mut env)).unwrap();
        people.insert(id, numbers);
        if class.private {
            private.insert(id);
        }
    }
    let mut ask = |s: &mut S, number: &str| {
        let mut q = WhoIs::new(number);
        let mut reads = s.flash().reads;
        while run(q.step(s, &mut b)).unwrap() != Step::Done {}
        reads = s.flash().reads - reads;
        (q.found(), reads)
    };
    let slow = |number: &str, hidden: &BTreeSet<u32>| {
        let d = Digits::new(number);
        let best = |v: &Vec<String>| v.iter().filter_map(|n| Digits::new(n).compare(&d)).max();
        let all = people.iter().filter(|p| !hidden.contains(p.0)).filter_map(|(id, v)| Some((best(v)?, *id)));
        all.max_by_key(|(m, id)| (*m, std::cmp::Reverse(*id)))
    };
    let (mut found, mut most) = (0, 0);
    let numbers: Vec<String> = (0..1500).map(|_| written(&mut x)).collect();
    for n in &numbers {
        let (got, reads) = ask(&mut s, n);
        assert_eq!(got, slow(n, &BTreeSet::new()), "{n}");
        found += u32::from(got.is_some());
        most = most.max(reads);
    }
    println!("{found} of 1500 found, at most {most} reads");
    assert!(found > 500 && found < 1500);
    assert_eq!(ask(&mut s, "INFO").0, None);
    // Locked, nothing says that a number is known.
    s.lock();
    assert!(numbers.iter().all(|n| ask(&mut s, n).0 == slow(n, &private)));
}

#[test]
fn private_alarms_while_locked() {
    let (mut a, mut env, mut x) = (arena(), TestEnv::new(), Random(15));
    let mut b = vec![0; MAX_CONTENT];
    let here = here();
    for few in [true, false] {
        let mut s = store(&mut a);
        for i in 0..if few { 60 } else { 400 } {
            let mut days = [0; 700];
            let e = random_event(&mut x, "secret", &mut days);
            let class = Class { private: i % 2 == 0, ..Class::new(Kind::EVENT) };
            run(s.add(class, e.encode(&mut b).unwrap(), &mut env)).unwrap();
        }
        let t = Task { title: "secret", remind: Some(Local::new(day(2026, 7, 9), 9, 0)), ..Task::default() };
        let class = Class { private: true, ..Class::new(Kind::TASK) };
        let task = run(s.add(class, t.encode(&mut b).unwrap(), &mut env)).unwrap();
        for now in (0..40).map(|_| here.to_utc(Local::new(day(2026, 7, 1) + x.below(8) as i32, 8, 0))) {
            let mut q = Ringing::new(now, now + KEPT_DAYS * DAY, here);
            let mut want: Vec<_> = all(|| run(q.step(&mut s, &mut b)).unwrap())
                .iter()
                .filter(|a| run(s.meta(a.id)).unwrap().private)
                .map(|a| (a.at, a.id))
                .collect();
            want.sort();
            let (mut kept, r) = run(KeptAlarms::lock(&mut s, now, here, &mut b));
            assert!(r.is_ok() && s.is_locked() && b.iter().all(|b| *b == 0));
            let got: Vec<_> = kept.after(&s, now).map(|a| (a.at, a.id)).collect();
            assert_eq!(got.len(), want.len().min(KEPT));
            // Nothing is missing up to the moment that is named.
            assert!(got.iter().eq(want.iter().take(got.len()).filter(|a| got.contains(a))) || !few);
            let sure = |v: &[(i64, u32)]| v.iter().filter(|a| a.0 <= kept.until()).copied().collect::<Vec<_>>();
            assert_eq!(sure(&got), sure(&want));
            assert_eq!(kept.until() == now + KEPT_DAYS * DAY, want.len() <= KEPT);
            assert_eq!(want.len() > KEPT, !few);
            if few {
                assert!(got.iter().any(|a| a.1 == task));
            }
            run(s.unlock(&KEY, &mut env)).unwrap();
            kept.forget();
            assert_eq!(kept.after(&s, 0).count(), 0);
        }
        // A record deleted while locked does not ring.
        let now = here.to_utc(Local::new(day(2026, 7, 8), 8, 0));
        let (kept, _) = run(KeptAlarms::lock(&mut s, now, here, &mut b));
        let id = kept.after(&s, now).next().unwrap().id;
        run(s.delete(id, &mut env)).unwrap();
        assert!(kept.after(&s, now).all(|a| a.id != id));
        // Locked from the start: no alarm is known, and it says so.
        let (kept, r) = run(KeptAlarms::lock(&mut s, now, here, &mut b));
        assert!(r.is_ok() && kept.until() == now && kept.after(&s, 0).count() == 0);
    }
}

/// A flash error does not keep the store open.
#[test]
fn locks_in_any_case() {
    let (mut a, mut env) = (arena(), TestEnv::new());
    let mut s = store(&mut a);
    let mut b = vec![0; MAX_CONTENT];
    let mut e = Event { start: Local::new(20_000, 9, 0), ..Event::default() };
    e.alarms.add(5);
    let class = Class { private: true, ..Class::new(Kind::EVENT) };
    run(s.add(class, e.encode(&mut b).unwrap(), &mut env)).unwrap();
    s.flash_mut().off = true;
    let now = 19_999 * DAY;
    let (kept, r) = run(KeptAlarms::lock(&mut s, now, here(), &mut b));
    assert!(matches!(r, Err(Error::Flash(_))) && s.is_locked() && kept.until() == now);
}

/// Another filter without sorting, against the slow way.
#[test]
fn views_of_a_list() {
    let (mut a, mut env, mut x) = (arena(), TestEnv::new(), Random(77));
    let mut s = store(&mut a);
    let mut b = [0; 200];
    let mut ids = Vec::new();
    for i in 0..1200 {
        let title = format!("Task {i}");
        let due = (x.below(3) > 0).then(|| 20_000 + x.below(60) as i32);
        let t = Task { title: &title, due, done: (x.below(3) == 0).then_some(5), ..Task::default() };
        let class = Class { category: x.below(4) as u8, private: false, kind: Kind::TASK };
        ids.push(run(s.add(class, t.encode(&mut b).unwrap(), &mut env)).unwrap());
    }
    let (mut all_ids, mut rows, mut few) = (vec![0; 1500], vec![0; 1500], vec![0; 1500]);
    let mut l = List::new(&mut all_ids, Filter::all(Kind::TASK), Order::Due);
    let mut v = View::new(&mut rows, Filter::all(Kind::TASK));
    assert_eq!(v.step(&s, &l), Step::Stale);
    for round in 0..60 {
        while l.step(&s) != Step::Done {}
        let filter = Filter {
            category: (x.below(3) > 0).then(|| x.below(4) as u8),
            marked: [None, Some(true), Some(false)][x.below(3)],
            due_by: (x.below(4) == 0).then(|| 20_000 + x.below(60) as i32),
            ..Filter::all(Kind::TASK)
        };
        v.set_filter(filter);
        while v.step(&s, &l) == Step::More {
            assert!(v.rows().is_empty());
        }
        let got: Vec<u32> = v.rows().iter().map(|r| l.ids()[usize::from(*r)]).collect();
        assert_eq!(got, list(&s, &mut few, filter, Order::Due).ids(), "{filter:?}");
        // A note does not matter, a task does.
        run(s.add(Class::new(Kind::NOTE), b"\x01", &mut env)).unwrap();
        assert!(l.is_current(&s) && v.step(&s, &l) == Step::Done);
        if round % 3 == 0 {
            run(s.set_category(ids[x.below(1200)], 5, &mut env)).unwrap();
            assert_eq!(v.step(&s, &l), Step::Stale);
        }
    }
}

#[test]
fn list_of_the_trash() {
    let (mut a, mut env, mut x) = (arena(), TestEnv::new(), Random(78));
    let mut s = store(&mut a);
    let kinds = [Kind::EVENT, Kind::CONTACT, Kind::TASK, Kind::NOTE];
    let ids: Vec<u32> = (0..200)
        .map(|i| {
            let class = Class { private: i % 5 == 0, ..Class::new(kinds[i % 4]) };
            run(s.add(class, b"\x01", &mut env)).unwrap()
        })
        .collect();
    let (mut rows, mut want) = (vec![0; 300], Vec::new());
    for _ in 0..40 {
        let i = x.below(198);
        if s.slot(ids[i]).is_ok() && s.slot(ids[i + 1]).is_ok() {
            // The second one goes along and has no row of its own.
            run(s.trash(ids[i], &[ids[i + 1]], &mut env)).unwrap();
            // The index knows the time to two seconds.
            env.0 += 2;
            want.insert(0, ids[i]);
        }
    }
    s.lock();
    assert_eq!(list(&s, &mut rows, Filter::trash(), Order::Trashed).ids(), want);
    let notes = Filter { kind: Kind::NOTE, ..Filter::trash() };
    let some: Vec<u32> = want.iter().copied().filter(|id| run(s.meta(*id)).unwrap().kind == Kind::NOTE).collect();
    assert_eq!(list(&s, &mut rows, notes, Order::Trashed).ids(), some);
    // The other lists do not show it.
    let there = list(&s, &mut rows, Filter::all(Kind::NOTE), Order::Newest).ids().to_vec();
    assert!(there.iter().all(|id| s.slot(*id).is_ok()) && there.len() == s.count_of(Kind::NOTE));
    let mut l = list(&s, &mut rows, Filter::trash(), Order::Trashed);
    run(s.set_category(there[0], 3, &mut env)).unwrap();
    assert!(l.is_current(&s));
    run(s.restore(want[0], &mut env)).unwrap();
    assert!(!l.is_current(&s));
    while l.step(&s) != Step::Done {}
    assert_eq!(l.ids(), &want[1..]);
}

/// Removing a record of whatever kind moves another one into its place,
/// where a walk that has passed it would miss it.
#[test]
fn a_walk_misses_nothing() {
    let (mut a, mut env, mut b) = (arena(), TestEnv::new(), vec![0; MAX_CONTENT]);
    let mut s = store(&mut a);
    while run(s.wipe()).unwrap() {}
    let other = run(s.add(Class::new(Kind(6)), b"\x01", &mut env)).unwrap();
    let e = Event { title: "x", start: Local::new(day(2026, 3, 1), 9, 0), ..Event::default() };
    let content = e.encode(&mut b).unwrap().to_vec();
    for _ in 0..800 {
        run(s.add(Class::new(Kind::EVENT), &content, &mut env)).unwrap();
    }
    let mut q = Agenda::days(day(2026, 3, 1), 1, here(), None);
    let mut l = [0; 900];
    let mut l = List::new(&mut l, Filter::all(Kind::EVENT), Order::Made);
    let _ = (run(q.step(&mut s, &mut b)).unwrap(), l.step(&s));
    run(s.forget(other, &mut env)).unwrap();
    assert_eq!(run(q.step(&mut s, &mut b)).unwrap(), Step::Stale);
    while l.step(&s) != Step::Done {}
    assert_eq!(l.ids().len(), 800);
}

/// Records from a computer that means harm: numbers at the ends of their
/// range in every place. Whatever can be decoded can be listed, rung,
/// written to a file and changed.
#[test]
fn extreme_numbers_in_records() {
    const ENDS: [i32; 12] =
        [i32::MIN, i32::MIN + 1, i32::MAX, i32::MAX - 1, -135_140, 2_932_896, 0, -1, 1, 719_162, 20_800, -719_528];
    let (mut arena, mut env, mut x) = (Box::new(Arena::<200, 256, 32, 4000>::new()), TestEnv::new(), Random(5));
    let mut f = Flash::new(32);
    run(S::format(&mut f, &mut Box::new(Work::NEW))).unwrap();
    let mut s = run(Store::mount(f, arena.memory(), 1)).unwrap().0;
    run(s.unlock(&KEY, &mut env)).unwrap();
    let rules =
        ["FREQ=DAILY", "FREQ=YEARLY;INTERVAL=2", "FREQ=WEEKLY;COUNT=5", "FREQ=MONTHLY;BYMONTHDAY=-1", "FREQ=DAILY"];
    let (mut b, mut scratch) = (vec![0; MAX_CONTENT], Box::new(Scratch::NEW));
    let mut read = 0;
    for _ in 0..6000 {
        let mut end = || ENDS[x.below(ENDS.len())];
        let (day, length, list) = (end(), end() as u32, [end(), end(), end()]);
        let (lead, more, origin, moment) = (end(), end(), end(), end());
        let rule = rules[x.below(rules.len())];
        let mut days = [0; 64];
        let mut o = crate::wire::Out::new(&mut days);
        for d in list {
            o.int(d).unwrap();
        }
        let days = o.finish().to_vec();
        let mut rule = Rule::parse(rule);
        if let Some(r) = &mut rule {
            r.interval = [1, 2, 255, u16::MAX][x.below(4)];
            r.end = match x.below(4) {
                0 => crate::rule::End::Day(origin),
                1 => crate::rule::End::Moment(i64::from(moment)),
                _ => r.end,
            };
        }
        let mut alarms = Alarms::default();
        [lead, more].into_iter().for_each(|a| _ = alarms.add(a));
        let e = Event {
            title: "t",
            start: Local { day, secs: [0, 86_399, u32::MAX][x.below(3)] },
            length,
            all_day: x.below(2) == 0,
            zone: Zone::by_name(["UTC", "Pacific/Auckland"][x.below(2)]).unwrap(),
            rule: rule.filter(|_| x.below(3) > 0),
            except: exceptions_from(&days),
            extra: if x.below(2) == 0 { exceptions_from(&days) } else { Exceptions::default() },
            origin: (x.below(4) == 0).then_some(Origin { event: u32::MAX, day: origin }),
            alarms,
            ..Event::default()
        };
        let t = Task {
            due: Some(day),
            done: (x.below(2) == 0).then_some(length),
            remind: Some(Local { day: lead, secs: length }),
            rule,
            ..Task::default()
        };
        let events = e.encode(&mut b).map(<[u8]>::to_vec);
        let tasks = t.encode(&mut b).map(<[u8]>::to_vec);
        let mut ids = Vec::new();
        for (kind, c) in [(Kind::EVENT, events), (Kind::TASK, tasks)] {
            let Ok(c) = c else { continue };
            let good = if kind == Kind::EVENT { Event::decode(&c).is_ok() } else { Task::decode(&c).is_ok() };
            if good {
                ids.push((kind, run(s.add(Class::new(kind), &c, &mut env)).unwrap(), c));
                read += 1;
            }
        }
        for first in [day, i32::MIN, i32::MAX, 20_800, moment] {
            let mut q = Agenda::days(first, 7, here(), None);
            for _ in 0..12 {
                _ = run(q.step(&mut s, &mut b)).unwrap();
            }
            let at = i64::from(first) * DAY;
            // Beyond any day that a record can name.
            const FAR: i64 = 1 << 50;
            for (after, until) in [(at, at + 7 * DAY), (-FAR, FAR), (FAR, FAR), (-FAR, -FAR)] {
                let mut q = Ringing::new(after, until, here());
                for _ in 0..12 {
                    _ = run(q.step(&mut s, &mut b)).unwrap();
                }
            }
        }
        for (kind, id, c) in &ids {
            let meta = run(s.meta(*id)).unwrap();
            let mut out = String::new();
            let mut w = crate::ics::IcsWriter::begin(&mut out, here()).unwrap();
            if *kind == Kind::EVENT {
                let e = Event::decode(c).unwrap();
                w.event(&mut out, &meta, &e, "", None).unwrap();
                let one = Event { rule: None, extra: Exceptions::default(), ..e };
                _ = run(remove_occurrence(&mut s, *id, day, &mut scratch, &mut env));
                _ = run(change_occurrence(&mut s, *id, origin, &one, &mut scratch, &mut env));
                run(crate::calendar::trash_event(&mut s, *id, &mut scratch, &mut env)).unwrap();
                run(crate::calendar::restore_event(&mut s, *id, &mut scratch, &mut env)).unwrap();
            } else {
                let t = Task::decode(c).unwrap();
                w.task(&mut out, &meta, &t, "").unwrap();
                crate::csv::write(&mut out, &meta, &t, "").unwrap();
                _ = [i32::MIN, moment, i32::MAX]
                    .map(|today| t.ticked(length, Some(today)).encode(&mut b).map(<[u8]>::len));
            }
        }
        let all: Vec<u32> = (0..).map_while(|i| s.nth(i)).filter(|l| l.record && !l.deleted).map(|l| l.id).collect();
        run(s.delete_all(&all, &mut env)).unwrap();
        run(s.purge(s.change())).unwrap();
        while run(s.tidy()).unwrap() {}
    }
    assert!(read > 3000, "{read}");
}

/// Events with a start long ago, a large number of occurrences and an alarm:
/// what comes before the span is counted once, not at each occurrence.
#[test]
fn a_long_past_is_counted_once() {
    let mut a = arena();
    let mut s = store(&mut a);
    let (mut env, mut b) = (TestEnv::new(), vec![0; MAX_CONTENT]);
    for rule in ["DAILY;BYSETPOS=1", "DAILY;BYMONTH=1,12", "WEEKLY;BYDAY=MO,TU,WE;BYMONTH=1,12;BYSETPOS=1,2,-1"] {
        let mut alarms = Alarms::default();
        assert!(alarms.add(10));
        let e = Event {
            start: Local::new(crate::time::MIN_DAY, 9, 0),
            length: 600,
            rule: Rule::parse(&format!("FREQ={rule};COUNT=2700000")),
            alarms,
            ..Event::default()
        };
        let content = e.encode(&mut b).unwrap().to_vec();
        let id = run(s.add(Class::new(Kind::EVENT), &content, &mut env)).unwrap();
        let first = day(2026, 12, 1);
        let mut agenda = Agenda::days(first, 42, here(), None);
        let mut days = 0;
        while !matches!(run(agenda.step(&mut s, &mut b)).unwrap(), Step::Done) {
            days += 1;
        }
        let at = i64::from(first) * DAY;
        let mut ringing = Ringing::new(at, at + 42 * DAY, here());
        while !matches!(run(ringing.step(&mut s, &mut b)).unwrap(), Step::Done) {}
        assert!(days >= 19, "{rule} {days}");
        // 5112 months, and 22228 weeks.
        let walked = [agenda.rule().unwrap().walked, ringing.rule().unwrap().walked];
        assert!(walked.iter().all(|w| *w < 30_000), "{rule} {walked:?}");
        run(s.delete(id, &mut env)).unwrap();
    }
}

/// One that lasts a century and comes each day.
#[test]
fn overlapping_without_end() {
    let mut a = arena();
    let mut s = store(&mut a);
    let (mut env, mut b) = (TestEnv::new(), vec![0; MAX_CONTENT]);
    let start = Local::new(day(1900, 1, 1), 9, 0);
    let e = Event { start, length: u32::MAX, rule: Rule::parse("FREQ=DAILY"), ..Event::default() };
    let content = e.encode(&mut b).unwrap().to_vec();
    run(s.add(Class::new(Kind::EVENT), &content, &mut env)).unwrap();
    let mut agenda = Agenda::days(day(2026, 12, 25), 1, here(), None);
    let mut found = 0;
    loop {
        match run(agenda.step(&mut s, &mut b)).unwrap() {
            Step::Item(_) => found += 1,
            Step::Done => break,
            _ => {}
        }
    }
    assert!((400..410).contains(&found), "{found}");
}
