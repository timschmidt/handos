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
struct Ram(Vec<crate::index::Slot>, Vec<u16>, Vec<Sector>, Vec<u8>, Box<Work>);

impl Ram {
    fn new(slots: usize, buckets: usize, sectors: usize, names: usize) -> Self {
        let slots = vec![crate::index::Slot::EMPTY; slots];
        Ram(slots, vec![0; buckets], vec![Sector::NEW; sectors], vec![0; names], Box::new(Work::NEW))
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

/// The planned numbers in the partition of 5 MB, and notes until it is full.
#[test]
fn five_megabytes() {
    const SECTORS: usize = 1280;
    let mut arena = Ram::new(36_000, 48_000, SECTORS, 330_000);
    println!("memory {} KB", arena.kilobytes());
    let mut env = TestEnv::new();
    let mut x = Random(42);
    let mut b = vec![0; MAX_CONTENT];
    let mut s = run(Store::mount(formatted(SECTORS), arena.memory(), 1)).unwrap().0;
    let (mut ids, mut needed) = (Vec::new(), Room::default());
    for i in 0..20_000 {
        let mut add = |kind, c: &[u8]| {
            needed = needed.and(Room::of(Class::new(kind), c));
            run(s.add(Class::new(kind), c, &mut env)).unwrap()
        };
        ids.push(add(Kind::EVENT, event(&mut x, i, &mut b)));
        if i % 2 == 0 {
            add(Kind::CONTACT, contact(&mut x, i, &mut b));
        }
        if i % 20 == 0 {
            let title = words(&mut x, 30);
            let t = Task { title: &title, due: Some(20_000 + i as i32 % 500), ..Task::default() };
            add(Kind::TASK, t.encode(&mut b).unwrap());
        }
    }
    println!("without notes: {needed:?}, left {:?}", s.room());
    // One note in fifty is as long as can be, the others up to 2 KB.
    let (mut notes, mut bytes) = (0, 0);
    let missing = loop {
        let n = if notes % 50 == 0 { 32 * 1024 - 20 } else { 100 + x.below(1900) };
        let text = words(&mut x, n);
        let c = Note { text: &text, uid: "" }.encode(&mut b).unwrap();
        let class = Class::new(Kind::NOTE);
        let before = (s.room(), s.change(), s.flash().steps);
        match run(s.add(class, c, &mut env)) {
            Ok(_) => (notes, bytes) = (notes + 1, bytes + text.len()),
            Err(Error::Full(missing)) => {
                // Known before, and nothing has been written.
                assert_eq!(s.fits(Room::of(class, c)), Err(Error::Full(missing)));
                assert_eq!((s.room(), s.change(), s.flash().steps), before);
                break missing;
            }
            Err(e) => panic!("{e:?}"),
        }
    };
    println!("{notes} notes, {} KB of text; the next needs {missing:?} more", bytes / 1024);
    assert!(bytes > 1200 * 1024);
    println!("{:?}, left {:?}", s.usage(), s.room());
    let f = s.flash().clone();
    let before = (f.reads, f.read_bytes);
    let (mut s, r) = run(Store::mount(f, arena.memory(), 1)).unwrap();
    assert_eq!(r, Report::default());
    let f = s.flash();
    println!("start: {} reads, {} KB", f.reads - before.0, (f.read_bytes - before.1) / 1024);
    for (kind, n) in [(Kind::EVENT, 20_000), (Kind::CONTACT, 10_000), (Kind::TASK, 1000), (Kind::NOTE, notes)] {
        assert_eq!(s.count_of(kind), n);
    }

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
                run(s.put(ids[i % 20], Class::new(Kind::EVENT), e.encode(&mut b).unwrap(), &mut env))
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
    println!("{u:?}");
}

/// What it takes to make sure that a note written openly is gone, in a store
/// that is nearly full of others.
#[test]
fn cost_of_making_private() {
    const SECTORS: usize = 1280;
    let mut arena = Ram::new(12_000, 16_000, SECTORS, 1000);
    let mut s = run(Store::mount(formatted(SECTORS), arena.memory(), 1)).unwrap().0;
    let (mut env, mut x, mut c) = (TestEnv::new(), Random(43), (0, 0, 0));
    run(s.unlock(&[1; 32], &mut env)).unwrap();
    while run(s.wipe()).unwrap() {}
    let ids: Vec<u32> = (0..5000)
        .map(|_| {
            let text = words(&mut x, 700);
            run(s.add(Class::new(Kind::NOTE), text.as_bytes(), &mut env)).unwrap()
        })
        .collect();
    // Each version of the note ends up in a sector of its own.
    let note = ids[7];
    for i in 0..200 {
        run(s.put(note, Class::new(Kind::NOTE), format!("\x01WOMBAT {i}").as_bytes(), &mut env)).unwrap();
        for _ in 0..5 {
            let (id, text) = (ids[10 + x.below(4000)], words(&mut x, 700));
            run(s.put(id, Class::new(Kind::NOTE), text.as_bytes(), &mut env)).unwrap();
        }
    }
    let copies = |s: &S| s.flash().data.windows(6).filter(|w| *w == b"WOMBAT").count();
    let before = copies(&s);
    cost(&mut s, &mut c);
    let private = Class { private: true, ..Class::new(Kind::NOTE) };
    run(s.put(note, private, b"\x01WOMBAT", &mut env)).unwrap();
    println!("the edit: {:?} (page writes, erases, bytes read)", cost(&mut s, &mut c));
    while run(s.wipe()).unwrap() {}
    let d = cost(&mut s, &mut c);
    println!("{before} copies in {SECTORS} sectors: {d:?}");
    assert!(before > 100 && copies(&s) == 0 && d.1 == 0 && s.remains() == Remains::Gone);
}

/// 5,000 messages in a partition of their own.
#[test]
fn five_thousand_messages() {
    use crate::messages::*;
    const SECTORS: usize = 256;
    let mut env = TestEnv::new();
    for (name, long) in [("short", 60), ("long", 240)] {
        let mut arena = Ram::new(7000, 9400, SECTORS, 0);
        let (mut x, mut b) = (Random(44), vec![0; 2 * MAX_CONTENT]);
        let mut m = run(Messages::mount(formatted(SECTORS), arena.memory(), Keep::default())).unwrap().0;
        run(m.open(&[1; 32], &mut env)).unwrap();
        let chats: Vec<u32> = (0..300u32)
            .map(|i| {
                let (address, name) = (i.to_le_bytes().repeat(8), words(&mut x, 10));
                let c = Chat { network: 1, address: &address, name: &name, data: &[1; 152], ..Chat::default() };
                run(m.put_chat(None, &c, &mut b, &mut env)).unwrap()
            })
            .collect();
        let empty = m.store().usage().live;
        let mut bytes = 0;
        let (mut c, mut worst) = ((0, 0, 0), (0, 0, 0));
        let erases = |m: &mut Messages<Flash>| m.store().flash().erases.iter().sum::<u32>();
        let mut before = (0, 0);
        for i in 0..12_000 {
            let n = 1 + x.below(long);
            let text = words(&mut x, n);
            let text = &text[..text.len().min(240)];
            bytes += text.len();
            // Half of all in one channel.
            let one = Message {
                chat: if i % 2 == 0 { chats[0] } else { chats[x.below(300)] },
                author: if i % 2 == 0 { Author::Claimed("Lindqvist") } else { Author::Partner },
                text,
                at: 1_800_000_000 + i,
                sent_at: 1_800_000_000 + i,
                rssi_dbm: Some(-90),
                snr_quarter_db: Some(12),
                hops: Some(2),
                ..Message::default()
            };
            cost(m.store(), &mut c);
            run(m.post(&one, &mut b, &mut env)).unwrap();
            let d = cost(m.store(), &mut c);
            worst = (worst.0.max(d.0), worst.1.max(d.1), worst.2.max(d.2));
            while i % 10 == 0 && run(m.tidy()).unwrap() {}
            if i == 7000 {
                before = (erases(&mut m), m.dropped);
            }
        }
        let n = m.store().count_of(Kind::MESSAGE);
        let (live, limit) = (m.store().usage().live - empty, m.store().usage().limit);
        println!(
            "{name}: {n} messages of {} letters kept, {} dropped, {} bytes each, {empty} for 300 chats, limit {}",
            bytes / 12_000,
            m.dropped,
            live / n,
            limit,
        );
        println!("  worst single: {worst:?}; {} erases for {} more", erases(&mut m) - before.0, m.dropped - before.1);
        assert!(if long == 60 { n == 5000 } else { n > 3000 });
        assert_eq!((0..).map_while(|n| m.store().nth(n)).filter(|e| e.deleted && e.record).count(), 0);
        let f = m.store().flash().clone();
        let reads = (f.reads, f.read_bytes);
        let (mut m, _) = run(Messages::mount(f, arena.memory(), Keep::default())).unwrap();
        run(m.open(&[1; 32], &mut env)).unwrap();
        let f = m.store().flash();
        println!("  start: {} reads, {} KB", f.reads - reads.0, (f.read_bytes - reads.1) / 1024);
        let mut lines = vec![Line::default(); 300];
        assert_eq!(m.overview(&mut lines).len(), 300);
        let mut ids = vec![0; 5000];
        let mut l = Messages::<Flash>::thread(chats[0], &mut ids);
        while l.step(m.store()) != Step::Done {}
        assert!(l.ids().len() > n / 3 && l.ids().is_sorted());
        println!("  memory {} KB", arena.kilobytes());
    }
}
