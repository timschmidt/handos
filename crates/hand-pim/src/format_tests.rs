//! Text formats: out and in again, files as other programs write them, damage.

use crate::ics::{IcsWriter, Item, ReadEvent};
use crate::lines::Problems;
use crate::record::*;
use crate::rule::{End, Rule};
use crate::store::Meta;
use crate::testing::Random;
use crate::time::{Date, Local};
use crate::zone::{Change, Summer, Zone, ZoneRule};
use crate::{csv, ics, notes, vcard};

fn here() -> ZoneRule {
    Zone::by_name("Europe/Berlin").unwrap().rule(&ZoneRule::UTC)
}

fn day(y: i32, m: u8, d: u8) -> i32 {
    Date::new(y, m, d).unwrap().number()
}

fn meta(id: u32, private: bool) -> Meta {
    Meta {
        id,
        kind: Kind::EVENT,
        category: 0,
        private,
        deleted: false,
        trashed: None,
        was_open: false,
        change: 1,
        modified: 1_798_000_000,
    }
}

/// Text with everything that needs care, without spaces at its ends.
fn nasty(x: &mut Random, max: usize) -> String {
    let bits = [
        "a",
        "B",
        " ",
        ",",
        ";",
        "\\",
        "\n",
        "\"",
        "é",
        "漢",
        ":",
        "=",
        "\\n",
        "END:VEVENT",
        "--",
        "ß",
        "'",
        "\t",
        "x-y",
    ];
    let s: String = (0..x.below(max + 1)).map(|_| bits[x.below(bits.len())]).collect();
    s.trim().to_string()
}

/// Feed a reader in pieces of changing size; `f` gets each item.
macro_rules! feed {
    ($reader:expr, $file:expr, $random:expr, $f:expr) => {{
        let mut rest: &[u8] = $file;
        while !rest.is_empty() {
            let n = (1 + $random.below(200)).min(rest.len());
            let mut part = &rest[..n];
            rest = &rest[n..];
            loop {
                let n = $reader.push(part);
                part = &part[n..];
                match $reader.item() {
                    Some(i) => $f(i),
                    None if part.is_empty() => break,
                    None => {}
                }
            }
        }
        $reader.end();
        while let Some(i) = $reader.item() {
            $f(i);
        }
    }};
}

fn events(file: &[u8], x: &mut Random, mut f: impl FnMut(ReadEvent)) -> Problems {
    let (mut a, mut b) = (vec![0; 40_000], vec![0; 40_000]);
    let mut r = ics::Reader::new(&mut a, &mut b, here());
    feed!(r, file, x, |i| if let Item::Event(e) = i {
        f(e)
    });
    r.problems
}

fn random_event<'a>(x: &mut Random, s: &'a [String; 4], days: &'a mut [u8]) -> Event<'a> {
    let rules: Vec<&str> = include_str!("../tests/data/recurrence.txt")
        .lines()
        .skip(1)
        .step_by(50)
        .map(|l| l.split(' ').nth(2).unwrap())
        .collect();
    let (days, more) = days.split_at_mut(32);
    let mut e = Event { title: &s[0], place: &s[1], notes: &s[2], uid: &s[3], ..Event::default() };
    e.start = Local::new(day(2026, 1, 1) + x.below(700) as i32, x.below(24) as u8, x.below(60) as u8);
    e.all_day = x.below(4) == 0;
    e.free = x.below(4) == 0;
    e.length = x.below(200_000) as u32;
    let names = ["America/New_York", "Africa/Cairo", "America/Nuuk", "Asia/Kolkata", "Australia/Lord_Howe"];
    e.zone = match x.below(8) {
        0 => Zone::Floating,
        1 => Zone::Utc,
        2 => Zone::Rule(ZoneRule {
            standard: -210,
            summer: Some(Summer {
                offset: -150,
                start: Change { month: 3, week: 2, weekday: 6, minute: 120 },
                end: Change { month: 11, week: 1, weekday: 6, minute: 120 },
            }),
        }),
        3 => Zone::Rule(ZoneRule::fixed(345)),
        _ => Zone::by_name(names[x.below(5)]).unwrap(),
    };
    if e.all_day {
        (e.start.secs, e.zone, e.length) = (0, Zone::Floating, (1 + x.below(5) as u32) * 86_400);
    }
    for _ in 0..x.below(4) {
        e.alarms.add([0, 5, 15, 1440, -30, 40_320][x.below(6)]);
    }
    match x.below(4) {
        0 => {
            let mut r = Rule::parse(rules[x.below(rules.len())]).unwrap();
            if (e.all_day || e.zone == Zone::Floating)
                && let End::Moment(t) = r.end
            {
                r.end = End::Day((t / 86_400) as i32);
            }
            e.rule = Some(r);
            let mut d: Vec<Exception> =
                (0..x.below(5)).map(|_| Exception { day: e.start.day + x.below(100) as i32, changed: false }).collect();
            d.sort();
            let (list, fits) = Exceptions::from_days(&d, days);
            assert!(fits);
            e.except = list;
        }
        1 => e.other_rule = "FREQ=HOURLY;INTERVAL=5",
        _ => {}
    }
    if x.below(4) == 0 {
        let day = |x: &mut Random| Exception { day: e.start.day + x.below(400) as i32, changed: false };
        let mut d: Vec<Exception> = (0..1 + x.below(5)).map(|_| day(x)).collect();
        d.sort();
        e.extra = Exceptions::from_days(&d, more).0;
    }
    e
}

#[test]
fn events_out_and_in() {
    let mut x = Random(21);
    let mut file = String::new();
    let mut w = IcsWriter::begin(&mut file, here()).unwrap();
    let mut stored = Vec::new();
    for i in 0..1200 {
        let s = [nasty(&mut x, 9), nasty(&mut x, 5), nasty(&mut x, 60), format!("u{i}")];
        let mut days = [0; 96];
        let e = random_event(&mut x, &s, &mut days);
        let category = nasty(&mut x, 3);
        w.event(&mut file, &meta(i, i % 5 == 0), &e, &category, None).unwrap();
        stored.push((e.encode(&mut [0; 2000]).unwrap().to_vec(), category, i % 5 == 0));
    }
    w.end(&mut file).unwrap();
    strict(&file);
    let mut n = 0;
    let p = events(file.as_bytes(), &mut x, |r| {
        let (want, category, private) = &stored[n];
        assert_eq!(r.event, Event::decode(want).unwrap(), "{n}");
        assert_eq!((r.category, r.private, r.cancelled, r.replaces), (category.as_str(), *private, false, None));
        assert_eq!(r.modified, Some(1_798_000_000));
        n += 1;
    });
    assert_eq!((n, p.skipped), (1200, 0));
    // Only the rule that cannot be followed is reported.
    assert_eq!(
        p.changed as usize,
        stored.iter().filter(|s| !Event::decode(&s.0).unwrap().other_rule.is_empty()).count()
    );
}

/// What every line of a file for other programs must keep to.
fn strict(file: &str) {
    for l in file.split_inclusive("\r\n") {
        assert!(l.ends_with("\r\n") && l.len() <= 77 && !l[..l.len() - 2].contains(['\r', '\n']), "{l:?}");
    }
}

#[test]
fn changed_occurrence_out_and_in() {
    let zone = Zone::by_name("Asia/Tokyo").unwrap();
    let start = Local::new(day(2026, 12, 7), 9, 30);
    let mut b = [0; 16];
    let except = Exceptions::default().with(Exception { day: start.day + 7, changed: true }, &mut b).unwrap();
    let rule = Rule::parse("FREQ=WEEKLY");
    let series = Event { title: "Call", start, zone, length: 1800, rule, except, ..Event::default() };
    let origin = Some(Origin { event: 7, day: start.day + 7 });
    let one =
        Event { title: "Later", start: Local { secs: 50_000, ..start }, zone: Zone::Utc, origin, ..Event::default() };
    let mut file = String::new();
    let mut w = IcsWriter::begin(&mut file, here()).unwrap();
    w.event(&mut file, &meta(7, false), &series, "", None).unwrap();
    w.event(&mut file, &meta(8, false), &one, "", Some((&series, 7))).unwrap();
    w.end(&mut file).unwrap();
    assert!(!file.contains("EXDATE") && file.matches("BEGIN:VTIMEZONE").count() == 1);
    let mut got = Vec::new();
    events(file.as_bytes(), &mut Random(1), |r| {
        got.push((r.event.uid.to_string(), r.replaces.map(|r| r.day_of(&series, &here()))))
    });
    assert_eq!(got, [("00000007@handos".into(), None), ("00000007@handos".into(), Some(start.day + 7))]);
}

/// In the style of Google, Outlook, Apple, and careless scripts.
#[test]
fn events_of_other_programs() {
    let file = include_bytes!("../tests/data/other.ics");
    let mut got = Vec::new();
    let p = events(file, &mut Random(2), |r| {
        let e = r.event;
        let (s, end) = e.span(e.start.day, &here());
        let all: Vec<i32> = e.days(e.start.day, e.start.day + 60, &here()).map(|d| d - e.start.day).collect();
        got.push(format!(
            "{}|{}|{}|{}|{}..{}|{:?}|{:?}|{}{}|{:?}",
            e.title,
            e.place,
            e.notes.replace('\n', "/"),
            r.category,
            Local::from_utc(s).as_utc(),
            end - s,
            all,
            e.alarms.as_slice(),
            if r.private { "private" } else { "" },
            if r.cancelled { "cancelled" } else { "" },
            r.replaces.map(|r| r.day - e.start.day),
        ));
    });
    let want: Vec<&str> = include_str!("../tests/data/other.txt").lines().collect();
    assert_eq!(got, want);
    assert_eq!(p, Problems { skipped: 1, changed: 2 });
}

#[test]
fn tasks_out_and_in() {
    let mut x = Random(22);
    let (mut cal, mut table) = (String::new(), String::new());
    let mut w = IcsWriter::begin(&mut cal, here()).unwrap();
    csv::write_head(&mut table).unwrap();
    let mut stored = Vec::new();
    for i in 0..1000u32 {
        let s = [format!("t{}", nasty(&mut x, 9)), nasty(&mut x, 40), format!("u{i}")];
        let mut t = Task { title: &s[0], notes: &s[1], uid: &s[2], priority: x.below(4) as u8, ..Task::default() };
        t.due = (x.below(2) == 0).then(|| day(2026, 1, 1) + x.below(999) as i32);
        t.done = (x.below(3) == 0).then(|| x.below(2) as u32 * 1_790_000_000);
        t.remind = (x.below(3) == 0).then(|| Local::new(day(2026, 5, 1), 9, x.below(60) as u8));
        t.rule = Rule::parse("FREQ=WEEKLY;BYDAY=MO,TH").filter(|_| x.below(4) == 0);
        let (category, private) = (nasty(&mut x, 3), x.below(5) == 0);
        w.task(&mut cal, &meta(i, private), &t, &category).unwrap();
        csv::write(&mut table, &meta(i, private), &t, &category).unwrap();
        stored.push((t.encode(&mut [0; 2000]).unwrap().to_vec(), category, private));
    }
    w.end(&mut cal).unwrap();
    strict(&cal);
    let (mut a, mut b) = (vec![0; 40_000], vec![0; 40_000]);
    let mut n = 0;
    let mut same = |task: Task, category: &str, private| {
        let (want, c, p) = &stored[n % 1000];
        assert_eq!((task, category, private), (Task::decode(want).unwrap(), c.as_str(), *p), "{n}");
        n += 1;
    };
    let mut r = ics::Reader::new(&mut a, &mut b, here());
    feed!(r, cal.as_bytes(), x, |i| if let Item::Task(t) = i {
        assert_eq!(t.modified, Some(1_798_000_000));
        same(t.task, t.category, t.private)
    });
    assert_eq!(r.problems, Problems::default());
    let mut r = csv::Reader::new(&mut a, &mut b);
    feed!(r, table.as_bytes(), x, |t: ics::ReadTask| {
        assert_eq!(t.modified, Some(1_798_000_000));
        same(t.task, t.category, t.private)
    });
    assert_eq!(r.problems, Problems::default());
    assert_eq!(n, 2000);
}

/// Extra days in all the forms of RFC 5545, 3.8.5.2.
#[test]
fn extra_days() {
    let file = "BEGIN:VEVENT\nUID:a\nDTSTART;TZID=Europe/Berlin:20261201T090000\n\
        RDATE;TZID=Europe/Berlin:20261203T090000,20261209T090000\nRDATE:20270701T070000Z\n\
        RDATE;TZID=Europe/Berlin;VALUE=PERIOD:20261205T090000/20261205T100000,20261206T090000/PT5H\nEND:VEVENT\n\
        BEGIN:VEVENT\nUID:b\nDTSTART;VALUE=DATE:20261201\nRDATE;VALUE=DATE:20261224\nEXDATE;VALUE=DATE:20261201\n\
        END:VEVENT\nBEGIN:VEVENT\nUID:c\nDTSTART:20261201T090000Z\nRDATE:20261202T150000Z\nEND:VEVENT\n";
    let mut got = Vec::new();
    let p = events(file.as_bytes(), &mut Random(5), |r| {
        let days = r.event.days(day(2026, 1, 1), day(2028, 1, 1), &here());
        got.push(days.map(|d| d - day(2026, 12, 1)).collect::<Vec<_>>());
    });
    assert_eq!(got, [vec![0, 2, 4, 5, 8, 212], vec![23], vec![0]]);
    // A day with a time of its own cannot be kept, and that is said.
    assert_eq!(p, Problems { skipped: 0, changed: 1 });
}

#[test]
fn tables_of_other_programs() {
    let read = |file: &str| {
        let (mut a, mut b, mut v) = ([0; 500], [0; 500], Vec::new());
        let mut r = csv::Reader::new(&mut a, &mut b);
        feed!(r, file.as_bytes(), Random(3), |t: ics::ReadTask| {
            let due = t.task.due.map(|d| d - day(2026, 12, 24));
            v.push(format!("{}|{}|{:?}|{:?}|{}", t.task.title, t.task.priority, due, t.task.done.is_some(), t.category))
        });
        (v, r.problems)
    };
    let (v, p) = read(
        "\u{feff}Status;Task;Due Date;List;Priority\nDone;\"Say \"\"hi\"\"; go\";24.12.2026;Home;High\
            \r\nopen;b;3/4/2026;;\n",
    );
    assert_eq!(v, ["Say \"hi\"; go|1|Some(0)|true|Home", "b|0|None|false|"]);
    assert_eq!(p, Problems { skipped: 0, changed: 1 });
    assert_eq!(read("Milk\nBread, two\n\nEggs").0, ["Milk|0|None|false|", "Bread|0|None|false|", "Eggs|0|None|false|"]);
    assert_eq!(read("name\tdue\nx\t2026/12/25").0, ["x|0|Some(1)|false|"]);
}

/// What a phone gets by a QR code: each line whole, as readers of codes do not
/// join them, and nothing that only HandOS knows.
fn short(c: &Contact) {
    for note in [true, false] {
        let mut file = String::new();
        vcard::write_short(&mut file, c, note).unwrap();
        assert!(file.split("\r\n").all(|l| !l.starts_with([' ', '\t'])), "{file}");
        let (mut a, mut b) = (vec![0; 40_000], vec![0; 40_000]);
        let mut r = vcard::Reader::new(&mut a, &mut b);
        r.push(file.as_bytes());
        r.end();
        let got = r.item().unwrap();
        let p = got.contact;
        assert_eq!((p.given, p.family, p.company), (c.given, c.family, c.company));
        assert_eq!((p.birthday, p.notes), (c.birthday, if note { c.notes } else { "" }));
        assert_eq!((p.star, got.category, got.private, got.modified), (false, "", false, None));
        let reach = |c: &Contact| -> Vec<_> {
            c.reach.iter().filter(|r| r.kind != ReachKind::Mesh).map(|r| (r.kind, r.value.to_string())).collect()
        };
        assert_eq!(reach(&p), reach(c));
        assert_eq!(p.reach.iter().filter(|r| r.kind == ReachKind::Mesh).count(), 0);
    }
}

#[test]
fn contacts_out_and_in() {
    let mut x = Random(23);
    for version in [vcard::Version::V3, vcard::Version::V4] {
        let mut file = String::new();
        let mut stored = Vec::new();
        for i in 0..800u32 {
            let mut s: Vec<String> = (0..11).map(|n| nasty(&mut x, if n == 8 { 60 } else { 6 })).collect();
            let kinds = [
                ReachKind::Phone,
                ReachKind::Email,
                ReachKind::Mesh,
                ReachKind::Address,
                ReachKind::Web,
                ReachKind::Other,
            ];
            let labels = [Label::None, Label::Mobile, Label::Home, Label::Work, Label::Main, Label::Fax, Label::Pager];
            let picked = [kinds[x.below(6)], kinds[x.below(6)], ReachKind::Address];
            for (kind, value) in picked.iter().zip(&mut s[5..8]) {
                let p: Vec<String> = (0..7).map(|_| nasty(&mut x, 3)).collect();
                if *kind == ReachKind::Address {
                    let [street, city, region, code, country, post_box, extra] = [0, 1, 2, 3, 4, 5, 6].map(|i| &*p[i]);
                    let a = Address { street, city, region, code, country, post_box, extra };
                    value.clear();
                    a.write(value).unwrap();
                    assert_eq!(Address::parse(value), a);
                }
            }
            let list: Vec<Reach> = s[5..8]
                .iter()
                .zip(picked)
                .filter(|(v, _)| !v.is_empty())
                .map(|(value, kind)| Reach { kind, label: labels[x.below(7)], value })
                .collect();
            let c = Contact {
                family: &s[0],
                given: &s[1],
                company: &s[2],
                nick: &s[3],
                prefix: &s[9],
                suffix: &s[10],
                job: &s[4],
                notes: &s[8],
                reach: Reaches::List(&list),
                birthday: (x.below(2) == 0).then(|| Birthday {
                    year: x.below(2) as i32 * 1985,
                    month: 2,
                    day: 1 + x.below(28) as u8,
                }),
                star: x.below(4) == 0,
                uid: "id-1",
            };
            // Without any name the full name is made up.
            if c.family.is_empty() && c.given.is_empty() {
                continue;
            }
            vcard::write(&mut file, version, &meta(i, i % 3 == 0), &c, &s[3]).unwrap();
            short(&c);
            stored.push((c.encode(&mut [0; 2000]).unwrap().to_vec(), s[3].clone(), i % 3 == 0));
        }
        strict(&file);
        let (mut a, mut b, mut n) = (vec![0; 40_000], vec![0; 40_000], 0);
        let mut r = vcard::Reader::new(&mut a, &mut b);
        feed!(r, file.as_bytes(), x, |c: vcard::ReadContact| {
            let (want, category, private) = &stored[n];
            assert_eq!(c.contact, Contact::decode(want).unwrap(), "{n}");
            assert_eq!((c.category, c.private), (category.as_str(), *private));
            assert_eq!(c.modified, Some(1_798_000_000));
            n += 1;
        });
        assert_eq!((n, r.problems), (stored.len(), Problems::default()));
    }
}

#[test]
fn contacts_of_other_programs() {
    let (mut a, mut b, mut got) = (vec![0; 5000], vec![0; 5000], Vec::new());
    let mut r = vcard::Reader::new(&mut a, &mut b);
    feed!(r, include_bytes!("../tests/data/other.vcf"), Random(4), |c: vcard::ReadContact| {
        let p = c.contact;
        let value = |r: &Reach| match r.kind {
            ReachKind::Address => Address::parse(r.value).lines().collect::<Vec<_>>().join("/"),
            _ => r.value.to_string(),
        };
        let reach: Vec<_> = p.reach.iter().map(|r| format!("{:?} {:?} {}", r.kind, r.label, value(&r))).collect();
        assert_eq!(p.prefix, if p.given == "Priya" { "Dr." } else { "" });
        if p.given == "Priya" {
            let a = p.reach.iter().find(|r| r.kind == ReachKind::Address).unwrap();
            let (street, city, code) = ("1 Hill Road", "Ferrow", "AB1 2CD");
            let want = Address { street, city, code, country: "United Kingdom", ..Address::default() };
            assert_eq!(Address::parse(a.value), want);
        }
        got.push(format!(
            "{}|{}|{}|{}|{:?}|{}|{}",
            p.family,
            p.given,
            p.company,
            reach.join(", "),
            p.birthday.map(|b| (b.year, b.month, b.day)),
            p.notes.replace('\n', "/"),
            c.category
        ));
    });
    let want: Vec<&str> = include_str!("../tests/data/other-vcf.txt").lines().collect();
    assert_eq!(got, want);
    assert_eq!(r.problems, Problems { skipped: 1, changed: 0 });
}

fn read_notes(file: &[u8], limit: usize, x: &mut Random) -> Vec<(String, String, bool, String)> {
    let mut b = vec![0; 2 * limit];
    let mut v = Vec::new();
    let mut r = notes::Reader::new(&mut b, limit);
    feed!(r, file, x, |n: notes::ReadNote| {
        // The date comes with the name, and only then.
        assert_eq!(n.modified, (!n.uid.is_empty()).then_some(1_798_000_000));
        v.push((n.text.into(), n.category.into(), n.private, n.uid.into()))
    });
    v
}

#[test]
fn notes_out_and_in() {
    let mut x = Random(24);
    for i in 0..3000 {
        let mut text = nasty(&mut x, 40);
        if i % 7 == 0 {
            text = format!("---\n{}{text}", ["", "tags: a\n---\n", "category: x\n---\n"][i % 3]);
        }
        let category = nasty(&mut x, 3).replace('\n', "");
        let (category, uid) = (category.trim(), ["", "u-1"][x.below(2)]);
        let mut file = String::new();
        notes::write(&mut file, &meta(1, i % 4 == 0), &text, category, uid).unwrap();
        if !text.is_empty() {
            assert_eq!(read_notes(file.as_bytes(), 20_000, &mut x), [(text, category.into(), i % 4 == 0, uid.into())]);
        }
    }
    let other = "\u{feff}---\r\ntags: [a]\r\n---\r\n# Title\r\n";
    assert_eq!(read_notes(other.as_bytes(), 500, &mut x)[0].0, "---\ntags: [a]\n---\n# Title\n");
    assert_eq!(read_notes(b"caf\xe9\n", 500, &mut x)[0].0, "café\n");
    // Latin-1 gets longer, but no note gets longer than the limit.
    let parts = read_notes(&b"\xe9t\xe9\n".repeat(300), 100, &mut x);
    assert!(parts.iter().all(|p| p.0.len() <= 100));
    assert_eq!(parts.iter().map(|p| &*p.0).collect::<String>(), "été\n".repeat(300));
    let long = "Zeile für Zeile\n".repeat(200);
    let parts = read_notes(long.as_bytes(), 1000, &mut x);
    assert!(parts.len() == 4 && parts.iter().map(|p| p.0.as_str()).collect::<String>() == long, "{}", parts.len());
    let long = "漢".repeat(2000);
    assert_eq!(read_notes(long.as_bytes(), 1000, &mut x).iter().map(|p| p.0.as_str()).collect::<String>(), long);
    let mut b = [0; 100];
    assert_eq!(notes::file_name("# a/b: c?.", &mut b), "# a b  c.md");
    assert_eq!(notes::file_name("...", &mut b), "Note.md");
}

#[test]
fn damaged_files() {
    let mut x = Random(25);
    let files: [&[u8]; 3] = [
        include_bytes!("../tests/data/other.ics"),
        include_bytes!("../tests/data/other.vcf"),
        b"title,done,due\n\"a\"\"b\",x,2026-12-24\n",
    ];
    for round in 0..6000 {
        let mut f = files[round % 3].to_vec();
        for _ in 0..x.below(8) {
            let at = x.below(f.len());
            match x.below(3) {
                0 => f[at] = x.next() as u8,
                1 => drop(f.drain(at..(at + x.below(40)).min(f.len()))),
                _ => f.insert(at, b"\n;:,\"=\\\0\xc3"[x.below(9)]),
            }
            if f.is_empty() {
                f.push(0);
            }
        }
        // Also with hardly any room.
        let size = [40, 300, 9000][x.below(3)];
        let (mut a, mut b) = (vec![0; size], vec![0; size]);
        let mut out = vec![0; 20_000];
        let mut r = ics::Reader::new(&mut a, &mut b, here());
        feed!(r, &f, x, |i| match i {
            Item::Event(e) => {
                let e = Event::decode(e.event.encode(&mut out).unwrap()).unwrap();
                e.days(e.start.day, e.start.day.saturating_add(400), &here()).take(50).for_each(drop);
            }
            Item::Task(t) => assert!(t.task.encode(&mut out).is_ok()),
        });
        let mut r = vcard::Reader::new(&mut a, &mut b);
        feed!(r, &f, x, |c: vcard::ReadContact| assert!(c.contact.encode(&mut out).is_ok()));
        let mut r = csv::Reader::new(&mut a, &mut b);
        feed!(r, &f, x, |t: ics::ReadTask| assert!(t.task.encode(&mut out).is_ok()));
        read_notes(&f, size, &mut x);
    }
}

/// Writes files for `tools/interop.py`, which reads them with other libraries.
#[test]
#[ignore = "run by tools/interop.py"]
fn export_for_interop() {
    let dir = std::env::var("HAND_PIM_OUT").unwrap();
    let mut x = Random(26);
    let (mut file, mut want) = (String::new(), String::new());
    let mut w = IcsWriter::begin(&mut file, here()).unwrap();
    for i in 0..600 {
        let s = [format!("t{}", nasty(&mut x, 9)), nasty(&mut x, 5), nasty(&mut x, 60), format!("u{i}")];
        let mut days = [0; 96];
        let e = Event { other_rule: "", ..random_event(&mut x, &s, &mut days) };
        w.event(&mut file, &meta(i, false), &e, "", None).unwrap();
        let first = e.days(e.start.day, day(2045, 1, 1), &here()).take(12);
        let times: Vec<String> =
            first.map(|d| if e.all_day { d.to_string() } else { e.span(d, &here()).0.to_string() }).collect();
        want += &format!("{}\t{}\t{}\t{:?}\t{:?}\n", e.uid, e.length, times.join(","), e.title, e.notes);
    }
    w.end(&mut file).unwrap();
    std::fs::write(format!("{dir}/out.ics"), file).unwrap();
    std::fs::write(format!("{dir}/out.txt"), want).unwrap();
    for (name, version) in [("3", vcard::Version::V3), ("4", vcard::Version::V4)] {
        let (mut file, mut want) = (String::new(), String::new());
        for i in 0..300 {
            let s = [format!("f{}", nasty(&mut x, 5)), nasty(&mut x, 5), nasty(&mut x, 30)];
            let more: Vec<String> = (0..9).map(|_| nasty(&mut x, 4)).collect();
            let more = more.into_iter().enumerate().map(|(i, s)| if i == 2 { format!("s{s}") } else { s });
            let more: Vec<String> = more.collect();
            let [street, city, region, code, country, post_box, extra] = [2, 3, 4, 5, 6, 7, 8].map(|i| &*more[i]);
            let a = Address { street, city, region, code, country, post_box, extra };
            let mut address = String::new();
            a.write(&mut address).unwrap();
            let list = [
                Reach { kind: ReachKind::Phone, label: Label::Work, value: "+49 30 1234" },
                Reach { kind: ReachKind::Address, label: Label::Home, value: &address },
            ];
            let c = Contact {
                family: &s[0],
                given: &s[1],
                notes: &s[2],
                prefix: &more[0],
                suffix: &more[1],
                reach: Reaches::List(&list),
                ..Contact::default()
            };
            vcard::write(&mut file, version, &meta(i, false), &c, "").unwrap();
            let row: Vec<String> = s.iter().chain(&more).map(|f| format!("{f:?}")).collect();
            want += &format!("{}\n", row.join("\t"));
        }
        std::fs::write(format!("{dir}/out{name}.vcf"), file).unwrap();
        std::fs::write(format!("{dir}/out{name}.txt"), want).unwrap();
    }
}

/// Dates and lengths at the ends of what can be written, in every place.
#[test]
fn extreme_numbers_in_files() {
    let days = ["00010101", "99991231", "19000101", "21001231", "20270105", "00000101", "99999999"];
    let times = ["", "T000000", "T235959", "T235960Z", "T235959Z", "T000000Z", "T999999Z"];
    let spans =
        ["PT0S", "P999999999W", "-P999999999W", "P999999999DT999999999H", "-PT999999999S", "P36500D", "PT1S", "-P1D"];
    let rules = [
        "FREQ=DAILY;INTERVAL=65535",
        "FREQ=YEARLY;INTERVAL=65535;COUNT=4294967295",
        "FREQ=WEEKLY;UNTIL=99991231T235959Z",
        "FREQ=MONTHLY;BYDAY=-5SU;UNTIL=00010101",
        "FREQ=DAILY;BYSETPOS=-366;BYMONTHDAY=-31",
    ];
    let mut x = Random(77);
    let (mut a, mut b, mut out) = (vec![0; 9000], vec![0; 9000], vec![0; 20_000]);
    let mut read = 0;
    for _ in 0..4000 {
        let mut when = || format!("{}{}", days[x.below(days.len())], times[x.below(times.len())]);
        let (start, end, day, extra, stamp) = (when(), when(), when(), when(), when());
        let (span, lead) = (spans[x.below(spans.len())], spans[x.below(spans.len())]);
        let (rule, offset) = (rules[x.below(rules.len())], ["+2359", "-2359", "+0100", "+9999"][x.below(4)]);
        let last = if x.below(2) == 0 { format!("DTEND:{end}") } else { format!("DURATION:{span}") };
        let zone = if x.below(3) == 0 { ";TZID=odd" } else { "" };
        let alarm = format!("BEGIN:VALARM\r\nTRIGGER:{lead}\r\nEND:VALARM\r\nLAST-MODIFIED:{stamp}\r\n");
        let f = format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VTIMEZONE\r\nTZID:odd\r\nBEGIN:STANDARD\r\nDTSTART:{day}\r\n\
             TZOFFSETFROM:{offset}\r\nTZOFFSETTO:{offset}\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n\
             BEGIN:VEVENT\r\nDTSTART{zone}:{start}\r\n{last}\r\nRRULE:{rule}\r\nEXDATE:{day}\r\nRDATE:{extra}\r\n\
             RECURRENCE-ID:{day}\r\n{alarm}END:VEVENT\r\n\
             BEGIN:VTODO\r\nSUMMARY:t\r\nDTSTART:{start}\r\nDUE{zone}:{end}\r\nCOMPLETED:{stamp}\r\nRRULE:{rule}\r\n\
             {alarm}END:VTODO\r\nEND:VCALENDAR\r\n"
        );
        let mut r = ics::Reader::new(&mut a, &mut b, here());
        feed!(r, f.as_bytes(), x, |i| match i {
            Item::Event(e) => {
                read += 1;
                _ = e.replaces.as_ref().map(|r| r.day_of(&e.event, &here()));
                let Ok(content) = e.event.encode(&mut out) else { return };
                let e = Event::decode(content).unwrap();
                e.days(e.start.day, e.start.day.saturating_add(400), &here()).take(50).for_each(drop);
                let mut text = String::new();
                IcsWriter::begin(&mut text, here()).unwrap().event(&mut text, &meta(1, false), &e, "", None).unwrap();
            }
            Item::Task(t) => {
                read += 1;
                let Ok(content) = t.task.encode(&mut out) else { return };
                let t = Task::decode(content).unwrap();
                let mut text = String::new();
                IcsWriter::begin(&mut text, here()).unwrap().task(&mut text, &meta(1, false), &t, "").unwrap();
            }
        });
    }
    assert!(read > 3000, "{read}");
}
