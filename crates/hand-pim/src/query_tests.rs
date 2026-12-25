//! Queries against the slow way: read everything, decide one by one.

use crate::calendar::{Scratch, change_occurrence, remove_occurrence};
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
        let mut days = [0; 64];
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
            every.push(Occurrence { start, end, timed: !e.all_day, id: *id, day: d, repeats: e.rule.is_some() });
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
    run(s.delete(id, &mut env)).unwrap();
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
