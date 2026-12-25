//! How much there is room for, and what it costs. Run with `--nocapture` to
//! see the numbers.

use crate::query::{Agenda, Filter, Find, List, Order, Step};
use crate::record::*;
use crate::rule::Rule;
use crate::store::*;
use crate::testing::*;
use crate::text::Query;
use crate::time::Local;
use crate::zone::{Zone, ZoneRule};
use core::mem::size_of;

type S<'m> = Store<'m, Flash>;

const NAMES: [&str; 12] = [
    "Aaltonen",
    "Bergström",
    "Castillo",
    "Devi",
    "Eriksen",
    "Fernandes",
    "Grünwald",
    "Haddad",
    "Ivanova",
    "Jensen",
    "Kowalczyk",
    "Lindqvist",
];
const GIVEN: [&str; 10] = ["Ana", "Benjamin", "Chiara", "Priya", "Emil", "Fatima", "Jörg", "Hannah", "Ibrahim", "Yui"];
const WORDS: [&str; 12] =
    ["repeater", "battery", "meeting", "with", "antenna", "the", "garden", "invoice", "call", "about", "train", "keys"];

fn words(x: &mut Random, bytes: usize) -> String {
    let mut s = String::new();
    while s.len() < bytes {
        s += WORDS[x.below(12)];
        s.push(' ');
    }
    s
}

/// As from a phone: number and address, some with more. About 103 bytes on average.
fn contact<'b>(x: &mut Random, i: usize, b: &'b mut [u8]) -> &'b [u8] {
    let (family, given) = (format!("{}{}", NAMES[x.below(12)], i % 97), GIVEN[x.below(10)]);
    let phone = format!("+49 170 {:07}", x.below(10_000_000));
    let mail = format!("{}.{}@example.org", given.to_lowercase(), family.to_lowercase());
    let street = format!("{} {}\n{:05} Ferrow", words(x, 10), x.below(99), x.below(99_999));
    let list = [
        Reach { kind: ReachKind::Phone, label: Label::Mobile, value: &phone },
        Reach { kind: ReachKind::Email, label: Label::Home, value: &mail },
        Reach { kind: ReachKind::Address, label: Label::Home, value: &street },
    ];
    let notes = if x.below(5) == 0 { words(x, 60) } else { String::new() };
    let c = Contact {
        family: &family,
        given,
        company: if x.below(3) == 0 { "Lindqvist Instruments" } else { "" },
        notes: &notes,
        reach: Reaches::List(&list[..2 + usize::from(x.below(3) == 0)]),
        birthday: (x.below(3) == 0).then_some(Birthday { year: 1985, month: 4, day: 12 }),
        ..Contact::default()
    };
    c.encode(b).unwrap()
}

/// As from other calendars, with their long names. About 74 bytes on average.
fn event<'b>(x: &mut Random, i: usize, b: &'b mut [u8]) -> &'b [u8] {
    let (title, notes) = (words(x, 14), if x.below(6) == 0 { words(x, 90) } else { String::new() });
    let uid = if x.below(2) == 0 { format!("{i:026x}@google.com") } else { String::new() };
    let mut e = Event { title: title.trim(), notes: &notes, uid: &uid, ..Event::default() };
    e.place = if x.below(3) == 0 { "Room 4, second floor" } else { "" };
    e.start = Local::new(19_000 + x.below(3000) as i32, 8 + x.below(12) as u8, 30);
    (e.length, e.zone) = (3600, Zone::by_name("Europe/Berlin").unwrap());
    if x.below(2) == 0 {
        e.alarms.add(15);
    }
    if x.below(20) == 0 {
        e.rule = Rule::parse("FREQ=WEEKLY;COUNT=30");
    }
    e.encode(b).unwrap()
}

fn here() -> ZoneRule {
    Zone::by_name("Europe/Berlin").unwrap().rule(&ZoneRule::UTC)
}

/// An arena too large for the stack of a test.
struct Room(Vec<crate::index::Slot>, Vec<u16>, Vec<Sector>, Vec<u8>, Box<Work>);

impl Room {
    fn new(slots: usize, buckets: usize, sectors: usize, names: usize) -> Self {
        let slots = vec![crate::index::Slot::EMPTY; slots];
        Room(slots, vec![0; buckets], vec![Sector::NEW; sectors], vec![0; names], Box::new(Work::NEW))
    }

    fn memory(&mut self) -> Memory<'_> {
        Memory { slots: &mut self.0, buckets: &mut self.1, sectors: &mut self.2, names: &mut self.3, work: &mut self.4 }
    }

    fn kilobytes(&self) -> usize {
        let slots = self.0.len() * size_of::<crate::index::Slot>() + self.1.len() * 2;
        (slots + self.2.len() * size_of::<Sector>() + self.3.len() + size_of::<Work>()) / 1024
    }
}

fn formatted(sectors: usize) -> Flash {
    let mut f = Flash::new(sectors);
    run(S::format(&mut f, &mut Box::new(Work::NEW))).unwrap();
    f
}

/// What the last calls cost: page writes, erases, bytes read.
fn cost(s: &mut S, before: &mut (u64, u64, u64)) -> (u64, u64, u64) {
    let f = s.flash();
    let now = (f.writes, f.erases.iter().map(|e| u64::from(*e)).sum(), f.read_bytes);
    let d = (now.0 - before.0, now.1 - before.1, now.2 - before.2);
    *before = now;
    d
}

/// All three numbers of the plan at once, which takes a larger partition.
#[test]
fn the_planned_numbers() {
    let mut arena = Room::new(60_000, 65_536, 3584, 400_000);
    let mut env = TestEnv::new();
    let mut x = Random(41);
    let mut b = vec![0; MAX_CONTENT];
    let mut s = run(Store::mount(formatted(3584), arena.memory(), 1)).unwrap().0;
    let mut sizes = [0; 3];
    for i in 0..20_000 {
        let c = event(&mut x, i, &mut b);
        sizes[0] += c.len();
        run(s.add(Class::new(Kind::EVENT), c, &mut env)).unwrap();
        if i % 2 == 0 {
            let c = contact(&mut x, i, &mut b);
            sizes[1] += c.len();
            run(s.add(Class::new(Kind::CONTACT), c, &mut env)).unwrap();
        }
        if i % 4 == 0 {
            // One in fifty is as long as can be, the others up to 2 KB.
            let n = if i % 200 == 0 { 32 * 1024 - 20 } else { 100 + x.below(1900) };
            let text = words(&mut x, n);
            sizes[2] += text.len();
            let c = Note { text: &text, uid: "" }.encode(&mut b).unwrap();
            run(s.add(Class::new(Kind::NOTE), c, &mut env)).unwrap();
        }
    }
    let u = s.usage();
    println!("events {} contacts {} notes {} bytes on average", sizes[0] / 20_000, sizes[1] / 10_000, sizes[2] / 5000);
    println!("{u:?}");
    let f = s.flash().clone();
    let before = (f.reads, f.read_bytes);
    let (s, r) = run(Store::mount(f, arena.memory(), 1)).unwrap();
    assert_eq!(r, Report::default());
    let f = s.flash();
    println!("start: {} reads, {} KB", f.reads - before.0, (f.read_bytes - before.1) / 1024);
    for (k, n) in [(Kind::EVENT, 20_000), (Kind::CONTACT, 10_000), (Kind::NOTE, 5000)] {
        assert_eq!(s.count_of(k), n);
    }
    println!("memory {} KB", arena.kilobytes());
}

/// The numbers proposed for the partition of 3 MB.
#[test]
fn three_megabytes() {
    let mut arena = Room::new(24_000, 32_768, 768, 160_000);
    let mut env = TestEnv::new();
    let mut x = Random(42);
    let mut b = vec![0; MAX_CONTENT];
    let mut s = run(Store::mount(formatted(768), arena.memory(), 1)).unwrap().0;
    let mut ids = Vec::new();
    for i in 0..10_000 {
        let c = event(&mut x, i, &mut b);
        ids.push(run(s.add(Class::new(Kind::EVENT), c, &mut env)).unwrap());
        if i % 2 == 0 {
            let c = contact(&mut x, i, &mut b);
            run(s.add(Class::new(Kind::CONTACT), c, &mut env)).unwrap();
        }
        if i % 10 == 0 {
            let (title, text) = (words(&mut x, 30), words(&mut x, 700));
            let t = Task { title: &title, due: Some(20_000 + i as i32 % 500), ..Task::default() };
            run(s.add(Class::new(Kind::TASK), t.encode(&mut b).unwrap(), &mut env)).unwrap();
            let c = Note { text: &text, uid: "" }.encode(&mut b).unwrap();
            run(s.add(Class::new(Kind::NOTE), c, &mut env)).unwrap();
        }
    }
    let u = s.usage();
    println!("proposed: {u:?}");
    // One more note of the longest kind still fits.
    let long = words(&mut x, 32 * 1024 - 20);
    let c = Note { text: &long, uid: "" }.encode(&mut b).unwrap();
    run(s.add(Class::new(Kind::NOTE), c, &mut env)).unwrap();
    let f = s.flash().clone();
    let before = (f.reads, f.read_bytes);
    let (mut s, r) = run(Store::mount(f, arena.memory(), 1)).unwrap();
    assert_eq!(r, Report::default());
    let f = s.flash();
    println!("start: {} reads, {} KB", f.reads - before.0, (f.read_bytes - before.1) / 1024);

    // The screens.
    let mut c = (0, 0, 0);
    cost(&mut s, &mut c);
    let mut a = Agenda::days(20_000, 42, here(), None);
    let (mut n, mut steps) = (0, 0);
    loop {
        steps += 1;
        match run(a.step(&mut s, &mut b)).unwrap() {
            Step::Item(_) => n += 1,
            Step::More => {}
            _ => break,
        }
    }
    println!("month: {n} events, {steps} steps, {:?}", cost(&mut s, &mut c));
    let mut rows = vec![0u32; 12_000];
    let mut l = List::new(&mut rows, Filter::all(Kind::CONTACT), Order::Name);
    let mut steps = 0;
    while l.step(&s) != Step::Done {
        steps += 1;
    }
    println!("contacts sorted: {}, {steps} steps, {:?}", l.ids().len(), cost(&mut s, &mut c));
    let (mut n, mut at, query) = (0, 0, Query::new("ber"));
    loop {
        match l.look_up(&s, &query, &mut at) {
            Step::Item(_) => n += 1,
            Step::More => {}
            _ => break,
        }
    }
    println!("contacts by prefix: {n} found");
    let mut f = Find::new(Query::new("antenna inv"));
    let (mut n, mut steps, mut most) = (0, 0, 0);
    loop {
        steps += 1;
        let r = run(f.step(&mut s)).unwrap();
        most = most.max(cost(&mut s, &mut c).2);
        match r {
            Step::Item(_) => n += 1,
            Step::More => {}
            _ => break,
        }
    }
    println!("find: {n} hits, {steps} steps, at most {most} bytes read in one");

    // Edits without a pause for tidying, first of short records, then of the
    // longest that stay in one piece.
    for len in [80, 900] {
        let (mut all, mut worst) = ((0, 0, 0), (0, 0, 0));
        let edits = 6000;
        for i in 0..edits {
            let id = ids[x.below(ids.len())];
            let text = words(&mut x, 700);
            let result = if len == 80 {
                run(s.put(id, Class::new(Kind::EVENT), event(&mut x, i, &mut b), &mut env))
            } else {
                let e = Event { title: "x", notes: &text, ..Event::default() };
                run(s.put(ids[i % 100], Class::new(Kind::EVENT), e.encode(&mut b).unwrap(), &mut env))
            };
            result.unwrap();
            let d = cost(&mut s, &mut c);
            all = (all.0 + d.0, all.1 + d.1, all.2 + d.2);
            worst = (worst.0.max(d.0), worst.1.max(d.1), worst.2.max(d.2));
        }
        println!("{edits} edits of about {len}: {all:?}, worst single {worst:?} (page writes, erases, bytes read)");
        assert!(worst.1 <= 3, "a pause too long");
    }
    let u = s.usage();
    println!("{u:?}, memory {} KB", arena.kilobytes());
}

/// Room for one kind alone.
#[test]
fn one_kind_alone() {
    let mut arena = Room::new(48_000, 65_536, 768, 800_000);
    for kind in [Kind::EVENT, Kind::CONTACT] {
        let (mut env, mut x, mut b) = (TestEnv::new(), Random(43), vec![0; 2000]);
        let mut s = run(Store::mount(formatted(768), arena.memory(), 1)).unwrap().0;
        let mut n = 0;
        loop {
            let c = if kind == Kind::EVENT { event(&mut x, n, &mut b) } else { contact(&mut x, n, &mut b) };
            match run(s.add(Class::new(kind), c, &mut env)) {
                Ok(_) => n += 1,
                Err(e) => break assert_eq!(e, Error::Full),
            }
        }
        println!("{kind:?}: {n} fit alone, {:?}", s.usage());
        assert!(n > 10_000);
    }
}
