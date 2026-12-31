//! The whole sync with a real store on the other side.

use crate::backup;
use crate::convert::title;
use crate::disk;
use crate::flash::{Random, TEARS, TestEnv};
use crate::get;
use crate::plan::What;
use crate::port::Port;
use crate::put;
use crate::state::{Backup, State};
use crate::sync::{Options, Place, Report, sync};
use crate::testing::*;
use crate::trouble::Trouble;
use hand_pim::calendar::{Scratch as Room, change_occurrence};
use hand_pim::record::*;
use hand_pim::rule::Rule;
use hand_pim::store::{Arena, Class, MAX_CONTENT};
use hand_pim::time::Local;
use hand_pim::zone::Zone;
use hand_sync::{Client, Done, Error, Fetch, Key, Memory, Name, New, pair, serve};
use hand_testkit::Scratch;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

const NOW: u64 = 1_798_100_000;

fn me() -> New {
    New { computer: [5; 16], name: Name::new("desk"), replica: 0 }
}

fn place(dir: &Path) -> Place {
    let p = Place { folder: dir.join("folder"), state: dir.join("state") };
    disk::make_dir(&p.folder).unwrap();
    disk::make_dir(&p.state).unwrap();
    p
}

fn paired(d: &mut Device, x: &mut Random) -> Key {
    let code = d.show_code();
    let cable = Cable::new(1 << 16);
    let (us, them) = cable.ends();
    let (mut a, mut b) = (Box::new(Memory::NEW), Box::new(Memory::NEW));
    let (r, _) = both(&cable, pair(us, &code, &me(), &bytes(x), &mut a), serve(them, d, &mut b));
    d.pairing = None;
    r.unwrap_or_else(|e| panic!("{e:?}")).key
}

type Ends = (Result<Report, Trouble>, Result<Done, Error>);

fn over(cable: &Cable, d: &mut Device, key: &Key, p: &Place, options: Options, seed: u64) -> Ends {
    let (us, them) = cable.ends();
    let mut x = Random(seed);
    let ours = async {
        let mut m = Box::new(Memory::NEW);
        let (c, started) = Client::open(us, key, &me(), false, &bytes(&mut x), &mut m).await?;
        sync(c, started, p, options, NOW + seed).await
    };
    both(cable, ours, serve(them, d, &mut Box::new(Memory::NEW)))
}

fn go(d: &mut Device, key: &Key, p: &Place) -> Report {
    let (r, done) = over(&Cable::new(1 << 16), d, key, p, Options::default(), 1);
    done.unwrap();
    r.unwrap_or_else(|e| panic!("{e}"))
}

/// Nothing is left to do, on either side.
#[track_caller]
fn quiet(d: &mut Device, key: &Key, p: &Place) {
    let (files, steps) = (tree(&p.folder), d.store.flash().steps);
    let state = State::load(&p.state_file()).unwrap();
    let r = go(d, key, p);
    assert!(r.lines.iter().all(|l| matches!(l.what, What::Held(_))), "{:?}", r.lines);
    assert_eq!((tree(&p.folder), r.backup), (files, None));
    assert_eq!(State::load(&p.state_file()).unwrap().records, state.records);
    assert!(d.store.flash().steps < steps + 8, "only the partner's record is written");
}

fn tree(dir: &Path) -> BTreeMap<String, String> {
    let mut all = BTreeMap::new();
    let mut dirs = vec![dir.to_owned()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if !path.ends_with(".handsync.tmp") {
                let name = path.strip_prefix(dir).unwrap().to_str().unwrap().to_owned();
                all.insert(name, String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned());
            }
        }
    }
    all
}

fn copy_tree(from: &Path, to: &Path) {
    if to.exists() {
        std::fs::remove_dir_all(to).unwrap();
    }
    std::fs::create_dir_all(to).unwrap();
    for (name, _) in tree(from) {
        std::fs::create_dir_all(to.join(&name).parent().unwrap()).unwrap();
        std::fs::copy(from.join(&name), to.join(&name)).unwrap();
    }
}

/// Everything on the device that a sync knows of, without counters.
fn records(d: &mut Device) -> BTreeMap<u32, (Class, Vec<u8>)> {
    let ids: Vec<u32> = (0..).map_while(|i| d.store.nth(i)).filter(|e| e.record && !e.deleted).map(|e| e.id).collect();
    let mut buf = vec![0; MAX_CONTENT];
    let mut all = BTreeMap::new();
    for id in ids {
        let (m, c) = run(d.store.read(id, &mut buf)).unwrap();
        if hand_pim::sync::travels(id, m.kind) {
            all.insert(id, (Class { kind: m.kind, category: m.category, private: m.private }, c.to_vec()));
        }
    }
    all
}

/// The titles on the device, each as often as it is there.
fn titles(d: &mut Device) -> Vec<String> {
    let all = records(d).into_values().filter(|(c, _)| c.kind != Kind::SYSTEM);
    let mut t: Vec<String> = all.map(|(c, content)| title(c.kind, &content)).collect();
    t.sort();
    t
}

fn encoded(f: impl FnOnce(&mut [u8]) -> usize) -> Vec<u8> {
    let mut b = vec![0; MAX_CONTENT];
    let n = f(&mut b);
    b.truncate(n);
    b
}

fn note(text: &str) -> Vec<u8> {
    encoded(|b| Note { text, uid: "" }.encode(b).unwrap().len())
}

fn event(title: &str, day: i32, rule: Option<&str>) -> Vec<u8> {
    let rule = rule.map(|r| Rule::parse(r).unwrap());
    let start = Local::new(day, 9, 30);
    encoded(|b| Event { title, start, length: 3600, rule, ..Event::default() }.encode(b).unwrap().len())
}

fn contact(family: &str) -> Vec<u8> {
    encoded(|b| Contact { family, given: "Ada", ..Contact::default() }.encode(b).unwrap().len())
}

fn task(title: &str) -> Vec<u8> {
    let remind = Some(Local::new(20_820, 8, 0));
    encoded(|b| Task { title, remind, due: Some(20_820), ..Task::default() }.encode(b).unwrap().len())
}

fn add(d: &mut Device, kind: Kind, category: u8, content: &[u8]) -> u32 {
    run(d.store.add(Class { category, ..Class::new(kind) }, content, &mut d.env)).unwrap()
}

fn put(d: &mut Device, id: u32, content: &[u8]) {
    let m = run(d.store.meta(id)).unwrap();
    let class = Class { kind: m.kind, category: m.category, private: m.private };
    run(d.store.put(id, class, content, &mut d.env)).unwrap();
}

/// Replace text in a file of the folder, where it must be.
#[track_caller]
fn alter(p: &Place, file: &str, from: &str, to: &str) {
    let path = p.folder.join(file);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(from), "{from} not in {text}");
    std::fs::write(path, text.replacen(from, to, 1)).unwrap();
}

fn file(p: &Place, name: &str) -> String {
    std::fs::read_to_string(p.folder.join(name)).unwrap_or_default()
}

const DAILY: &str = "FREQ=DAILY;COUNT=10";

struct Bench<'m> {
    d: Device<'m>,
    key: Key,
    p: Place,
}

/// A device with one of everything, and a folder with things of its own.
fn bench<'m>(arena: &'m mut Small, dir: &Path) -> (Bench<'m>, BTreeMap<&'static str, u32>) {
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    run(d.store.set_category_name(1, "Work", &mut d.env)).unwrap();
    let mut ids = BTreeMap::new();
    ids.insert("series", add(&mut d, Kind::EVENT, 1, &event("Standup", 20_815, Some(DAILY))));
    let one = Event { title: "Standup late", start: Local::new(20_817, 11, 0), length: 1800, ..Event::default() };
    let mut room = Box::new(Room::NEW);
    let late = run(change_occurrence(&mut d.store, ids["series"], 20_817, &one, &mut room, &mut d.env)).unwrap();
    ids.insert("late", late);
    ids.insert("dentist", add(&mut d, Kind::EVENT, 0, &event("Dentist", 20_816, None)));
    ids.insert("lunch", add(&mut d, Kind::EVENT, 0, &event("Lunch", 20_818, None)));
    ids.insert("ada", add(&mut d, Kind::CONTACT, 1, &contact("Lovelace")));
    ids.insert("bob", add(&mut d, Kind::CONTACT, 0, &contact("Bobson")));
    ids.insert("milk", add(&mut d, Kind::TASK, 0, &task("Buy milk")));
    ids.insert("rent", add(&mut d, Kind::TASK, 1, &task("Pay rent")));
    ids.insert("plan", add(&mut d, Kind::NOTE, 1, &note("Plan\nfirst\n")));
    ids.insert("list", add(&mut d, Kind::NOTE, 0, &note("List\none\n")));
    let key = paired(&mut d, &mut Random(3));
    let p = place(dir);
    std::fs::write(
        p.folder.join("Calendar.ics"),
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nX-WR-CALNAME:Mine\r\nBEGIN:VEVENT\r\nUID:abc@elsewhere\r\n\
         DTSTART:20261230T100000Z\r\nSUMMARY:Opera\r\nX-SEAT:14b\r\nCATEGORIES:Fun\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\n\
         DTSTART;VALUE=DATE:20270101\r\nSUMMARY:New year\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
    std::fs::create_dir(p.folder.join("Notes")).unwrap();
    std::fs::write(p.folder.join("Notes/recipe.md"), "Soup\nwater\n").unwrap();
    std::fs::write(
        p.folder.join("Contacts.vcf"),
        "BEGIN:VCARD\nVERSION:3.0\nN:Hopper;Grace;;;\nFN:Grace Hopper\nPHOTO:abc\nEND:VCARD\n",
    )
    .unwrap();
    (Bench { d, key, p }, ids)
}

/// Changes on both sides, of all sorts.
fn edits(b: &mut Bench, ids: &BTreeMap<&str, u32>) {
    let Bench { d, p, .. } = b;
    // One side only.
    put(d, ids["dentist"], &event("Dentist moved", 20_819, None));
    alter(p, "Calendar.ics", "SUMMARY:Lunch", "SUMMARY:Long lunch");
    alter(p, "Contacts.vcf", "N:Bobson", "N:Bobsen");
    // Both.
    put(d, ids["milk"], &task("Buy oat milk"));
    alter(p, "Tasks.ics", "SUMMARY:Buy milk", "SUMMARY:Buy two milk");
    put(d, ids["plan"], &note("Plan\nsecond\n"));
    std::fs::write(p.folder.join("Notes/Plan.md"), "Plan\nthird\n").unwrap();
    // Deleted here, there, and one that was changed on the other side.
    run(d.store.trash(ids["list"], &[], &mut d.env)).unwrap();
    std::fs::remove_file(p.folder.join("Notes/recipe.md")).unwrap();
    run(d.store.trash(ids["rent"], &[], &mut d.env)).unwrap();
    alter(p, "Tasks.ics", "SUMMARY:Pay rent", "SUMMARY:Pay rent now");
    // The series: another title there, another day changed here.
    let one = Event { title: "Standup early", start: Local::new(20_819, 8, 0), length: 1800, ..Event::default() };
    let mut room = Box::new(Room::NEW);
    run(change_occurrence(&mut d.store, ids["series"], 20_819, &one, &mut room, &mut d.env)).unwrap();
    alter(p, "Calendar.ics", "SUMMARY:Standup\r\n", "SUMMARY:Morning\r\n");
    // New ones.
    add(d, Kind::NOTE, 0, &note("Plan\nanother of that name\n"));
    alter(p, "Tasks.ics", "END:VCALENDAR", "BEGIN:VTODO\r\nSUMMARY:Without a name\r\nEND:VTODO\r\nEND:VCALENDAR");
}

#[test]
fn all_sorts_of_changes() {
    let (mut arena, dir) = (small(), Scratch::new("sorts"));
    let (mut b, ids) = bench(&mut arena, &dir);
    let r = go(&mut b.d, &b.key, &b.p);
    assert_eq!((r.again, r.left_out, r.lines.len()), (false, false, 14), "{:#?}", r.lines);
    quiet(&mut b.d, &b.key, &b.p);
    let cal = file(&b.p, "Calendar.ics");
    // What was there stays, line by line; the entry without a name got one.
    assert!(cal.contains("X-WR-CALNAME:Mine\r\n") && cal.contains("UID:abc@elsewhere\r\nDTSTART:20261230T100000Z"));
    assert!(cal.contains("X-SEAT:14b") && cal.matches("BEGIN:VEVENT").count() == 6 && cal.matches("UID:").count() == 6);
    assert!(file(&b.p, "Contacts.vcf").contains("PHOTO:abc"));
    assert_eq!(file(&b.p, "Notes/Plan.md"), "---\ncategory: Work\n---\nPlan\nfirst\n");
    let mut buf = [0; hand_pim::store::BODY];
    // `Fun` was not known on the device.
    assert_eq!(run(b.d.store.category_name_of(Kind::EVENT, 2, &mut buf)).unwrap(), "Fun");
    assert_eq!(titles(&mut b.d).len(), 13 + 1);

    edits(&mut b, &ids);
    let r = go(&mut b.d, &b.key, &b.p);
    let what = |w| r.lines.iter().filter(|l| l.what == w).map(|l| &l.title[..]).collect::<Vec<_>>();
    assert_eq!(what(What::Both), ["Buy two milk", "Plan"]);
    assert_eq!(what(What::Back), ["Pay rent now"]);
    assert_eq!(what(What::Merged), ["Standup (2026-12-28)"]);
    assert_eq!(what(What::DeletedThere), ["Soup"]);
    assert_eq!(what(What::DeletedHere), ["List"]);
    assert_eq!(what(What::NewThere), ["Without a name"]);
    assert_eq!(what(What::NewHere).len(), 2, "{:?}", what(What::NewHere));
    assert_eq!(what(What::ChangedThere).len(), 2);
    assert_eq!(what(What::ChangedHere), ["Dentist moved (2027-01-01)"]);
    quiet(&mut b.d, &b.key, &b.p);
    check_edited(&mut b, &ids);
    // Backups: before the first and before the second.
    assert_eq!(backup::list(&b.p).unwrap().len(), 2);
}

/// After [`edits`] and a sync, cut or not.
fn check_edited(b: &mut Bench, ids: &BTreeMap<&str, u32>) {
    let t = titles(&mut b.d);
    let want = [
        "Ada Bobsen",
        "Ada Lovelace",
        "Buy oat milk",
        "Buy two milk",
        "Dentist moved (2027-01-01)",
        "Grace Hopper",
        "Long lunch (2026-12-31)",
        "Morning (2026-12-28)",
        "New year (2027-01-01)",
        "Opera (2026-12-30)",
        "Pay rent now",
        "Plan",
        "Plan",
        "Plan",
        "Standup early (2027-01-01)",
        "Standup late (2026-12-30)",
        "Without a name",
    ];
    assert_eq!(t, want);
    let all = records(&mut b.d);
    let series = Event::decode(&all[&ids["series"]].1).unwrap();
    assert_eq!(series.except.iter().map(|e| (e.day, e.changed)).collect::<Vec<_>>(), [(20_817, true), (20_819, true)]);
    let notes: BTreeSet<&str> =
        all.values().filter(|r| r.0.kind == Kind::NOTE).map(|r| Note::decode(&r.1).unwrap().text).collect();
    assert_eq!(notes, ["Plan\nsecond\n", "Plan\nthird\n", "Plan\nanother of that name\n"].into());
    let files = tree(&b.p.folder);
    let texts: BTreeSet<&str> = files
        .iter()
        .filter(|f| f.0.ends_with(".md"))
        .map(|f| f.1.strip_prefix("---\ncategory: Work\n---\n").unwrap_or(f.1))
        .collect();
    assert_eq!(texts, notes);
    let count = |f: &str, what: &str| files[f].matches(what).count();
    assert_eq!((count("Calendar.ics", "BEGIN:VEVENT"), count("Calendar.ics", "RECURRENCE-ID")), (7, 2));
    assert_eq!((count("Tasks.ics", "BEGIN:VTODO"), count("Contacts.vcf", "BEGIN:VCARD")), (4, 3));
}

/// What is left on the disk after the program has ended there.
#[derive(Clone, Copy, Debug)]
enum Rest {
    /// All that was written: it was killed.
    All,
    /// The power went, and nothing is there that was not flushed.
    Flushed,
    /// Or some of it, in no order.
    Some(u64),
}

/// Cut the cable at every frame, the device's power at every step of its
/// flash, and the computer's at every step of its disk; or end only the
/// program there. The next sync goes on from there, and the end is the same as
/// without the cut. No backup is ever half of one.
#[test]
fn cut_anywhere() {
    let (mut arena, dir) = (small(), Scratch::new("cut"));
    let before = Scratch::new("cut-before");
    let (flash, env, key, ids) = {
        let (mut b, ids) = bench(&mut arena, &before);
        go(&mut b.d, &b.key, &b.p);
        edits(&mut b, &ids);
        (b.d.store.flash().clone(), b.d.env.clone(), b.key.clone(), ids)
    };
    enum Cut {
        Cable(u32, Last),
        Flash(u64, crate::flash::Tear),
        Disk(u32, Rest),
    }
    let mut cuts = Vec::new();
    let mut n = [0; 3];
    let attempt = |cut: Option<&Cut>, n: &mut [u64; 3]| -> bool {
        copy_tree(&before, &dir);
        let mut arena = small();
        let mut cable = Cable::new(1 << 16);
        let mut flash = flash.clone();
        let first = flash.steps;
        let mut d = Device::start(flash.clone(), arena.memory(), env.clone());
        match cut {
            Some(Cut::Cable(at, last)) => cable = cable.cut_at(*at, *last),
            Some(Cut::Flash(at, tear)) => {
                flash.cut = Some((first + at, *tear));
                drop(d);
                arena = small();
                let (store, _) = run(hand_pim::store::Store::mount(flash, arena.memory(), 1)).unwrap();
                d = Device { store, ..Device::start(formatted(8), Box::leak(small()).memory(), env.clone()) };
                run(d.store.unlock(&RECORDS_KEY, &mut d.env)).unwrap();
            }
            Some(Cut::Disk(at, _)) => disk::cut::after(Some(*at)),
            None => disk::cut::after(Some(u32::MAX)),
        }
        let p = place(&dir);
        // So slow that the device hears a word now and then.
        disk::cut::takes(Duration::from_millis(600));
        disk::cut::watch(true);
        let (r, _) = over(&cable, &mut d, &key, &p, Options::default(), 1);
        let whole = r.is_ok();
        if cut.is_none() {
            *n = [cable.frames().into(), d.store.flash().steps - first, disk::cut::used().into()];
        }
        disk::cut::after(None);
        match cut {
            Some(Cut::Disk(_, Rest::Some(seed))) => {
                let mut x = Random(seed * 77 + 1);
                disk::cut::power_cut(|| x.below(2) == 0);
            }
            Some(Cut::Disk(_, Rest::All)) => disk::cut::watch(false),
            // Also at the end, or after the device has gone: then all is safe.
            _ => disk::cut::power_cut(|| false),
        }
        // That of the last sync, and perhaps one of this.
        let all = backup::list(&p).unwrap();
        assert!((1..=2).contains(&all.len()), "{all:?}");
        for name in &all {
            assert!(Backup::load(&p.backups().join(name).join(backup::DEVICE)).unwrap().is_some());
        }
        if all.len() == 2 {
            assert_eq!(tree(&p.backups().join(&all[1]).join("files")), tree(&before.join("folder")));
        }
        let (flash, env) = (d.store.flash().clone(), d.env.clone());
        let mut arena = small();
        let mut b = Bench { d: Device::start(flash, arena.memory(), env), key: key.clone(), p };
        let r = go(&mut b.d, &b.key, &b.p);
        assert!(!r.again);
        quiet(&mut b.d, &b.key, &b.p);
        check_edited(&mut b, &ids);
        whole
    };
    assert!(attempt(None, &mut n));
    let [frames, steps, writes] = n;
    assert!(frames > 30 && steps > 15 && writes > 50, "{n:?}");
    for f in 1..=frames as u32 {
        cuts.extend([Last::Lost, Last::Half, Last::Arrives].map(|l| Cut::Cable(f, l)));
    }
    for s in 1..=steps {
        cuts.extend(TEARS.map(|t| Cut::Flash(s, t)));
    }
    for w in 0..writes as u32 {
        let some = [1, 2].map(|i| Rest::Some(u64::from(w) * 2 + i));
        cuts.extend([Rest::All, Rest::Flushed, some[0], some[1]].map(|rest| Cut::Disk(w, rest)));
    }
    let fine: Vec<_> = cuts.iter().filter(|c| attempt(Some(c), &mut n)).collect();
    // Only the very end may go wrong without being noticed, when the device is
    // not needed any more; and never something here.
    assert!(!fine.iter().any(|c| matches!(c, Cut::Disk(..))));
    assert!(fine.len() < 50, "{} of {}", fine.len(), cuts.len());
}

/// Titles are words like `t17`, each used once, so that it is always clear
/// what has become of what. Nothing else in a file looks like that.
struct Game<'m> {
    b: Bench<'m>,
    x: Random,
    last: u32,
    /// What each sync did, for when a test fails.
    log: Vec<String>,
}

const CATEGORIES: [&str; 3] = ["", "Work", "Home"];
const FILES: [&str; 3] = ["Calendar.ics", "Contacts.vcf", "Tasks.ics"];

/// Kind, title, category.
type Thing = (u8, String, String);

/// One edit: what was there, and what is there now.
#[derive(Clone, Debug)]
struct Edit(Option<Thing>, Option<Thing>);

fn word(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let digit = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_digit);
    let start = (0..bytes.len())
        .find(|i| bytes[*i] == b't' && digit(i + 1) && (*i == 0 || !bytes[i - 1].is_ascii_alphanumeric()))?;
    let len = (start + 1..).take_while(|i| digit(*i)).count();
    Some(&text[start..=start + len])
}

/// The entries of the folder, read line by line without any of the code that
/// is tested: file, text, what it is.
fn entries(p: &Place) -> Vec<(String, String, Thing)> {
    let mut all = Vec::new();
    for (file, text) in tree(&p.folder) {
        let category = |key: &str, t: &str| {
            t.lines().find_map(|l| l.strip_prefix(key)).map(|c| c.trim().to_owned()).unwrap_or_default()
        };
        if file.ends_with(".md") {
            let of = category("category:", &text);
            let title = word(&text).unwrap().to_owned();
            all.push((file, text, (Kind::NOTE.0, title, of)));
            continue;
        }
        let mut rest = &text[..];
        while let Some(at) = ["BEGIN:VEVENT", "BEGIN:VCARD", "BEGIN:VTODO"].iter().filter_map(|b| rest.find(b)).min() {
            let end =
                at + ["END:VEVENT", "END:VCARD", "END:VTODO"].iter().filter_map(|b| rest[at..].find(b)).min().unwrap();
            let end = end + rest[end..].find('\n').unwrap() + 1;
            let t = &rest[at..end];
            let kind = 1 + ["VEVENT", "VCARD", "VTODO"].iter().position(|k| t[6..].starts_with(k)).unwrap() as u8;
            all.push((file.clone(), t.to_owned(), (kind, word(t).unwrap().to_owned(), category("CATEGORIES:", t))));
            rest = &rest[end..];
        }
    }
    all
}

fn content(kind: Kind, title: &str) -> Vec<u8> {
    match kind {
        Kind::EVENT => event(title, 20_820, None),
        Kind::CONTACT => contact(title),
        Kind::TASK => task(title),
        _ => note(&format!("{title}\nand more")),
    }
}

/// The same with another title.
fn retitled(kind: Kind, old: &[u8], from: &str, to: &str) -> Vec<u8> {
    encoded(|b| {
        match kind {
            Kind::EVENT => Event { title: to, ..Event::decode(old).unwrap() }.encode(b),
            Kind::CONTACT => Contact { family: to, ..Contact::decode(old).unwrap() }.encode(b),
            Kind::TASK => Task { title: to, ..Task::decode(old).unwrap() }.encode(b),
            _ => Note { text: &Note::decode(old).unwrap().text.replace(from, to), uid: "" }.encode(b),
        }
        .unwrap()
        .len()
    })
}

impl Game<'_> {
    fn new_word(&mut self) -> String {
        self.last += 1;
        format!("t{}", self.last)
    }

    fn on_device(&mut self) -> Vec<(u32, Thing)> {
        let all = records(&mut self.b.d);
        let of = |(id, (c, content)): (u32, (Class, Vec<u8>))| {
            let t = word(&title(c.kind, &content))?.to_owned();
            Some((id, (c.kind.0, t, CATEGORIES[usize::from(c.category)].to_owned())))
        };
        all.into_iter().filter_map(of).collect()
    }

    /// `same` is a new title that the other side uses too.
    fn edit_device(&mut self, only: Option<(&Thing, &str)>) -> Option<Edit> {
        let all = self.on_device();
        let fresh = self.new_word();
        let d = &mut self.b.d;
        let mut pick = match only {
            Some((t, _)) => all.iter().find(|a| a.1 == *t)?.clone(),
            None if all.is_empty() => (0, (0, String::new(), String::new())),
            None => all[self.x.below(all.len())].clone(),
        };
        let what = if only.is_some() { 0 } else { self.x.below(6) };
        if pick.0 == 0 || what >= 4 {
            let (kind, c) = (Kind(1 + self.x.below(4) as u8), self.x.below(3) as u8);
            add(d, kind, c, &content(kind, &fresh));
            return Some(Edit(None, Some((kind.0, fresh, CATEGORIES[usize::from(c)].into()))));
        }
        let (id, old) = (pick.0, pick.1.clone());
        match what {
            0 | 1 => {
                pick.1.1 = only.map_or(fresh, |o| o.1.to_owned());
                let mut buf = vec![0; MAX_CONTENT];
                let was = run(d.store.read(id, &mut buf)).unwrap().1.to_vec();
                put(d, id, &retitled(Kind(old.0), &was, &old.1, &pick.1.1));
            }
            2 => {
                let c = self.x.below(3);
                pick.1.2 = CATEGORIES[c].into();
                run(d.store.set_category(id, c as u8, &mut d.env)).unwrap();
            }
            _ => {
                if self.x.below(2) == 0 {
                    run(d.store.trash(id, &[], &mut d.env)).unwrap();
                } else {
                    run(d.store.delete(id, &mut d.env)).unwrap();
                }
                return Some(Edit(Some(old), None));
            }
        }
        Some(Edit(Some(old), Some(pick.1)))
    }

    fn edit_folder(&mut self, only: Option<(&Thing, &str)>) -> Option<Edit> {
        let all = entries(&self.b.p);
        let fresh = self.new_word();
        let root = self.b.p.folder.clone();
        let what = if only.is_some() { 0 } else { self.x.below(6) };
        if all.is_empty() || what >= 4 {
            let (kind, c) = (1 + self.x.below(4), CATEGORIES[self.x.below(3)]);
            let thing = (kind as u8, fresh.clone(), c.to_owned());
            if kind == 4 {
                let head = if c.is_empty() { String::new() } else { format!("---\ncategory: {c}\n---\n") };
                std::fs::create_dir_all(root.join("Notes/sub")).unwrap();
                std::fs::write(root.join(format!("Notes/sub/{fresh}.md")), format!("{head}{fresh}\nnew")).unwrap();
                return Some(Edit(None, Some(thing)));
            }
            let named = if self.x.below(2) == 0 { String::new() } else { format!("UID:x{}@elsewhere\n", self.last) };
            let lines = [
                format!("BEGIN:VEVENT\n{named}DTSTART:20270105T100000\nSUMMARY:{fresh}\nCATEGORIES:{c}\nEND:VEVENT\n"),
                format!(
                    "BEGIN:VCARD\nVERSION:3.0\n{named}N:{fresh};Ada;;;\nFN:Ada {fresh}\nCATEGORIES:{c}\nEND:VCARD\n"
                ),
                format!("BEGIN:VTODO\n{named}SUMMARY:{fresh}\nCATEGORIES:{c}\nEND:VTODO\n"),
            ];
            let entry = lines[kind - 1].replace("CATEGORIES:\n", "");
            let path = root.join(FILES[kind - 1]);
            let mut text = std::fs::read_to_string(&path).unwrap_or_default();
            if text.is_empty() && kind != 2 {
                text = "BEGIN:VCALENDAR\nVERSION:2.0\nEND:VCALENDAR\n".into();
            }
            let at = text.rfind("END:VCALENDAR").unwrap_or(text.len());
            text.insert_str(at, &entry);
            std::fs::write(path, text).unwrap();
            return Some(Edit(None, Some(thing)));
        }
        let (file, text, old) = match only {
            Some((t, _)) => all.iter().find(|a| a.2 == *t)?,
            None => &all[self.x.below(all.len())],
        };
        let (path, mut now) = (root.join(file), old.clone());
        let mut new = text.clone();
        match what {
            0 | 1 => {
                now.1 = only.map_or(fresh, |o| o.1.to_owned());
                // Not in the name of the entry, which is no word of ours.
                new = new.replace(&old.1, &now.1);
            }
            2 => {
                now.2 = CATEGORIES[self.x.below(3)].into();
                let key = if old.0 == 4 { "category: " } else { "CATEGORIES:" };
                // The last line of a note stays without an end if it had none.
                new = new.split_inclusive('\n').filter(|l| !l.starts_with(key)).collect();
                if old.0 == 4 {
                    let body = new.strip_prefix("---\n---\n").unwrap_or(&new).to_owned();
                    new = if now.2.is_empty() { body } else { format!("---\n{key}{}\n---\n{body}", now.2) };
                } else if !now.2.is_empty() {
                    let end = new.rfind("END:").unwrap();
                    new.insert_str(end, &format!("{key}{}\n", now.2));
                }
            }
            _ => new.clear(),
        }
        if old.0 != 4 {
            let whole = std::fs::read_to_string(&path).unwrap();
            std::fs::write(&path, whole.replacen(text, &new, 1)).unwrap();
        } else if new.is_empty() {
            std::fs::remove_file(&path).unwrap();
        } else {
            std::fs::write(&path, &new).unwrap();
            if new == *text && self.x.below(3) == 0 {
                std::fs::rename(&path, path.with_file_name(format!("moved{}.md", self.last))).unwrap();
            }
        }
        Some(Edit(Some(old.clone()), (!new.is_empty()).then_some(now)))
    }

    /// Edits on both sides, some of them the same.
    fn edits(&mut self) -> [Vec<Edit>; 2] {
        let mut all = [Vec::new(), Vec::new()];
        for _ in 0..self.x.below(9) {
            all[0].extend(self.edit_device(None));
        }
        for _ in 0..self.x.below(9) {
            all[1].extend(self.edit_folder(None));
        }
        let there = self.on_device();
        if !there.is_empty() && self.x.below(3) > 0 {
            let t = there[self.x.below(there.len())].1.clone();
            // The same new title on both sides, or two.
            let new = self.new_word();
            let other = if self.x.below(2) == 0 { new.clone() } else { self.new_word() };
            if entries(&self.b.p).iter().any(|e| e.2 == t) {
                all[0].extend(self.edit_device(Some((&t, &new))));
                all[1].extend(self.edit_folder(Some((&t, &other))));
            }
        }
        all
    }

    /// A sync that breaks off somewhere, or perhaps not.
    fn cut(&mut self) {
        let mut cable = Cable::new(1 << 16);
        let last = [Last::Lost, Last::Half, Last::Arrives][self.x.below(3)];
        if self.x.below(2) == 0 {
            cable = cable.cut_at(1 + self.x.below(60) as u32, last);
        } else {
            disk::cut::after(Some(self.x.below(120) as u32));
            disk::cut::watch(true);
        }
        let options = Options { delete: true, ..Options::default() };
        let r = over(&cable, &mut self.b.d, &self.b.key, &self.b.p, options, self.x.next() >> 40).0;
        disk::cut::after(None);
        // The program was killed, or the power went.
        if self.x.below(2) == 0 {
            disk::cut::power_cut(|| self.x.below(2) == 0);
        }
        disk::cut::watch(false);
        self.note(r.map(|r| r.lines).map_err(|e| e.to_string()));
    }

    fn whole(&mut self) -> Report {
        let options = Options { delete: true, ..Options::default() };
        let (r, done) = over(&Cable::new(1 << 16), &mut self.b.d, &self.b.key, &self.b.p, options, 5);
        done.unwrap();
        let r = r.unwrap_or_else(|e| panic!("{e}"));
        self.note(Ok(r.lines.clone()));
        r
    }

    fn note(&mut self, r: Result<Vec<crate::plan::Line>, String>) {
        let r = r.map(|l| l.iter().map(|l| format!("{:?} {}", l.what, l.title)).collect::<Vec<_>>());
        let state = State::load(&self.b.p.state_file()).unwrap();
        let known = state.records.iter().map(|(id, b)| {
            let next = b.next.iter().map(|n| match n {
                crate::state::Next::Up(v) => format!("up {}", v.rec.title()),
                crate::state::Next::Down(v) => format!("down {}", v.rec.title()),
            });
            let base = b.base.as_ref().map(|v| v.rec.title());
            format!("{id:x} {:?} {base:?} {} {}", b.key, b.agreed, next.collect::<Vec<_>>().join(", "))
        });
        self.log.push(format!("{r:?}\n    {}", known.collect::<Vec<_>>().join("\n    ")));
    }

    /// The last syncs, and the folder.
    fn story(&self) -> String {
        let last = &self.log[self.log.len().saturating_sub(5)..];
        let folder: Vec<String> = entries(&self.b.p).into_iter().map(|e| format!("{} {:?}", e.0, e.2)).collect();
        format!("{}\nfolder: {folder:#?}", last.join("\n"))
    }

    fn both_sides(&mut self) -> [Vec<Thing>; 2] {
        let mut sides = [
            self.on_device().into_iter().map(|t| t.1).collect::<Vec<_>>(),
            entries(&self.b.p).into_iter().map(|t| t.2).collect(),
        ];
        sides.iter_mut().for_each(|s| s.sort());
        sides
    }
}

fn game<'m>(arena: &'m mut Small, dir: &Path, seed: u64) -> Game<'m> {
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    for (i, name) in CATEGORIES.iter().enumerate().skip(1) {
        run(d.store.set_category_name(i as u8, name, &mut d.env)).unwrap();
    }
    let key = paired(&mut d, &mut Random(3));
    Game { b: Bench { d, key, p: place(dir) }, x: Random(seed), last: 0, log: Vec::new() }
}

/// What one entry should become, by the rules as a person would say them.
fn expected(old: &Thing, d: Option<&Thing>, f: Option<&Thing>) -> Vec<Thing> {
    let both = |a: &Thing, b: &Thing| vec![a.clone(), b.clone()];
    match (d, f) {
        (None, None) => vec![],
        (Some(one), None) | (None, Some(one)) => {
            if one == old {
                vec![]
            } else {
                vec![one.clone()]
            }
        }
        (Some(d), Some(f)) => {
            let title_twice = d.1 != old.1 && f.1 != old.1 && d.1 != f.1;
            let category_twice = d.2 != old.2 && f.2 != old.2 && d.2 != f.2;
            if title_twice || category_twice {
                return both(d, f);
            }
            let title = if d.1 != old.1 { &d.1 } else { &f.1 };
            let category = if d.2 != old.2 { &d.2 } else { &f.2 };
            vec![(old.0, title.clone(), category.clone())]
        }
    }
}

/// Random changes on both sides, with and without cuts, against those rules.
#[test]
fn like_the_rules() {
    let mut conflicts = 0;
    for seed in 1..=4 {
        let (mut arena, dir) = (small(), Scratch::new("rules"));
        let mut g = game(&mut arena, &dir, seed * 77);
        let mut old: Vec<Thing> = Vec::new();
        for round in 0..60 {
            let edits = g.edits();
            // Each entry as it was, and what each side has made of it.
            let mut now: Vec<(Option<Thing>, [Option<Thing>; 2])> =
                old.iter().map(|t| (Some(t.clone()), [Some(t.clone()), Some(t.clone())])).collect();
            for (side, Edit(from, to)) in edits.iter().enumerate().flat_map(|(s, e)| e.iter().map(move |e| (s, e))) {
                match from {
                    None => {
                        let mut new = [None, None];
                        new[side] = to.clone();
                        now.push((None, new));
                    }
                    Some(from) => {
                        now.iter_mut().find(|n| n.1[side].as_ref() == Some(from)).unwrap().1[side] = to.clone()
                    }
                }
            }
            let mut want: Vec<Thing> = Vec::new();
            for (old, [d, f]) in &now {
                match old {
                    Some(old) => want.extend(expected(old, d.as_ref(), f.as_ref())),
                    None => want.extend(d.iter().chain(f).cloned()),
                }
            }
            want.sort();
            for _ in 0..g.x.below(4) {
                g.cut();
            }
            let r = g.whole();
            conflicts += r.lines.iter().filter(|l| l.what == What::Both).count();
            assert!(!r.again);
            let [d, f] = g.both_sides();
            assert_eq!(d, want, "device, {seed} {round} {edits:?} {}", g.story());
            assert_eq!(f, want, "folder, {seed} {round} {edits:?} {}", g.story());
            if round % 10 == 0 {
                quiet(&mut g.b.d, &g.b.key, &g.b.p);
            }
            old = want;
        }
    }
    assert!(conflicts > 20, "{conflicts}");
}

/// Both sides go on being changed between syncs that break off: every last
/// version is still there at the end, and none twice.
#[test]
fn nothing_is_lost_between_cuts() {
    // In the last one, the device deletes the first version of two after a sync that broke off.
    for seed in (1..=6).chain([103]) {
        let (mut arena, dir) = (small(), Scratch::new("lost"));
        let mut g = game(&mut arena, &dir, seed * 1001);
        for round in 0..40 {
            let mut must = BTreeSet::new();
            for _ in 0..1 + g.x.below(4) {
                for Edit(from, to) in g.edits().into_iter().flatten() {
                    let retitled = from.as_ref().map(|t| &t.1) != to.as_ref().map(|t| &t.1);
                    if retitled {
                        from.map(|t| must.remove(&t.1));
                        must.extend(to.map(|t| t.1));
                    }
                }
                g.cut();
            }
            g.whole();
            let [d, f] = g.both_sides();
            assert_eq!(d, f, "{seed} {round}");
            let titles: BTreeSet<String> = d.iter().map(|t| t.1.clone()).collect();
            // One title in two categories can be a conflict, and an edit
            // after it may give both the same category.
            let both = |t: &str| [format!("Both {t}\""), format!("Both Ada {t}\""), format!("Both {t} (")];
            let split = |t: &Thing| both(&t.1).iter().any(|b| g.log.iter().any(|l| l.contains(b)));
            let once: Vec<_> = d.iter().filter(|t| !split(t)).collect();
            assert_eq!(once.iter().collect::<BTreeSet<_>>().len(), once.len(), "twice: {seed} {round} {}", g.story());
            assert!(must.is_subset(&titles), "{seed} {round} {:?} {}", must.difference(&titles), g.story());
        }
    }
}

#[test]
fn a_dry_run_changes_nothing_and_a_refusal_neither() {
    let (mut arena, dir) = (small(), Scratch::new("dry"));
    let (mut b, _) = bench(&mut arena, &dir);
    let before = (tree(&dir), records(&mut b.d));
    let dry = Options { dry: true, ..Options::default() };
    let (r, done) = over(&Cable::new(1 << 16), &mut b.d, &b.key, &b.p, dry, 1);
    assert_eq!((r.unwrap().lines.len(), done), (14, Ok(Done::Looked)));
    assert_eq!((tree(&dir), records(&mut b.d)), before);
    assert!(b.d.shown.is_empty());
    b.d.kinds = 0;
    let (r, _) = over(&Cable::new(1 << 16), &mut b.d, &b.key, &b.p, Options::default(), 1);
    assert!(matches!(r, Err(Trouble::Device(Error::Ended(hand_sync::Reason::Refused)))));
    assert_eq!((tree(&b.p.folder), records(&mut b.d)), (tree(&b.p.folder), before.1));
    // Only contacts.
    b.d.kinds = 1 << Kind::CONTACT.0;
    let r = go(&mut b.d, &b.key, &b.p);
    assert_eq!(r.refused, [Kind::EVENT, Kind::TASK, Kind::NOTE]);
    assert_eq!(file(&b.p, "Contacts.vcf").matches("BEGIN:VCARD").count(), 3);
    assert!(!b.p.folder.join("Tasks.ics").exists() && titles(&mut b.d).len() == 11);
    b.d.kinds = 0xff;
    go(&mut b.d, &b.key, &b.p);
    quiet(&mut b.d, &b.key, &b.p);
    assert_eq!(titles(&mut b.d).len(), 14);
}

/// What the owner keeps back this time is neither deleted here nor sent
/// again, and its changes wait.
#[test]
fn private_entries_come_and_go() {
    let (mut arena, dir) = (small(), Scratch::new("private"));
    let (mut b, ids) = bench(&mut arena, &dir);
    let class = Class { private: true, ..Class::new(Kind::NOTE) };
    let id = run(b.d.store.add(class, &note("Secret\nplan"), &mut b.d.env)).unwrap();
    // A changed day of a repeating event that is not to be seen.
    let hidden = Event { title: "Hidden", start: Local::new(20_819, 8, 0), length: 60, ..Event::default() };
    let mut room = Box::new(Room::NEW);
    let one = run(change_occurrence(&mut b.d.store, ids["series"], 20_819, &hidden, &mut room, &mut b.d.env)).unwrap();
    let content = records(&mut b.d)[&one].1.clone();
    run(b.d.store.put(one, Class { private: true, ..Class::new(Kind::EVENT) }, &content, &mut b.d.env)).unwrap();

    b.d.consent = hand_sync::Consent::WithoutPrivate;
    let r = go(&mut b.d, &b.key, &b.p);
    assert!(r.left_out);
    let all = tree(&dir).into_values().collect::<String>();
    assert!(!all.contains("Secret") && !all.contains("Hidden"));
    // The day it was moved from does not show the old event.
    assert_eq!(file(&b.p, "Calendar.ics").matches("EXDATE").count(), 1);
    alter(&b.p, "Calendar.ics", "SUMMARY:Standup\r\n", "SUMMARY:Morning\r\n");
    go(&mut b.d, &b.key, &b.p);
    let series = records(&mut b.d)[&ids["series"]].1.clone();
    let days: Vec<_> = Event::decode(&series).unwrap().except.iter().map(|e| (e.day, e.changed)).collect();
    assert_eq!(days, [(20_817, true), (20_819, true)]);

    b.d.consent = hand_sync::Consent::WithPrivate;
    go(&mut b.d, &b.key, &b.p);
    quiet(&mut b.d, &b.key, &b.p);
    assert_eq!(file(&b.p, "Notes/Secret.md"), "---\nprivate: true\n---\nSecret\nplan");
    assert_eq!(file(&b.p, "Calendar.ics").matches("RECURRENCE-ID").count(), 2);

    b.d.consent = hand_sync::Consent::WithoutPrivate;
    std::fs::remove_file(b.p.folder.join("Notes/Secret.md")).unwrap();
    let r = go(&mut b.d, &b.key, &b.p);
    assert!(r.lines.iter().all(|l| matches!(l.what, What::Held(_))) && !r.lines.is_empty(), "{:?}", r.lines);
    assert!(records(&mut b.d).contains_key(&id));
    b.d.consent = hand_sync::Consent::WithPrivate;
    go(&mut b.d, &b.key, &b.p);
    assert!(!records(&mut b.d).contains_key(&id));
}

/// A file cut off, a file gone, a folder emptied, a device wiped.
#[test]
fn accidents_are_not_wishes() {
    let (mut arena, dir) = (small(), Scratch::new("accident"));
    let (mut b, _) = bench(&mut arena, &dir);
    for i in 0..20 {
        add(&mut b.d, Kind::NOTE, 0, &note(&format!("Note {i}")));
    }
    go(&mut b.d, &b.key, &b.p);
    let (all, safe) = (records(&mut b.d), Scratch::new("safe"));
    copy_tree(&b.p.folder, &safe);
    let fails = |b: &mut Bench| {
        let r = over(&Cable::new(1 << 16), &mut b.d, &b.key, &b.p, Options::default(), 1).0.unwrap_err();
        assert_eq!(records(&mut b.d), all);
        copy_tree(&safe, &b.p.folder);
        r
    };
    let cal = file(&b.p, "Calendar.ics");
    std::fs::write(b.p.folder.join("Calendar.ics"), &cal[..cal.len() / 2]).unwrap();
    assert!(matches!(fails(&mut b), Trouble::File(..)));
    std::fs::remove_file(b.p.folder.join("Contacts.vcf")).unwrap();
    assert!(matches!(fails(&mut b), Trouble::Missing(f) if f == "Contacts.vcf"));
    std::fs::remove_dir_all(b.p.folder.join("Notes")).unwrap();
    assert!(matches!(fails(&mut b), Trouble::TooMany { deleted: 23, of: 23, on_device: true }));
    // Another program is writing just then: nothing of it is overwritten.
    quiet(&mut b.d, &b.key, &b.p);

    // The device was erased and paired anew: everything goes back to it.
    let mut arena = small();
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    add(&mut d, Kind::NOTE, 0, &note("New on it"));
    b.key = paired(&mut d, &mut Random(8));
    let mut b = Bench { d, key: b.key.clone(), p: b.p.clone() };
    let r = over(&Cable::new(1 << 16), &mut b.d, &b.key, &b.p, Options::default(), 1).0.unwrap_err();
    assert!(matches!(r, Trouble::TooMany { on_device: false, .. }), "{r}");
    let mut state = State::load(&b.p.state_file()).unwrap();
    state.paired_anew();
    state.save(&b.p.state_file()).unwrap();
    go(&mut b.d, &b.key, &b.p);
    quiet(&mut b.d, &b.key, &b.p);
    assert_eq!(titles(&mut b.d).len(), 35);
}

/// The owner travels: the same entries, and nobody changed any of them.
#[test]
fn another_time_zone_is_no_change() {
    let (mut arena, dir) = (small(), Scratch::new("zone"));
    let (mut b, _) = bench(&mut arena, &dir);
    let ny = Zone::by_name("America/New_York").unwrap();
    let call = Event { title: "Call", start: Local::new(20_830, 9, 0), length: 600, zone: ny, ..Event::default() };
    add(&mut b.d, Kind::EVENT, 0, &encoded(|x| call.encode(x).unwrap().len()));
    go(&mut b.d, &b.key, &b.p);
    quiet(&mut b.d, &b.key, &b.p);
    for zone in ["America/New_York", "Asia/Tokyo", "Europe/Berlin"] {
        let (before, files) = (records(&mut b.d), tree(&b.p.folder));
        b.d.zone = zone;
        let r = go(&mut b.d, &b.key, &b.p);
        assert!(r.lines.is_empty(), "{zone}: {:?}", r.lines);
        assert_eq!(records(&mut b.d), before);
        for (name, text) in tree(&b.p.folder) {
            // A reminder is a moment in the file, and the owner's time on the device.
            assert!(name == "Tasks.ics" || files[&name] == text, "{name}");
        }
        quiet(&mut b.d, &b.key, &b.p);
    }
    // A change made on the way is one, and no more than that.
    b.d.zone = "Asia/Tokyo";
    alter(&b.p, "Calendar.ics", "SUMMARY:Lunch", "SUMMARY:Sushi");
    let r = go(&mut b.d, &b.key, &b.p);
    assert_eq!(r.lines.len(), 1, "{:?}", r.lines);
    quiet(&mut b.d, &b.key, &b.p);
}

/// Text with everything that means something in one of the formats, from one
/// device through the folder to another.
#[test]
fn odd_texts_go_through_the_folder() {
    const BITS: [&str; 24] = [
        ",",
        ";",
        ":",
        "\\",
        "\\n",
        "\n",
        "\"",
        "=",
        "# ",
        "---\n",
        "END:VEVENT\n",
        "BEGIN:VCARD",
        "é",
        "日本",
        "😀",
        " ",
        "  ",
        "\t",
        "%",
        "^n",
        "[x]",
        "a long word",
        "\u{200b}",
        "category: x\n",
    ];
    let mut x = Random(77);
    let mut odd = |lines: bool, n: usize| {
        let t: String = (0..1 + x.below(n)).map(|_| BITS[x.below(BITS.len())]).collect();
        format!("t{}", if lines { t } else { t.replace(['\n', '\t'], " ") }).trim_end().to_owned()
    };
    let (mut arena, dir) = (small(), Scratch::new("odd"));
    let mut d = Device::start(formatted(60), arena.memory(), TestEnv::new());
    for i in 0..40 {
        let (title, place, notes) = (odd(false, 9), odd(false, 9), odd(true, 40));
        let e = Event {
            title: &title,
            place: &place,
            notes: &notes,
            start: Local::new(20_800 + i, 7, 5),
            length: 60 * i as u32,
            ..Event::default()
        };
        add(&mut d, Kind::EVENT, 0, &encoded(|b| e.encode(b).unwrap().len()));
        let c = Contact { family: &title, given: &place, notes: &notes, ..Contact::default() };
        add(&mut d, Kind::CONTACT, 0, &encoded(|b| c.encode(b).unwrap().len()));
        let t = Task { title: &title, notes: &notes, due: Some(20_800 + i), ..Task::default() };
        add(&mut d, Kind::TASK, 0, &encoded(|b| t.encode(b).unwrap().len()));
        add(&mut d, Kind::NOTE, 0, &note(&notes));
    }
    let key = paired(&mut d, &mut Random(4));
    let p = place(&dir);
    go(&mut d, &key, &p);
    quiet(&mut d, &key, &p);

    let (mut arena, other) = (small(), Scratch::new("odd-to"));
    let mut e = Device::start(formatted(60), arena.memory(), TestEnv::new());
    let key = paired(&mut e, &mut Random(5));
    let q = place(&other);
    copy_tree(&p.folder, &q.folder);
    go(&mut e, &key, &q);
    quiet(&mut e, &key, &q);
    // The names of the entries are new to the second one.
    let plain = |d: &mut Device| {
        let all = records(d).into_values().filter(|(c, _)| c.kind != Kind::SYSTEM);
        let mut all: Vec<(u8, Vec<u8>)> = all
            .map(|(c, t)| {
                let t = encoded(|b| {
                    match c.kind {
                        Kind::EVENT => Event { uid: "", ..Event::decode(&t).unwrap() }.encode(b),
                        Kind::CONTACT => Contact { uid: "", ..Contact::decode(&t).unwrap() }.encode(b),
                        Kind::TASK => Task { uid: "", ..Task::decode(&t).unwrap() }.encode(b),
                        _ => Note { uid: "", ..Note::decode(&t).unwrap() }.encode(b),
                    }
                    .unwrap()
                    .len()
                });
                (c.kind.0, t)
            })
            .collect();
        all.sort();
        all
    };
    let (from, to) = (plain(&mut d), plain(&mut e));
    assert_eq!(from.len(), to.len());
    for (a, b) in from.iter().zip(&to) {
        assert_eq!(a, b, "{} / {}", String::from_utf8_lossy(&a.1), String::from_utf8_lossy(&b.1));
    }
}

#[test]
fn a_backup_goes_onto_an_empty_device() {
    let (mut arena, dir) = (small(), Scratch::new("backup"));
    let (mut b, ids) = bench(&mut arena, &dir);
    go(&mut b.d, &b.key, &b.p);
    edits(&mut b, &ids);
    let all = records(&mut b.d);
    go(&mut b.d, &b.key, &b.p);
    let name = backup::list(&b.p).unwrap().pop().unwrap();
    let file = b.p.backups().join(&name).join(backup::DEVICE);
    let kept = Backup::load(&file).unwrap().unwrap();
    assert_eq!(kept.records.len(), all.len());

    let restore = |d: &mut Device, key: &Key, p: &Place, dry| {
        let cable = Cable::new(1 << 16);
        let (us, them) = cable.ends();
        let ours = async {
            let mut m = Box::new(Memory::NEW);
            let (c, started) = Client::open(us, key, &me(), true, &[7; hand_sync::RANDOM], &mut m).await?;
            backup::restore(c, started, p, &kept, Options { dry, ..Options::default() }, NOW).await
        };
        both(&cable, ours, serve(them, d, &mut Box::new(Memory::NEW))).0.unwrap_or_else(|e| panic!("{e}"))
    };
    // Onto an empty one.
    let (mut arena, empty) = (small(), Scratch::new("empty"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    let key = paired(&mut d, &mut Random(8));
    let p = place(&empty);
    assert_eq!(restore(&mut d, &key, &p, true).lines.len(), 14);
    assert!(records(&mut d).is_empty());
    let r = restore(&mut d, &key, &p, false);
    assert_eq!((r.lines.len(), r.lines.iter().all(|l| l.what == What::NewThere)), (14, true));
    assert_eq!(records(&mut d), all);
    assert!(restore(&mut d, &key, &p, false).lines.is_empty());

    // Onto the one it is from: what is deleted or changed comes back, what is
    // new stays.
    let now = titles(&mut b.d).len();
    let r = restore(&mut b.d, &b.key, &b.p, false);
    let count = |w| r.lines.iter().filter(|l| l.what == w).count();
    assert!(count(What::NewThere) == 1 && count(What::ChangedThere) > 1, "{:?}", r.lines);
    assert_eq!(titles(&mut b.d).len(), now + 1);
    let there = records(&mut b.d);
    assert!(all.iter().all(|(id, r)| there[id] == *r));
    go(&mut b.d, &b.key, &b.p);
    quiet(&mut b.d, &b.key, &b.p);

    // As ordinary files.
    let out = Scratch::new("export");
    assert_eq!(backup::export(&kept, &out.join("x"), None).unwrap(), 14);
    assert_eq!(tree(&out.join("x"))["Calendar.ics"].matches("BEGIN:VEVENT").count(), 7);
    assert!(backup::export(&kept, &out.join("x"), None).is_err(), "not into a folder with files");
    // Damaged anywhere, it is refused.
    let whole = std::fs::read(&file).unwrap();
    for i in (0..whole.len()).step_by(7) {
        let mut bad = whole.clone();
        bad[i] ^= 1;
        std::fs::write(&file, &bad).unwrap();
        assert!(Backup::load(&file).is_err());
        std::fs::write(&file, &whole[..i]).unwrap();
        assert!(Backup::load(&file).is_err());
    }
}

/// Names and texts that try to be something else.
#[test]
fn hostile_contents() {
    let (mut arena, dir) = (small(), Scratch::new("hostile"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    let nasty = [
        "../../../evil",
        "..",
        ".hidden",
        "/etc/passwd",
        "a/b\\c",
        "CON",
        "\u{202e}gpj.exe",
        "x\u{0}y",
        "-rf",
        "x\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:evil",
        "---\nprivate: true\ncategory: Work\n---\ninner",
        "\u{1b}[2J",
        "\\n;,:\"",
        "",
        " ",
        "\u{feff}bom",
        "END:VCALENDAR",
        "BEGIN:VCARD\nEND:VCARD",
        "=0D=0A",
        "\u{85}\u{2028}line",
    ];
    run(d.store.set_category_name(1, "W\r\nprivate: true\nEND:VEVENT", &mut d.env)).unwrap();
    for (i, t) in nasty.iter().enumerate() {
        let c = (i % 2) as u8;
        add(&mut d, Kind::EVENT, c, &event(t, 20_820, None));
        add(&mut d, Kind::TASK, c, &task(t));
        add(&mut d, Kind::CONTACT, c, &contact(t));
        add(&mut d, Kind::NOTE, c, &note(t));
        add(&mut d, Kind::NOTE, c, &note(&t.repeat(40)));
    }
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    let r = go(&mut d, &key, &p);
    assert!(r.lines.iter().all(|l| !l.title.chars().any(char::is_control)));
    let names: Vec<String> = tree(&dir).into_keys().collect();
    let good = |n: &String| {
        let at_place =
            ["folder/Calendar.ics", "folder/Tasks.ics", "folder/Contacts.vcf", "state/state"].contains(&&n[..]);
        at_place || n.starts_with("folder/Notes/") && n.matches('/').count() == 2 || n.starts_with("state/backups/")
    };
    assert!(names.iter().all(good), "{names:?}");
    let count = |f: &str, w: &str| file(&p, f).lines().filter(|l| *l == w).count();
    assert_eq!(
        (count("Calendar.ics", "BEGIN:VEVENT"), count("Contacts.vcf", "BEGIN:VCARD")),
        (nasty.len(), nasty.len())
    );
    let before = records(&mut d);
    let r = go(&mut d, &key, &p);
    assert!(r.lines.iter().all(|l| matches!(l.what, What::Held(_))), "{:#?}", r.lines);
    assert_eq!(records(&mut d), before);
}

/// The device's end of a serial port, from the first byte of a session on.
struct Opened(Option<u8>, Port);

impl embedded_io_async::ErrorType for Opened {
    type Error = embedded_io_async::ErrorKind;
}

impl embedded_io_async::Read for Opened {
    async fn read(&mut self, to: &mut [u8]) -> Result<usize, Self::Error> {
        if let (Some(b), Some(to)) = (self.0.take(), to.first_mut()) {
            *to = b;
            return Ok(1);
        }
        self.1.read(to).await
    }
}

impl embedded_io_async::Write for Opened {
    async fn write(&mut self, bytes: &[u8]) -> Result<usize, Self::Error> {
        self.1.write(bytes).await
    }
    async fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// Over a real serial line, with a console that chats before and after.
#[test]
fn over_a_serial_port() {
    use hand_sync::port::{Gate, Heard, Word, word};
    let (ours, theirs) = serial2::SerialPort::pair().unwrap();
    let (tell, told) = std::sync::mpsc::channel();
    let dir = Scratch::new("serial");
    let device = std::thread::spawn(move || {
        let mut arena = small();
        let (mut b, _) = bench(&mut arena, &dir);
        tell.send((b.key.clone(), b.p.clone())).unwrap();
        theirs.write_all("log: \u{1f4c5}\r\n".as_bytes()).unwrap();
        let (mut gate, mut first, mut number) = (Gate::new(), [0], None);
        let mut answers = 0;
        loop {
            theirs.read_exact(&mut first).unwrap();
            match gate.hear(first[0], 0) {
                Heard::Asks(n) => {
                    // The first call finds nobody, so there is another one.
                    answers += 1;
                    if answers > 1 {
                        theirs.write_all(&word(Word::Ready, &n)).unwrap();
                        theirs.write_all(b"\n").unwrap();
                    }
                    number = Some(n);
                }
                Heard::Begins(n) => break assert_eq!(number, Some(n)),
                _ => {}
            }
        }
        let after = theirs.try_clone().unwrap();
        let port = Opened(Some(first[0]), Port::quiet(theirs).unwrap());
        let done = embassy_futures::block_on(serve(port, &mut b.d, &mut Box::new(Memory::NEW)));
        // The computer may have closed its end by now, as it has all it wants.
        _ = after.write_all(&word(Word::End, &number.unwrap()));
        _ = after.write_all(b"\nhand_ok\n");
        // The folder is deleted when the other side is done with it.
        (done, titles(&mut b.d).len(), dir)
    });
    let (key, p) = told.recv().unwrap();
    let port = Port::of(ours).unwrap();
    let r = embassy_futures::block_on(async {
        let mut m = Box::new(Memory::NEW);
        let (c, started) = Client::open(port, &key, &me(), false, &[9; hand_sync::RANDOM], &mut m).await?;
        sync(c, started, &p, Options::default(), NOW).await
    });
    let r = r.unwrap_or_else(|e| panic!("{e}"));
    let (done, titles, _dir) = device.join().unwrap();
    assert!(matches!(done, Ok(Done::Synced { .. })), "{done:?}");
    assert_eq!((r.lines.len(), titles), (14, 14));
}

/// The device breaks off, for example because it was locked: the computer does
/// not wait for an answer any more. And it says when it goes itself.
#[test]
fn the_end_on_a_serial_port() {
    use embedded_io_async::{Read as _, Write as _};
    use hand_sync::port::{LEN, Word, number, word};
    let (ours, theirs) = serial2::SerialPort::pair().unwrap();
    let n = number([1, 2, 3, 4]);
    let device = std::thread::spawn(move || {
        let mut b = [0; LEN];
        theirs.read_exact(&mut b).unwrap();
        theirs.write_all(&word(Word::Ready, &n)).unwrap();
        theirs.write_all(b"\n").unwrap();
        // Nothing else comes before the computer has said something.
        theirs.read_exact(&mut b[..1]).unwrap();
        theirs.write_all(&[&b"answer"[..], &word(Word::End, &number([9; 4])), b"last"].concat()).unwrap();
        theirs.write_all(&word(Word::End, &n)).unwrap();
        theirs.write_all(b"\nhand_ok\n").unwrap();
        theirs
    });
    let mut port = Port::of(ours).unwrap();
    embassy_futures::block_on(port.write_all(b"x")).unwrap();
    let mut theirs = device.join().unwrap();
    let (mut all, mut b) = (Vec::new(), [0; 64]);
    let start = std::time::Instant::now();
    let end = loop {
        match embassy_futures::block_on(port.read(&mut b)) {
            Ok(n) => all.extend(&b[..n]),
            Err(e) => break e,
        }
    };
    assert_eq!(end, embedded_io_async::ErrorKind::ConnectionReset);
    assert!(start.elapsed().as_secs() < 5);
    let all = String::from_utf8_lossy(&all).into_owned();
    // That of another session does not count.
    assert!(all.trim_start().starts_with("answer") && all.contains("last"), "{all:?}");
    drop(port);
    theirs.set_read_timeout(std::time::Duration::from_millis(300)).unwrap();
    assert!(theirs.read_exact(&mut b[..1]).is_err(), "it is over already");

    let (ours, theirs) = serial2::SerialPort::pair().unwrap();
    // Else what is on its way would be lost with the last one of this end.
    let _open = ours.try_clone().unwrap();
    let device = std::thread::spawn(move || {
        let mut b = [0; 2 * LEN];
        theirs.read_exact(&mut b[..LEN]).unwrap();
        theirs.write_all(&word(Word::Ready, &n)).unwrap();
        theirs.read_exact(&mut b[LEN..]).unwrap();
        b
    });
    drop(Port::of(ours).unwrap());
    assert_eq!(device.join().unwrap()[..], [word(Word::Asks, &n), word(Word::End, &n)].concat());
}

fn peak() -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = s.lines().find_map(|l| l.strip_prefix("VmHWM:")).unwrap_or("0");
    line.trim().split(' ').next().and_then(|n| n.parse().ok()).unwrap_or(0)
}

/// 10,000 contacts and 20,000 events. Prints times: `--ignored --nocapture`.
#[test]
#[ignore = "takes long without --release"]
fn a_large_store() {
    type Large = Arena<40_000, 60_000, 2048, 700_000>;
    let new = || -> Box<Large> {
        std::thread::Builder::new().stack_size(64 << 20).spawn(|| Box::new(Arena::new())).unwrap().join().unwrap()
    };
    let mut arena = new();
    let mut d = Device::start(formatted(2048), arena.memory(), TestEnv::new());
    for i in 0..10_000 {
        let (family, phone) = (format!("Family{i:05}"), format!("+1 555 {i:07}"));
        let reach = [Reach { kind: ReachKind::Phone, label: Label::Home, value: &phone }];
        let c = Contact { family: &family, given: "Given", reach: Reaches::List(&reach), ..Contact::default() };
        add(&mut d, Kind::CONTACT, 0, &encoded(|b| c.encode(b).unwrap().len()));
    }
    for i in 0..20_000 {
        let title = format!("Event {i}");
        let start = Local::new(15_000 + i / 3, (i % 24) as u8, 15);
        let zone = if i % 2 == 0 { Zone::by_name("Europe/Berlin").unwrap() } else { Zone::Floating };
        let notes = "Some words about it, as there often are.";
        let e = Event { title: &title, notes, start, zone, length: 1800, ..Event::default() };
        add(&mut d, Kind::EVENT, 0, &encoded(|b| e.encode(b).unwrap().len()));
    }
    let key = paired(&mut d, &mut Random(3));
    let dir = Scratch::new("large");
    let p = place(&dir);
    let base = peak();
    let timed = |what: &str, d: &mut Device, key: &Key, p: &Place| {
        let (begun, cable) = (std::time::Instant::now(), Cable::new(1 << 16));
        let (r, _) = over(&cable, d, key, p, Options::default(), 1);
        println!("{what}: {:?}, {} frames, peak {} MB", begun.elapsed(), cable.frames(), (peak() - base) / 1024);
        r.unwrap_or_else(|e| panic!("{e}")).lines.len()
    };
    assert_eq!(timed("all to the folder", &mut d, &key, &p), 30_000);
    assert_eq!(timed("nothing", &mut d, &key, &p), 0);
    alter(&p, "Calendar.ics", "SUMMARY:Event 777\r\n", "SUMMARY:Lunch\r\n");
    assert_eq!(timed("one event", &mut d, &key, &p), 1);
    let all = records(&mut d);

    let mut arena = new();
    let mut d = Device::start(formatted(2048), arena.memory(), TestEnv::new());
    let key = paired(&mut d, &mut Random(4));
    std::fs::remove_file(p.state_file()).unwrap();
    assert_eq!(timed("all to an empty device", &mut d, &key, &p), 30_000);
    assert_eq!(timed("nothing", &mut d, &key, &p), 0);
    // Under other numbers, which this computer gives.
    let titles_of = |all: BTreeMap<u32, (Class, Vec<u8>)>| {
        let mut t: Vec<String> = all.into_values().map(|(c, content)| title(c.kind, &content)).collect();
        t.sort();
        t
    };
    assert_eq!(titles_of(records(&mut d)), titles_of(all));
}

/// For a check with other people's libraries: `tools/check.py`.
#[test]
#[ignore = "writes files for tools/check.py"]
fn export_for_check() {
    let Some(out) = std::env::var_os("HANDSYNC_OUT") else { return };
    let (mut arena, dir) = (small(), Scratch::new("out"));
    let (mut b, ids) = bench(&mut arena, &dir);
    go(&mut b.d, &b.key, &b.p);
    edits(&mut b, &ids);
    go(&mut b.d, &b.key, &b.p);
    check_edited(&mut b, &ids);
    copy_tree(&b.p.folder, Path::new(&out));
}

fn ics(entries: &[(&str, &str)]) -> String {
    let one = |(uid, title): &(&str, &str)| {
        format!("BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:20270105T090000\r\nSUMMARY:{title}\r\nEND:VEVENT\r\n")
    };
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:x\r\n{}END:VCALENDAR\r\n",
        entries.iter().map(one).collect::<String>()
    )
}

/// Anybody can write a name like ours into a file. It gives nobody a number:
/// not the last one of the device, nor one of another computer.
#[test]
fn a_name_like_ours_gives_no_number() {
    let (mut arena, dir) = (small(), Scratch::new("numbers"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    let first = add(&mut d, Kind::NOTE, 0, &note("First"));
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    let names = ["01fffffe@handos", "01ffffff@handos", "01000001@handos", "02ffffff@handos", "ff000001@handos"];
    let all: Vec<(&str, &str)> = names.iter().map(|n| (*n, &n[..8])).collect();
    std::fs::write(p.folder.join("Calendar.ics"), ics(&all)).unwrap();
    assert_eq!(go(&mut d, &key, &p).lines.len(), 6);
    let events = |d: &mut Device| -> Vec<u32> {
        records(d).into_iter().filter(|(_, (c, _))| c.kind == Kind::EVENT).map(|(id, _)| id).collect()
    };
    let ids = events(&mut d);
    assert!(ids.len() == 5 && ids.iter().all(|id| (0x0200_0001..0x0200_0100).contains(id)), "{ids:x?}");
    // The device goes on counting where it was.
    assert_eq!(add(&mut d, Kind::NOTE, 0, &note("Second")), first + 1);
    // The names stay as they are in the file, and are found again by them,
    // also if this computer has forgotten everything.
    go(&mut d, &key, &p);
    quiet(&mut d, &key, &p);
    names.iter().for_each(|n| assert!(file(&p, "Calendar.ics").contains(n)));
    std::fs::remove_file(p.state_file()).unwrap();
    assert!(go(&mut d, &key, &p).lines.is_empty());
    alter(&p, "Calendar.ics", "SUMMARY:01fffffe", "SUMMARY:Changed");
    assert_eq!(go(&mut d, &key, &p).lines.len(), 1);
    assert_eq!(events(&mut d), ids);
    quiet(&mut d, &key, &p);
}

/// What was changed in the folder while the device was erased is new to it,
/// under numbers that it takes.
#[test]
fn an_erased_device_gets_changed_entries_too() {
    let (mut arena, dir) = (small(), Scratch::new("erased"));
    let (mut b, _) = bench(&mut arena, &dir);
    go(&mut b.d, &b.key, &b.p);
    alter(&b.p, "Calendar.ics", "SUMMARY:Lunch", "SUMMARY:Sushi");
    let mut arena = small();
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    let key = paired(&mut d, &mut Random(8));
    let mut state = State::load(&b.p.state_file()).unwrap();
    state.paired_anew();
    state.save(&b.p.state_file()).unwrap();
    go(&mut d, &key, &b.p);
    quiet(&mut d, &key, &b.p);
    let all = titles(&mut d);
    assert!(all.len() == 14 && all.contains(&"Sushi (2026-12-31)".to_owned()), "{all:?}");
}

/// A program that writes a file anew drops what it does not know.
#[test]
fn a_lost_line_opens_nothing() {
    let (mut arena, dir) = (small(), Scratch::new("class"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    let mut ids = Vec::new();
    for (kind, c) in [
        (Kind::EVENT, event("Doctor", 20_820, None)),
        (Kind::TASK, task("Pills")),
        (Kind::CONTACT, contact("Secretary")),
        (Kind::NOTE, note("Diary\nx")),
    ] {
        ids.push(run(d.store.add(Class { private: true, ..Class::new(kind) }, &c, &mut d.env)).unwrap());
    }
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    go(&mut d, &key, &p);
    let before = tree(&p.folder);
    let all = records(&mut d);
    for f in ["Calendar.ics", "Tasks.ics", "Contacts.vcf"] {
        alter(&p, f, "CLASS:PRIVATE\r\n", "");
    }
    alter(&p, "Notes/Diary.md", "---\nprivate: true\n---\n", "");
    let r = go(&mut d, &key, &p);
    assert!(r.lines.len() == 4 && r.lines.iter().all(|l| l.what == What::StaysPrivate), "{:?}", r.lines);
    assert_eq!((records(&mut d), tree(&p.folder)), (all, before));
    quiet(&mut d, &key, &p);
    // Together with a change, the change goes and the entry stays private.
    alter(&p, "Calendar.ics", "CLASS:PRIVATE\r\n", "");
    alter(&p, "Calendar.ics", "SUMMARY:Doctor", "SUMMARY:Dentist");
    go(&mut d, &key, &p);
    let (class, content) = records(&mut d).remove(&ids[0]).unwrap();
    assert!(class.private && title(Kind::EVENT, &content).starts_with("Dentist"));
    assert!(file(&p, "Calendar.ics").contains("CLASS:PRIVATE"));
    assert_eq!(d.shown.last().unwrap().kinds[usize::from(Kind::EVENT.0)].open, 0);
    quiet(&mut d, &key, &p);
    // In so many words, and the owner is told.
    alter(&p, "Calendar.ics", "CLASS:PRIVATE", "CLASS:PUBLIC");
    alter(&p, "Notes/Diary.md", "private: true", "private: false");
    let r = go(&mut d, &key, &p);
    assert!(r.lines.iter().all(|l| l.what == What::OpenThere), "{:?}", r.lines);
    let shown = d.shown.last().unwrap().kinds;
    assert_eq!([Kind::EVENT, Kind::TASK, Kind::NOTE].map(|k| shown[usize::from(k.0)].open), [1, 0, 1]);
    let open: Vec<bool> = ids.iter().map(|id| !records(&mut d)[id].0.private).collect();
    assert_eq!(open, [true, false, false, true]);
    quiet(&mut d, &key, &p);
}

/// To empty a record is not the same as to make one, and the owner sees which
/// it is. What was there is in the trash then.
#[test]
fn the_owner_sees_what_is_replaced() {
    let (mut arena, dir) = (small(), Scratch::new("counts"));
    let (mut b, _) = bench(&mut arena, &dir);
    go(&mut b.d, &b.key, &b.p);
    let trash = |d: &Device| (0..).map_while(|i| d.store.nth(i)).filter(|e| e.record && e.deleted).count();
    let before = trash(&b.d);
    std::fs::write(b.p.folder.join("Notes/new.md"), "New one").unwrap();
    alter(&b.p, "Calendar.ics", "SUMMARY:Lunch", "SUMMARY:");
    alter(&b.p, "Tasks.ics", "SUMMARY:Buy milk", "SUMMARY:-");
    go(&mut b.d, &b.key, &b.p);
    let c = *b.d.shown.last().unwrap();
    let of = |k: Kind| (c.kinds[usize::from(k.0)].new, c.kinds[usize::from(k.0)].changed);
    assert_eq!([Kind::EVENT, Kind::TASK, Kind::NOTE].map(of), [(0, 1), (0, 1), (1, 0)]);
    assert!(c.old.bytes > 0 && c.old.records == 2, "{:?}", c.old);
    assert!(b.d.asked.last().unwrap().1, "there is room for copies");
    assert_eq!(trash(&b.d), before + 2);
}

/// When the owner lets private entries go no more, handsync forgets them.
#[test]
fn private_texts_do_not_stay_behind() {
    let (mut arena, dir) = (small(), Scratch::new("forget"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    add(&mut d, Kind::NOTE, 0, &note("Open\nx"));
    let private = Class { private: true, ..Class::new(Kind::NOTE) };
    let id = run(d.store.add(private, &note("Diary\nXYZZY"), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    let told = |p: &Place| tree(&p.state).into_iter().filter(|(_, t)| t.contains("XYZZY")).map(|f| f.0).collect();
    go(&mut d, &key, &p);
    let all: Vec<String> = told(&p);
    assert!(all.contains(&"state".to_owned()));
    std::fs::write(p.folder.join("Notes/more.md"), "More").unwrap();
    go(&mut d, &key, &p);

    d.consent = hand_sync::Consent::WithoutPrivate;
    let dry = Options { dry: true, ..Options::default() };
    let r = over(&Cable::new(1 << 16), &mut d, &key, &p, dry, 1).0.unwrap_or_else(|e| panic!("{e}"));
    assert!(!told(&p).contains(&"state".to_owned()), "at once, whatever comes next");
    assert_eq!(r.private_backups, 2, "{:?}", tree(&p.state).keys());
    // A backup made from now on has the folder's file, and says so.
    std::fs::write(p.folder.join("Notes/again.md"), "Again").unwrap();
    assert_eq!(go(&mut d, &key, &p).private_backups, 3);
    assert_eq!(backup::remove_private(&p).unwrap(), 3);
    assert_eq!(told(&p), Vec::<String>::new());
    assert_eq!(backup::remove_private(&p).unwrap(), 0);
    assert_eq!(go(&mut d, &key, &p).private_backups, 0);
    // The entry is the same one still, and both changes are kept.
    assert_eq!(file(&p, "Notes/Diary.md"), "---\nprivate: true\n---\nDiary\nXYZZY");
    d.consent = hand_sync::Consent::WithPrivate;
    assert!(go(&mut d, &key, &p).lines.is_empty());
    d.consent = hand_sync::Consent::WithoutPrivate;
    go(&mut d, &key, &p);
    alter(&p, "Notes/Diary.md", "XYZZY", "from here");
    run(d.store.put(id, private, &note("Diary\nfrom there"), &mut d.env)).unwrap();
    d.consent = hand_sync::Consent::WithPrivate;
    go(&mut d, &key, &p);
    let notes = tree(&p.folder).into_values().collect::<String>();
    assert!(notes.contains("from here") && notes.contains("from there"), "{notes}");
    quiet(&mut d, &key, &p);
}

/// A file that others can read is closed before something private gets in.
#[test]
fn private_entries_close_a_file() {
    use std::os::unix::fs::PermissionsExt;
    let (mut arena, dir) = (small(), Scratch::new("mode"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    add(&mut d, Kind::TASK, 0, &task("Open"));
    let private = Class { private: true, ..Class::new(Kind::EVENT) };
    run(d.store.add(private, &event("Doctor", 20_820, None), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    for f in ["Calendar.ics", "Tasks.ics"] {
        std::fs::write(p.folder.join(f), "").unwrap();
        std::fs::set_permissions(p.folder.join(f), std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    let r = go(&mut d, &key, &p);
    let mode = |f: &str| std::fs::metadata(p.folder.join(f)).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode("Calendar.ics"), mode("Tasks.ics")), (0o600, 0o644));
    assert_eq!(r.closed, [p.folder.join("Calendar.ics")]);
}

/// Nothing is read through a link and nothing written.
#[test]
fn links_are_refused() {
    use std::os::unix::fs::symlink;
    let (mut arena, dir) = (small(), Scratch::new("links"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    add(&mut d, Kind::NOTE, 0, &note("Mine"));
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    let other = dir.join("other");
    std::fs::create_dir_all(other.join("deep")).unwrap();
    std::fs::write(other.join("secret.md"), "Not for the device").unwrap();
    std::fs::write(other.join("c.ics"), ics(&[("x", "Not for it")])).unwrap();
    let mut refused = |p: &Place, link: &Path| {
        let before = tree(&other);
        let e = over(&Cable::new(1 << 16), &mut d, &key, p, Options::default(), 1).0.unwrap_err().to_string();
        assert!(e.contains("is a link") && e.contains(link.to_str().unwrap()), "{e}");
        assert_eq!((tree(&other), titles(&mut d)), (before, vec!["Mine".to_owned()]));
        std::fs::remove_file(link).unwrap();
    };
    for (link, to) in [("Notes", ""), ("Calendar.ics", "c.ics"), ("Contacts.vcf", "nothing")] {
        symlink(other.join(to), p.folder.join(link)).unwrap();
        refused(&p, &p.folder.join(link));
    }
    std::fs::create_dir(p.folder.join("Notes")).unwrap();
    for (link, to) in [("Notes/deep", "deep"), ("Notes/a.md", "secret.md")] {
        symlink(other.join(to), p.folder.join(link)).unwrap();
        refused(&p, &p.folder.join(link));
    }
    let whole = Place { folder: dir.join("whole"), state: p.state.clone() };
    symlink(&other, &whole.folder).unwrap();
    refused(&whole, &whole.folder);
    // One that appears between reading and writing.
    symlink(&other, p.folder.join("Notes/x")).unwrap();
    assert!(disk::within(&p.folder, "Notes/x/new.md").is_err());
    symlink(other.join("secret.md"), p.folder.join("Notes/y.md")).unwrap();
    assert!(disk::replace(&p.folder.join("Notes/y.md"), b"x", false).is_err());
    assert_eq!(tree(&other)["secret.md"], "Not for the device");
}

/// Names of entries with everything in them, from the device into the file
/// and back, also of one that the device cannot read.
#[test]
fn names_stay_names() {
    let (mut arena, dir) = (small(), Scratch::new("names"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    for uid in ["x\r\nEND:VCARD\r\nBEGIN:VCARD\r\nFN:Evil", "a\u{0}b", " outside ", "a,b;c\\d\"e", "\u{85}"] {
        let c = Contact { family: uid.trim(), uid, ..Contact::default() };
        add(&mut d, Kind::CONTACT, 0, &encoded(|b| c.encode(b).unwrap().len()));
    }
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    go(&mut d, &key, &p);
    let count = |w: &str| file(&p, "Contacts.vcf").lines().filter(|l| *l == w).count();
    assert_eq!((count("BEGIN:VCARD"), count("END:VCARD"), count("FN:Evil")), (5, 5, 0));
    quiet(&mut d, &key, &p);
    let all = records(&mut d);
    std::fs::remove_file(p.state_file()).unwrap();
    assert!(go(&mut d, &key, &p).lines.is_empty());

    let cal = ics(&[("a\\,b\\;c\\\\d", "Fine")]);
    std::fs::write(p.folder.join("Calendar.ics"), cal).unwrap();
    go(&mut d, &key, &p);
    assert_eq!(records(&mut d).len(), all.len() + 1);
    // Not readable any more is not deleted.
    alter(&p, "Calendar.ics", "DTSTART:20270105T090000", "DTSTART:nonsense");
    let r = go(&mut d, &key, &p);
    assert!(matches!(r.lines[..], [crate::plan::Line { what: What::Held(_), .. }]), "{:?}", r.lines);
    assert_eq!(records(&mut d).len(), all.len() + 1);
}

/// A backup with numbers that nobody gives, and one with something that the
/// device hides now.
#[test]
fn a_backup_with_odd_numbers() {
    let (mut arena, dir) = (small(), Scratch::new("odd"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    let id = add(&mut d, Kind::NOTE, 0, &note("Was open"));
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    let class = Class::new(Kind::NOTE);
    let rec = |id, text: &str| crate::convert::Rec { id, class, change: 0, modified: 9, content: note(text) };
    let kept = Backup {
        here: hand_pim::zone::ZoneRule::UTC,
        left_out: false,
        records: vec![rec(id, "Was open"), rec(0x01ff_fffe, "Odd"), rec(0x0300_0001, "Fine")],
    };
    let secret = Class { private: true, ..class };
    run(d.store.put(id, secret, &note("Now private"), &mut d.env)).unwrap();
    d.consent = hand_sync::Consent::WithoutPrivate;
    let cable = Cable::new(1 << 16);
    let (us, them) = cable.ends();
    let ours = async {
        let mut m = Box::new(Memory::NEW);
        let (c, started) = Client::open(us, &key, &me(), true, &[7; hand_sync::RANDOM], &mut m).await?;
        backup::restore(c, started, &p, &kept, Options::default(), NOW).await
    };
    let r = both(&cable, ours, serve(them, &mut d, &mut Box::new(Memory::NEW))).0.unwrap_or_else(|e| panic!("{e}"));
    let held = |t: &str| r.lines.iter().any(|l| matches!(l.what, What::Held(_)) && l.title == t);
    assert!(held("Odd") && held("Was open"), "{:?}", r.lines);
    assert_eq!(records(&mut d)[&id], (secret, note("Now private")));
    assert!(!records(&mut d).contains_key(&0x01ff_fffe));
    assert_eq!(add(&mut d, Kind::NOTE, 0, &note("Next")), id + 1);
}

/// Something that goes on talking for ever.
#[test]
fn a_connection_has_an_end() {
    let (ours, theirs) = serial2::SerialPort::pair().unwrap();
    let mut port = Port::quiet(ours).unwrap().ends_after(std::time::Duration::ZERO);
    theirs.write_all(b"still here").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2));
    let r = embassy_futures::block_on(embedded_io_async::Read::read(&mut port, &mut [0; 4]));
    assert_eq!(r, Err(embedded_io_async::ErrorKind::TimedOut));
}

fn private(kind: Kind) -> Class {
    Class { private: true, ..Class::new(kind) }
}

#[track_caller]
fn what(r: &Report, w: What) -> Vec<&str> {
    r.lines.iter().filter(|l| l.what == w).map(|l| &l.title[..]).collect()
}

/// An entry that loses the line that says so and its name at once, changed or
/// not, does not become public, and its file gets the line again.
#[test]
fn a_lost_name_opens_nothing() {
    for (other, consent) in
        [("", true), (" X", true), ("", false), (" X", false)].map(|(o, c)| (o, c)) as [(&str, bool); 4]
    {
        let (mut arena, dir) = (small(), Scratch::new("lost"));
        let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
        for (kind, c) in [
            (Kind::EVENT, event("Doctor", 20_820, None)),
            (Kind::TASK, task("Pills")),
            (Kind::CONTACT, contact("Secretary")),
            (Kind::NOTE, note("Diary\nx")),
        ] {
            run(d.store.add(private(kind), &c, &mut d.env)).unwrap();
        }
        let key = paired(&mut d, &mut Random(3));
        let p = place(&dir);
        go(&mut d, &key, &p);
        if !consent {
            d.consent = hand_sync::Consent::WithoutPrivate;
        }
        for (f, title) in [("Calendar.ics", "Doctor"), ("Tasks.ics", "Pills"), ("Contacts.vcf", "Secretary")] {
            alter(&p, f, "CLASS:PRIVATE\r\n", "");
            let text = file(&p, f);
            let uid = text.lines().find(|l| l.starts_with("UID:")).unwrap().to_owned();
            alter(&p, f, &(uid + "\r\n"), "");
            alter(&p, f, title, &format!("{title}{other}"));
        }
        std::fs::remove_file(p.folder.join("Notes/Diary.md")).unwrap();
        std::fs::write(p.folder.join("Notes/diary of mine.md"), format!("Diary\nx{other}")).unwrap();
        let r = go(&mut d, &key, &p);
        assert_eq!(what(&r, What::NewPrivate).len(), 4, "{other} {consent} {:?}", r.lines);
        assert!(records(&mut d).values().all(|r| r.0.private || r.0.kind == Kind::SYSTEM), "{other} {consent}");
        for f in ["Calendar.ics", "Tasks.ics", "Contacts.vcf"] {
            assert!(file(&p, f).contains("CLASS:PRIVATE\r\n"), "{f}");
        }
        assert!(file(&p, "Notes/diary of mine.md").starts_with("---\nprivate: true\n---\n"));
        quiet(&mut d, &key, &p);
        // It holds for this once: what is new later is new.
        std::fs::write(p.folder.join("Notes/open.md"), "Open").unwrap();
        let r = go(&mut d, &key, &p);
        assert_eq!(what(&r, What::NewThere), ["Open"]);
        assert!(!file(&p, "Notes/open.md").contains("private"));
    }
}

/// The owner makes something private on the device and lets nothing private
/// go. This computer has only seen it open, so all that it can tell is that the
/// device does not show it any more.
#[test]
fn closed_there_and_unknown_here() {
    for other in ["", " X"] {
        let (mut arena, dir) = (small(), Scratch::new("closed"));
        let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
        let class = Class::new(Kind::EVENT);
        let id = run(d.store.add(class, &event("Doctor", 20_820, None), &mut d.env)).unwrap();
        run(d.store.add(class, &event("Market", 20_821, None), &mut d.env)).unwrap();
        let key = paired(&mut d, &mut Random(3));
        let p = place(&dir);
        d.consent = hand_sync::Consent::WithoutPrivate;
        go(&mut d, &key, &p);
        run(d.store.put(id, private(Kind::EVENT), &event("Doctor", 20_820, None), &mut d.env)).unwrap();
        // Another program writes the file with names of its own.
        let cal = file(&p, "Calendar.ics");
        for (i, uid) in cal.lines().filter(|l| l.starts_with("UID:")).enumerate() {
            alter(&p, "Calendar.ics", uid, &format!("UID:new{i}@x"));
        }
        alter(&p, "Calendar.ics", "SUMMARY:Doctor", &format!("SUMMARY:Doctor{other}"));
        go(&mut d, &key, &p);
        for (_, (c, e)) in records(&mut d) {
            assert!(c.private || !title(c.kind, &e).starts_with("Doctor"), "{other}");
        }
        // Once.
        let more = ics(&[("later@x", "Later")]);
        std::fs::write(p.folder.join("More.ics"), more).unwrap();
        let r = go(&mut d, &key, &p);
        assert_eq!(what(&r, What::NewThere).len(), 1, "{:?}", r.lines);
    }
}

/// What is new may be something private in another form: as another kind, the
/// second half of a note, or what is left of an entry that is broken now.
#[test]
fn private_in_another_form() {
    let (mut arena, dir) = (small(), Scratch::new("form"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    run(d.store.add(private(Kind::TASK), &task("Pills"), &mut d.env)).unwrap();
    run(d.store.add(private(Kind::NOTE), &note("Diary\nmonday\ntuesday"), &mut d.env)).unwrap();
    run(d.store.add(private(Kind::NOTE), &note("Letter\nx"), &mut d.env)).unwrap();
    run(d.store.add(Class::new(Kind::NOTE), &note("Open\nx"), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    go(&mut d, &key, &p);
    quiet(&mut d, &key, &p);
    let write = |name: &str, text: &[u8]| std::fs::write(p.folder.join(name), text).unwrap();
    let new = |d: &mut Device, name: &str, text: &str, closed: bool| {
        write(name, text.as_bytes());
        let r = go(d, &key, &p);
        let (is, not) = if closed { (What::NewPrivate, What::NewThere) } else { (What::NewThere, What::NewPrivate) };
        assert_eq!((what(&r, is).len(), what(&r, not).len()), (1, 0), "{name} {:?}", r.lines);
        assert_eq!(file(&p, name).contains("private: true"), closed);
        quiet(d, &key, &p);
    };
    // The change of a public one says nothing.
    alter(&p, "Notes/Open.md", "\nx", "\ny");
    new(&mut d, "Notes/a.md", "a", false);
    // The second half.
    alter(&p, "Notes/Diary.md", "\ntuesday", "");
    new(&mut d, "Notes/b.md", "tuesday", true);
    new(&mut d, "Notes/c.md", "c", false);
    // A task that is a note now.
    write("Tasks.ics", b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n");
    new(&mut d, "Notes/e.md", "Pills", true);
    new(&mut d, "Notes/f.md", "f", false);
    // Too long to be read, now and at each later sync.
    write("Notes/Letter.md", format!("---\nprivate: true\n---\n{}", "x".repeat(40_000)).as_bytes());
    new(&mut d, "Notes/g.md", "x", true);
    new(&mut d, "Notes/h.md", "h", false);
}

/// Whoever comes with an old state is told what to do, and that does it.
#[test]
fn an_old_state_says_what_helps() {
    let (mut arena, dir) = (small(), Scratch::new("old"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    let class = Class::new(Kind::NOTE);
    let [one, two, _] =
        ["One\nx", "Two\nx", "Three\nx"].map(|t| run(d.store.add(class, &note(t), &mut d.env)).unwrap());
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    go(&mut d, &key, &p);
    let mut all = std::fs::read(p.state_file()).unwrap();
    let digit = all.iter().position(|b| *b == b'\n').unwrap() - 1;
    all[digit] -= 1;
    let body = all.len() - 32;
    let sum = <sha2::Sha256 as sha2::Digest>::digest(&all[..body]);
    all[body..].copy_from_slice(&sum);
    std::fs::write(p.state_file(), all).unwrap();
    let text = State::load(&p.state_file()).map(|_| ()).unwrap_err().to_string();
    assert!(text.contains("Delete this file and run handsync again") && text.contains("no entry is lost"), "{text}");
    // As it says.
    run(d.store.put(one, class, &note("One\nthere"), &mut d.env)).unwrap();
    alter(&p, "Notes/One.md", "\nx", "\nhere");
    std::fs::remove_file(p.folder.join("Notes/Two.md")).unwrap();
    std::fs::remove_file(p.state_file()).unwrap();
    go(&mut d, &key, &p);
    let texts: Vec<String> =
        records(&mut d).values().map(|r| String::from_utf8_lossy(&r.1).into_owned()).collect::<Vec<_>>();
    for t in ["One\nthere", "One\nhere", "Two\nx", "Three\nx"] {
        assert_eq!(texts.iter().filter(|x| x.contains(t)).count(), 1, "{t} {texts:?}");
    }
    assert!(run(d.store.meta(two)).is_ok_and(|m| !m.deleted));
    quiet(&mut d, &key, &p);
}

/// A new day of a private event is private; one that the owner has opened on
/// the device stays open.
#[test]
fn a_new_day_of_a_private_event() {
    let (mut arena, dir) = (small(), Scratch::new("day"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    let series = run(d.store.add(private(Kind::EVENT), &event("Therapy", 20_815, Some(DAILY)), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    go(&mut d, &key, &p);
    let cal = file(&p, "Calendar.ics");
    let uid = cal.lines().find(|l| l.starts_with("UID:")).unwrap();
    let start = cal.lines().find(|l| l.starts_with("DTSTART")).unwrap().replace("DTSTART", "RECURRENCE-ID");
    let day = |n: i32, class: &str| {
        let (id, start) = (start.replace("20261228", &format!("202612{}", 28 + n)), "DTSTART:20261231T200000Z");
        format!("BEGIN:VEVENT\r\n{uid}\r\n{id}\r\n{start}\r\nSUMMARY:Day {n}\r\n{class}END:VEVENT\r\n")
    };
    let days = day(1, "") + &day(2, "CLASS:PUBLIC\r\n") + &day(3, "CLASS:PUBLIC\r\nCLASS:PRIVATE\r\n");
    alter(&p, "Calendar.ics", "END:VCALENDAR", &(days + "END:VCALENDAR"));
    let r = go(&mut d, &key, &p);
    assert_eq!(what(&r, What::NewPrivate).len(), 1, "{:?}", r.lines);
    let mut all: Vec<_> = records(&mut d)
        .into_iter()
        .filter(|(id, _)| *id != series)
        .map(|(_, (c, e))| (title(c.kind, &e), c.private))
        .collect();
    all.sort();
    let want = [true, false, true];
    assert_eq!(all.iter().map(|a| a.1).collect::<Vec<_>>(), want, "{all:?}");
    quiet(&mut d, &key, &p);
}

/// Two records for one day of a repeating event, as an older device could
/// have them: both stay, on both sides.
#[test]
fn two_records_for_one_day() {
    for first in [false, true] {
        let (mut arena, dir) = (small(), Scratch::new("twice"));
        let (mut b, ids) = bench(&mut arena, &dir);
        if first {
            go(&mut b.d, &b.key, &b.p);
        }
        let origin = Some(Origin { event: ids["series"], day: 20_817 });
        let start = Local::new(20_817, 20, 0);
        let other = Event { title: "Other", start, length: 60, origin, uid: "x@y", ..Event::default() };
        let other = add(&mut b.d, Kind::EVENT, 1, &encoded(|b| other.encode(b).unwrap().len()));
        let before = titles(&mut b.d);
        for _ in 0..3 {
            let r = go(&mut b.d, &b.key, &b.p);
            assert_eq!(what(&r, What::DeletedThere).len() + what(&r, What::DeletedHere).len(), 0, "{:?}", r.lines);
        }
        quiet(&mut b.d, &b.key, &b.p);
        assert!(before.iter().all(|t| titles(&mut b.d).contains(t)), "{:?}", titles(&mut b.d));
        let cal = file(&b.p, "Calendar.ics");
        assert_eq!((cal.matches("SUMMARY:Other").count(), cal.matches("SUMMARY:Standup late").count()), (1, 1));
        assert_eq!(cal.matches("RECURRENCE-ID").count(), 1);
        // A change of either goes to that one.
        alter(&b.p, "Calendar.ics", "SUMMARY:Other", "SUMMARY:Another");
        alter(&b.p, "Calendar.ics", "SUMMARY:Standup late", "SUMMARY:Standup later");
        go(&mut b.d, &b.key, &b.p);
        let all = records(&mut b.d);
        assert!(title(Kind::EVENT, &all[&other].1).starts_with("Another"));
        assert!(title(Kind::EVENT, &all[&ids["late"]].1).starts_with("Standup later"));
        quiet(&mut b.d, &b.key, &b.p);
        // Without the one that has the day, the other one stays what it is.
        run(b.d.store.delete(ids["late"], &mut b.d.env)).unwrap();
        for _ in 0..2 {
            go(&mut b.d, &b.key, &b.p);
        }
        quiet(&mut b.d, &b.key, &b.p);
        assert!(titles(&mut b.d).iter().any(|t| t.starts_with("Another")));
    }
}

/// Deleted on the device, changed here with the line lost: it comes back
/// private, also if nobody here remembers what it was. In so many words it
/// comes back open, and the owner is told that.
#[test]
fn back_from_the_trash_as_it_was() {
    for (class, forgotten) in [("", false), ("", true), ("CLASS:PUBLIC\r\n", false), ("CLASS:PUBLIC\r\n", true)] {
        let (mut arena, dir) = (small(), Scratch::new("back"));
        let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
        let id = run(d.store.add(private(Kind::EVENT), &event("Doctor", 20_820, None), &mut d.env)).unwrap();
        let key = paired(&mut d, &mut Random(3));
        let p = place(&dir);
        go(&mut d, &key, &p);
        run(d.store.trash(id, &[], &mut d.env)).unwrap();
        alter(&p, "Calendar.ics", "CLASS:PRIVATE\r\n", class);
        alter(&p, "Calendar.ics", "SUMMARY:Doctor", "SUMMARY:Dentist");
        // What was there says when it was changed: long ago.
        let cal = file(&p, "Calendar.ics");
        let date = cal.lines().find(|l| l.starts_with("LAST-MODIFIED")).unwrap();
        alter(&p, "Calendar.ics", date, "LAST-MODIFIED:20010101T000000Z");
        if forgotten {
            // The number is in the name.
            std::fs::remove_file(p.state_file()).unwrap();
        }
        let r = go(&mut d, &key, &p);
        let all: Vec<_> = records(&mut d).into_values().map(|(c, e)| (title(c.kind, &e), c.private)).collect();
        assert_eq!((all.len(), all[0].1), (1, class.is_empty()), "{class} {forgotten} {:?}", r.lines);
        assert!(all[0].0.starts_with("Dentist"));
        let opened = d.shown.last().unwrap().kinds[usize::from(Kind::EVENT.0)].open;
        let told = what(&r, What::OpenThere).len();
        if !forgotten {
            assert_eq!((opened, told), (u32::from(!class.is_empty()), usize::from(!class.is_empty())), "{:?}", r.lines);
        }
        quiet(&mut d, &key, &p);
        // The old version is in the trash since today, not since 2001.
        let month_ago = d.env.0 - 30 * 86_400;
        while run(d.store.empty_trash(month_ago, &mut d.env)).unwrap() {}
        assert!(d.store.trash_size().records > 0);
    }
}

/// Without leave for private entries, nothing of them can be read in the
/// state; and what has changed on one side only is known all the same.
#[test]
fn nothing_readable_stays_in_the_state() {
    let (mut arena, dir) = (small(), Scratch::new("sealed"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    run(d.store.set_category_name(1, "Clinic", &mut d.env)).unwrap();
    let class = |kind| Class { category: 1, ..private(kind) };
    let first = run(d.store.add(class(Kind::NOTE), &note("Diary\nx"), &mut d.env)).unwrap();
    run(d.store.add(class(Kind::NOTE), &note("Letter\nx"), &mut d.env)).unwrap();
    run(d.store.add(class(Kind::NOTE), &note("Same\nx"), &mut d.env)).unwrap();
    let mut b = [0; 500];
    let e = Event { title: "Doctor", uid: "ward7@clinic", start: Local::new(20_820, 9, 0), ..Event::default() };
    run(d.store.add(class(Kind::EVENT), e.encode(&mut b).unwrap(), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    go(&mut d, &key, &p);
    let state = State::load(&p.state_file()).unwrap();
    let mut digests = Vec::new();
    for b in state.records.values().filter(|b| b.is_private()) {
        let v = b.base.as_ref().unwrap();
        digests.extend([v.digest.to_le_bytes(), v.seen.to_le_bytes()]);
    }
    assert_eq!(digests.len(), 8);
    let has = |what: &[u8]| std::fs::read(p.state_file()).unwrap().windows(what.len()).any(|w| w == what);
    assert!(has(b"Diary") && has(b"ward7") && has(&digests[0]));

    d.consent = hand_sync::Consent::WithoutPrivate;
    go(&mut d, &key, &p);
    let words: [&[u8]; 6] = [b"Diary", b"Letter", b"Notes/", b"ward7", b"Doctor", b"\x06\0\0\0Clinic"];
    for w in words.into_iter().chain(digests.iter().map(|d| &d[..])) {
        assert!(!has(w), "{}", String::from_utf8_lossy(w));
    }
    // Another name for the file, one change on each side, and one deleted.
    run(d.store.put(first, class(Kind::NOTE), &note("Diary\ny"), &mut d.env)).unwrap();
    alter(&p, "Notes/Letter.md", "\nx", "\nz");
    std::fs::rename(p.folder.join("Notes/Same.md"), p.folder.join("Notes/Other.md")).unwrap();
    std::fs::remove_file(p.folder.join("Calendar.ics")).unwrap();
    std::fs::write(p.folder.join("Calendar.ics"), "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n").unwrap();
    let r = go(&mut d, &key, &p);
    assert!(r.lines.iter().all(|l| matches!(l.what, What::Held(_))), "{:?}", r.lines);
    assert!(!has(b"Diary") && !has(b"Other") && !has(b"ward7"));
    d.consent = hand_sync::Consent::WithPrivate;
    let r = go(&mut d, &key, &p);
    let of = |w| what(&r, w).len();
    assert_eq!([What::ChangedHere, What::ChangedThere, What::DeletedThere].map(of), [1, 1, 1], "{:?}", r.lines);
    assert_eq!(r.lines.len(), 3);
    quiet(&mut d, &key, &p);
}

/// What the device cannot hold is not left out without a word.
#[test]
fn the_owner_hears_what_is_left_out() {
    let (mut arena, dir) = (small(), Scratch::new("short"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    let rule = "RRULE:FREQ=HOURLY\r\n";
    let cal = ics(&[("a@x", &format!("Often\r\n{}", rule.trim_end())), ("b@x", "Fine")]);
    std::fs::write(p.folder.join("Calendar.ics"), cal).unwrap();
    let r = go(&mut d, &key, &p);
    assert_eq!((what(&r, What::Shortened).len(), what(&r, What::NewThere).len()), (1, 2), "{:?}", r.lines);
    assert!(file(&p, "Calendar.ics").contains(rule), "the file has it still");
    // Said once, not each time.
    quiet(&mut d, &key, &p);
    assert_eq!(go(&mut d, &key, &p).lines, []);
}

#[test]
fn a_full_device_says_what_helps() {
    let missing = hand_pim::store::Room { bytes: 5000, ..Default::default() };
    let text = |trash| Trouble::Device(Error::Full { missing, trash }).to_string();
    assert!(!text(0).contains("trash"));
    assert!(text(70_000).contains("69 KB: empty the trash on the device"), "{}", text(70_000));
    assert!(text(0).contains("5 KB") && !text(0).contains("records"), "{}", text(0));
    let missing = hand_pim::store::Room { records: 7, ..Default::default() };
    let text = Trouble::Device(Error::Full { missing, trash: 0 }).to_string();
    assert!(text.contains("7 records") && !text.contains("KB"), "{text}");
}

#[test]
fn another_version_says_what_helps() {
    let text = Trouble::Device(Error::Ended(hand_sync::Reason::Version)).to_string();
    assert!(text.contains("device and this tool are of different versions"), "{text}");
}

/// A device, its folder and a state, to be cut again and again.
struct Start {
    flash: crate::flash::Flash,
    env: TestEnv,
    key: Key,
    dir: Scratch,
}

impl Start {
    fn new(d: Device, key: Key, dir: Scratch) -> Self {
        Start { flash: d.store.flash().clone(), env: d.env.clone(), key, dir }
    }

    /// One sync whose cable is cut at each frame in turn, and one that is not
    /// cut. `f` gets the device as it is then, and whether the sync was cut.
    fn cut(&self, consent: hand_sync::Consent, mut f: impl FnMut(&mut Device, &Place, bool)) {
        let to = Scratch::new("cut-start");
        let mut frame = 0;
        loop {
            let mut frames = 0;
            for last in [Last::Lost, Last::Arrives] {
                copy_tree(&self.dir, &to);
                let mut arena = small();
                let mut d = Device::start(self.flash.clone(), arena.memory(), self.env.clone());
                d.consent = consent;
                let mut cable = Cable::new(1 << 16);
                if frame > 0 {
                    cable = cable.cut_at(frame, last);
                }
                let p = place(&to);
                let r = over(&cable, &mut d, &self.key, &p, Options::default(), 1).0;
                assert!(frame > 0 || r.is_ok());
                frames = cable.frames();
                f(&mut d, &p, r.is_err());
            }
            if frame > 0 && frames < frame {
                assert!(frame > 10, "{frame}");
                return;
            }
            frame += 1;
        }
    }
}

/// What the sync that broke off had begun, while the device hides something
/// private: what has not arrived is sent again, and what has arrived is not
/// there twice, also if the owner has closed it since.
#[test]
fn begun_while_something_is_hidden() {
    let (mut arena, dir) = (small(), Scratch::new("begun"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    run(d.store.add(private(Kind::NOTE), &note("Secret\nx"), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    std::fs::write(p.folder.join("Calendar.ics"), ics(&[("a@x", "Market"), ("b@x", "Opera")])).unwrap();
    std::fs::create_dir_all(p.folder.join("Notes")).unwrap();
    std::fs::write(p.folder.join("Notes/Soup.md"), "Soup\nwater").unwrap();
    let start = Start::new(d, key.clone(), dir);
    let new = ["Market", "Opera", "Soup"];
    let once = |d: &mut Device, p: &Place, soups: usize| {
        let on_device = titles(d);
        let files: String = tree(&p.folder).into_values().collect();
        for (t, n) in new.into_iter().zip([1, 1, soups]) {
            assert_eq!(on_device.iter().filter(|x| x.starts_with(t)).count(), n, "{t} {on_device:?}");
            assert_eq!(files.matches(t).count(), n, "{t}: {files}");
        }
    };
    let (mut sent_again, mut found_closed) = (0, 0);
    for (close, change) in [(false, false), (true, false), (true, true)] {
        start.cut(hand_sync::Consent::WithoutPrivate, |d, p, cut| {
            let before = titles(d).len();
            let mut closed = Vec::new();
            for (id, (class, content)) in records(d) {
                if close && !class.private && class.kind != Kind::SYSTEM {
                    run(d.store.put(id, Class { private: true, ..class }, &content, &mut d.env)).unwrap();
                    closed.push(id);
                }
            }
            if change {
                alter(p, "Notes/Soup.md", "water", "wine");
            }
            let r = go(d, &key, p);
            sent_again += usize::from(cut && before < 4 && !close);
            found_closed += usize::from(r.again);
            assert!(close || !r.again);
            // It was told to run again, and that is all.
            let r = go(d, &key, p);
            assert!(!r.again, "{:?}", r.lines);
            once(d, p, 1);
            assert!(closed.iter().all(|id| records(d)[id].0.private));
            quiet(d, &key, p);
            // What is hidden comes with the next sync that may have it.
            d.consent = hand_sync::Consent::WithPrivate;
            let r = go(d, &key, p);
            // Closed there and changed here: nobody remembers what it was.
            let both = what(&r, What::Both);
            assert!(!r.again && (both.is_empty() || (change && both == ["Soup"])), "{:?}", r.lines);
            once(d, p, 1 + both.len());
            let soups = records(d).into_values().filter(|(c, x)| title(c.kind, x) == "Soup");
            assert!(both.is_empty() || soups.into_iter().all(|(c, _)| c.private));
            assert!(closed.iter().all(|id| records(d)[id].0.private));
            assert!(!change || tree(&p.folder).values().any(|f| f.contains("wine")));
            quiet(d, &key, p);
        });
    }
    assert!(sent_again > 3 && found_closed > 3, "{sent_again} {found_closed}");
}

/// The same with entries that are private in the folder: nobody can tell
/// whether they have arrived, but what they are is not forgotten.
#[test]
fn begun_and_private() {
    let (mut arena, dir) = (small(), Scratch::new("begun-private"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    run(d.store.add(private(Kind::NOTE), &note("Secret\nx"), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    let cal = ics(&[("a@x", "Doctor\r\nCLASS:PRIVATE")]);
    std::fs::write(p.folder.join("Calendar.ics"), cal).unwrap();
    let start = Start::new(d, key.clone(), dir);
    let mut begun = 0;
    start.cut(hand_sync::Consent::WithoutPrivate, |d, p, _| {
        go(d, &key, p);
        let state = State::load(&p.state_file()).unwrap();
        let next = |b: &crate::state::Based| b.base.is_none() && !b.next.is_empty();
        begun += usize::from(state.records.values().any(next));
        // Another program drops the line.
        alter(p, "Calendar.ics", "CLASS:PRIVATE\r\n", "");
        for consent in [hand_sync::Consent::WithoutPrivate, hand_sync::Consent::WithPrivate] {
            d.consent = consent;
            go(d, &key, p);
            let all = records(d).into_values().filter(|(c, _)| c.kind == Kind::EVENT);
            let all: Vec<_> = all.map(|(c, _)| c.private).collect();
            assert!(all.iter().all(|private| *private), "{consent:?}");
        }
        assert_eq!(titles(d).iter().filter(|t| t.starts_with("Doctor")).count(), 1);
        assert!(file(p, "Calendar.ics").contains("CLASS:PRIVATE"));
        quiet(d, &key, p);
    });
    assert!(begun > 1, "{begun}");
}

/// A note that was open at the last sync is closed on the device and split in
/// the folder. Its second half may be what the owner has closed.
#[test]
fn closed_there_and_split_here() {
    let (mut arena, dir) = (small(), Scratch::new("split"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    let id = run(d.store.add(Class::new(Kind::NOTE), &note("Diary\nmonday\ntuesday"), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    d.consent = hand_sync::Consent::WithoutPrivate;
    go(&mut d, &key, &p);
    run(d.store.put(id, private(Kind::NOTE), &note("Diary\nmonday\ntuesday"), &mut d.env)).unwrap();
    // As long as the note is what it was, new ones are only new.
    std::fs::write(p.folder.join("Notes/a.md"), "Other").unwrap();
    assert_eq!(what(&go(&mut d, &key, &p), What::NewThere), ["Other"]);
    alter(&p, "Notes/Diary.md", "\ntuesday", "");
    std::fs::write(p.folder.join("Notes/b.md"), "tuesday").unwrap();
    let r = go(&mut d, &key, &p);
    assert_eq!(what(&r, What::NewPrivate), ["tuesday"], "{:?}", r.lines);
    let half = records(&mut d).into_values().find(|(c, x)| title(c.kind, x) == "tuesday").unwrap();
    assert!(half.0.private);
}

/// The file closes a repeating event. Its changed days follow, unless they say
/// that they are public, and the owner is told; wherever the sync is cut.
#[test]
fn days_follow_an_event_that_is_closed_here() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Also {
        Nothing,
        Public,
        ChangedHere,
        ChangedThere,
        ChangedOnBoth,
        Forgotten,
        ClosedThere,
    }
    use Also::*;
    for also in [Nothing, Public, ChangedHere, ChangedThere, ChangedOnBoth, Forgotten, ClosedThere] {
        let (mut arena, dir) = (small(), Scratch::new("follow"));
        let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
        let class = Class::new(Kind::EVENT);
        let series = event("Therapy", 20_815, Some(DAILY));
        let id = run(d.store.add(class, &series, &mut d.env)).unwrap();
        let mut room = Box::new(Room::NEW);
        let mut one = Event { title: "Late", start: Local::new(20_817, 11, 0), length: 1800, ..Event::default() };
        let day = run(change_occurrence(&mut d.store, id, 20_817, &one, &mut room, &mut d.env)).unwrap();
        let key = paired(&mut d, &mut Random(3));
        let p = place(&dir);
        go(&mut d, &key, &p);
        if also == ClosedThere {
            // What the owner does on the device holds for what they do it to.
            let content = records(&mut d)[&id].1.clone();
            run(d.store.put(id, private(Kind::EVENT), &content, &mut d.env)).unwrap();
        } else {
            alter(&p, "Calendar.ics", "SUMMARY:Therapy\r\n", "SUMMARY:Therapy\r\nCLASS:PRIVATE\r\n");
        }
        if [ChangedHere, ChangedOnBoth].contains(&also) {
            alter(&p, "Calendar.ics", "SUMMARY:Late", "SUMMARY:Later");
        }
        if [ChangedThere, ChangedOnBoth].contains(&also) {
            (one.title, one.origin) = ("Later still", Some(Origin { event: id, day: 20_817 }));
            put(&mut d, day, &encoded(|b| one.encode(b).unwrap().len()));
        }
        match also {
            Public => alter(&p, "Calendar.ics", "SUMMARY:Late", "CLASS:PUBLIC\r\nSUMMARY:Late"),
            Forgotten => std::fs::remove_file(p.state_file()).unwrap(),
            _ => {}
        }
        let stays_open = [Public, ClosedThere].contains(&also);
        let start = Start::new(d, key.clone(), dir);
        start.cut(hand_sync::Consent::WithPrivate, |d, p, cut| {
            if !cut {
                // For the lines see below: here all is done already.
                quiet(d, &key, p);
            }
            let r = go(d, &key, p);
            assert!(!r.again);
            quiet(d, &key, p);
            let all = records(d).into_iter().filter(|(_, (c, _))| c.kind == Kind::EVENT);
            let all: Vec<_> = all.map(|(at, (c, e))| (at, c.private, title(c.kind, &e))).collect();
            // Without the state too: there is no other difference, so no copy.
            assert_eq!(all.len(), if also == ChangedOnBoth { 3 } else { 2 }, "{also:?} {all:?}");
            for (at, private, title) in &all {
                assert_eq!(*private, *at == id || !stays_open, "{also:?} {title}");
            }
            let of = |t: &str| all.iter().filter(|x| x.2.starts_with(t)).count();
            let want = match also {
                ChangedHere => (0, 1, 0),
                ChangedThere => (0, 1, 1),
                ChangedOnBoth => (0, 2, 1),
                _ => (1, 0, 0),
            };
            assert_eq!((of("Late ("), of("Later"), of("Later still")), want, "{also:?} {all:?}");
            let cal = file(p, "Calendar.ics");
            assert_eq!(cal.matches("CLASS:PRIVATE").count(), all.len() - usize::from(stays_open), "{also:?} {cal}");
        });
        // Told, in the one sync that does it.
        let mut arena = small();
        let mut d = Device::start(start.flash.clone(), arena.memory(), start.env.clone());
        let r = go(&mut d, &key, &place(&start.dir));
        assert_eq!(what(&r, What::ClosedThere).len(), usize::from(!stays_open), "{also:?} {:?}", r.lines);
    }
}

/// The owner is working on the changed day just when its repeating event is
/// closed by the file: it follows in the next sync.
#[test]
fn a_day_that_could_not_follow_yet() {
    let mut late = 0;
    for jobs in 0..12 {
        let (mut arena, dir) = (small(), Scratch::new("yet"));
        let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
        let id = add(&mut d, Kind::EVENT, 0, &event("Therapy", 20_815, Some(DAILY)));
        let mut room = Box::new(Room::NEW);
        let one = Event { title: "Late", start: Local::new(20_817, 11, 0), length: 1800, ..Event::default() };
        run(change_occurrence(&mut d.store, id, 20_817, &one, &mut room, &mut d.env)).unwrap();
        let key = paired(&mut d, &mut Random(3));
        let p = place(&dir);
        go(&mut d, &key, &p);
        alter(&p, "Calendar.ics", "SUMMARY:Therapy\r\n", "SUMMARY:Therapy\r\nCLASS:PRIVATE\r\n");
        d.meanwhile = Some((jobs, |s, env| {
            let mut buf = vec![0; MAX_CONTENT];
            let all = (0..).map_while(|i| s.nth(i)).filter(|e| e.record && e.kind == Kind::EVENT && !e.deleted);
            for id in all.map(|e| e.id).collect::<Vec<_>>() {
                let (m, content) = run(s.read(id, &mut buf)).unwrap();
                let class = Class { kind: m.kind, category: m.category, private: m.private };
                let e = Event::decode(content).unwrap();
                if e.origin.is_some() {
                    let new = encoded(|b| Event { title: "Moved", ..e }.encode(b).unwrap().len());
                    return run(s.put(id, class, &new, env)).unwrap();
                }
            }
        }));
        late += usize::from(go(&mut d, &key, &p).again);
        let moved = d.meanwhile.take().is_none();
        go(&mut d, &key, &p);
        quiet(&mut d, &key, &p);
        let all = records(&mut d).into_values().filter(|(c, _)| c.kind == Kind::EVENT);
        let all: Vec<_> = all.map(|(c, e)| (title(c.kind, &e), c.private)).collect();
        assert!(all.len() == 2 && all.iter().all(|a| a.1), "{jobs} {all:?}");
        assert_eq!(all.iter().any(|a| a.0.starts_with("Moved")), moved);
    }
    assert!(late > 0);
}

/// The list of the device begins anew, and what was on it before does not count:
/// the owner has closed that note in between.
#[test]
fn a_list_that_begins_anew() {
    let mut anew = 0;
    for jobs in 0..8 {
        let (mut arena, dir) = (small(), Scratch::new("anew"));
        let mut d = Device::start(formatted(64), arena.memory(), TestEnv::new());
        add(&mut d, Kind::NOTE, 0, &note("Diary\nXYZZY"));
        add(&mut d, Kind::NOTE, 0, &note(&format!("Long\n{}", "long ".repeat(4000))));
        for i in 0..60 {
            add(&mut d, Kind::NOTE, 0, &note(&format!("Number {i}")));
        }
        let key = paired(&mut d, &mut Random(3));
        let p = place(&dir);
        d.consent = hand_sync::Consent::WithoutPrivate;
        go(&mut d, &key, &p);
        d.meanwhile = Some((jobs, |s, env| {
            let mut buf = vec![0; MAX_CONTENT];
            let all: Vec<u32> = (0..).map_while(|i| s.nth(i)).filter(|e| e.record).map(|e| e.id).collect();
            for id in all {
                let (m, content) = run(s.read(id, &mut buf)).unwrap();
                if m.kind != Kind::NOTE {
                    continue;
                }
                let text = Note::decode(content).unwrap().text.to_owned();
                if text.starts_with("Diary") {
                    run(s.put(id, private(Kind::NOTE), &note(&text), env)).unwrap();
                } else if text.starts_with("Long") {
                    // Others take the places of its parts.
                    run(s.put(id, Class::new(Kind::NOTE), &note("Long\nno more"), env)).unwrap();
                }
            }
        }));
        let r = go(&mut d, &key, &p);
        let state = std::fs::read(p.state_file()).unwrap();
        if r.left_out {
            anew += 1;
            assert!(!state.windows(5).any(|w| w == b"XYZZY"), "{jobs}");
        }
        d.meanwhile = None;
        go(&mut d, &key, &p);
        quiet(&mut d, &key, &p);
    }
    assert!(anew > 1, "{anew}");
}

/// Cut twice. The first time a note has arrived, and the owner closes it there
/// and changes it here before the second: neither version is lost.
#[test]
fn begun_twice() {
    let (mut arena, dir) = (small(), Scratch::new("begun-twice"));
    let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
    run(d.store.add(private(Kind::NOTE), &note("Secret\nx"), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut Random(3));
    let p = place(&dir);
    std::fs::create_dir_all(p.folder.join("Notes")).unwrap();
    std::fs::write(p.folder.join("Notes/Soup.md"), "Soup\nwater").unwrap();
    let first = Start::new(d, key.clone(), dir);
    let mut second = None;
    first.cut(hand_sync::Consent::WithoutPrivate, |d, p, cut| {
        let soup = records(d).into_iter().find(|(_, (c, x))| title(c.kind, x) == "Soup");
        let state = State::load(&p.state_file()).unwrap();
        if let Some((id, (_, x))) = soup
            && state.records.get(&id).is_some_and(|b| cut && b.base.is_none())
            && second.is_none()
        {
            run(d.store.put(id, private(Kind::NOTE), &x, &mut d.env)).unwrap();
            alter(p, "Notes/Soup.md", "water", "wine");
            let dir = Scratch::new("begun-second");
            copy_tree(p.folder.parent().unwrap(), &dir);
            second = Some(Start { flash: d.store.flash().clone(), env: d.env.clone(), key: key.clone(), dir });
        }
    });
    second.unwrap().cut(hand_sync::Consent::WithoutPrivate, |d, p, _| {
        for consent in [hand_sync::Consent::WithoutPrivate, hand_sync::Consent::WithPrivate] {
            d.consent = consent;
            go(d, &key, p);
            go(d, &key, p);
            quiet(d, &key, p);
        }
        let files: String = tree(&p.folder).into_values().collect();
        let all = records(d).into_values().filter(|(c, x)| title(c.kind, x) == "Soup");
        let all: Vec<_> = all.map(|(c, x)| (c.private, Note::decode(&x).unwrap().text.to_owned())).collect();
        for text in ["water", "wine"] {
            assert!(all.iter().any(|a| a.0 && a.1.contains(text)) && files.contains(text), "{text} {all:?} {files}");
        }
        assert_eq!(all.len(), 2, "{all:?}");
    });
}

/// Files of the card: wherever the line is cut, what is here is whole, and
/// nothing half is left.
#[test]
fn a_file_comes_whole_or_not_at_all() {
    let mut arena = small();
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let mut x = Random(3);
    let key = paired(&mut d, &mut x);
    let r = [7; hand_sync::RANDOM];
    let long = vec![7; 10_000];
    d.card.files = vec![("a".into(), b"words".to_vec()), ("long".into(), long.clone()), ("none".into(), Vec::new())];
    let dir = Scratch::new("get");
    let wanted = ["/Music/a", "Music/long", "/Music/none"];
    let all = tree_of(&[("a", b"words"), ("long", &long), ("none", b"")]);
    let mut whole = false;
    for frame in 1.. {
        let here = dir.join(format!("{frame}"));
        std::fs::create_dir(&here).unwrap();
        let files = get::plan(&wanted, &here, false).unwrap();
        let cable = Cable::new(1 << 20).cut_at(frame, Last::Half);
        let (us, them) = cable.ends();
        let mut m = Box::new(Memory::NEW);
        let (r, _) = both(
            &cable,
            async {
                get::get(Fetch::open(us, &key, &me(), &r, &mut m).await?, &files, false, |_, _, _, _| {}, None).await
            },
            serve(them, &mut d, &mut Box::new(Memory::NEW)),
        );
        let there = tree(&here);
        assert!(there.iter().all(|(name, b)| all[name] == *b), "{frame}");
        assert_eq!(r.is_ok(), there == all && cable.frames() < frame, "{frame}");
        if r.is_ok() {
            whole = true;
            break;
        }
    }
    assert!(whole);

    // Something comes into the place while the owner is asked.
    let here = dir.join("late");
    std::fs::create_dir(&here).unwrap();
    for replace in [false, true] {
        let files = get::plan(&["/Music/a"], &here, replace).unwrap();
        std::fs::write(here.join("a"), "mine").unwrap();
        let cable = Cable::new(1 << 20);
        let (us, them) = cable.ends();
        let mut m = Box::new(Memory::NEW);
        let (r, _) = both(
            &cable,
            async {
                get::get(Fetch::open(us, &key, &me(), &r, &mut m).await?, &files, replace, |_, _, _, _| {}, None).await
            },
            serve(them, &mut d, &mut Box::new(Memory::NEW)),
        );
        assert_eq!(r.is_ok(), replace);
        assert_eq!(tree(&here), tree_of(&[("a", if replace { b"words" } else { b"mine" })]));
    }
}

fn tree_of(all: &[(&str, &[u8])]) -> BTreeMap<String, String> {
    all.iter().map(|(n, b)| ((*n).to_owned(), String::from_utf8_lossy(b).into_owned())).collect()
}

/// What cannot be is said before the device is asked.
#[test]
fn what_to_get_and_where_to() {
    let dir = Scratch::new("get-plan");
    let here = dir.join("here");
    std::fs::create_dir_all(here.join("folder")).unwrap();
    std::fs::write(here.join("old"), "").unwrap();
    std::os::unix::fs::symlink("/dev/null", here.join("link")).unwrap();
    let wrong = |paths: &[&str], replace| get::plan(paths, &here, replace).unwrap_err().to_string();
    for (path, replace, why) in [
        ("/Music/", false, "name a file"),
        ("/Music/..", false, "name a file"),
        ("", false, "name a file"),
        ("/Music/old", false, "--replace writes over it"),
        ("/Music/folder", true, "it is no file"),
        ("/Music/link", true, "is a link"),
    ] {
        let said = wrong(&[path], replace);
        assert!(said.contains(why), "{path}: {said}");
    }
    assert!(wrong(&["/a/x", "/b/x"], false).contains("called x"));
    assert!(get::plan(&["/a/x"], &dir.join("nowhere"), false).is_err());
    let many: Vec<String> = (0..300).map(|i| format!("/Music/{i}{}", "x".repeat(200))).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    assert!(wrong(&many, false).contains("too many"));
    assert_eq!(get::plan(&["/Music/old"], &here, true).unwrap().len(), 1);
}

/// What was sent at what time, by the clock of the disk, which stands still but
/// for the work of the computer.
type Times = Rc<RefCell<VecDeque<(usize, Duration)>>>;

/// The ends of a line to a device that waits a minute for each word and not
/// longer.
struct Sends(End, Times);
struct Strict(End, Times, Duration);

fn strict(cable: &Cable) -> (Sends, Strict) {
    let ((us, them), times) = (cable.ends(), Times::default());
    (Sends(us, times.clone()), Strict(them, times, disk::cut::clock()))
}

impl embedded_io_async::ErrorType for Sends {
    type Error = embedded_io_async::ErrorKind;
}

impl embedded_io_async::Read for Sends {
    async fn read(&mut self, to: &mut [u8]) -> Result<usize, Self::Error> {
        self.0.read(to).await
    }
}

impl embedded_io_async::Write for Sends {
    async fn write(&mut self, bytes: &[u8]) -> Result<usize, Self::Error> {
        let n = self.0.write(bytes).await?;
        self.1.borrow_mut().push_back((n, disk::cut::clock()));
        Ok(n)
    }
    async fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

impl embedded_io_async::ErrorType for Strict {
    type Error = embedded_io_async::ErrorKind;
}

impl embedded_io_async::Read for Strict {
    async fn read(&mut self, to: &mut [u8]) -> Result<usize, Self::Error> {
        let n = self.0.read(to).await?;
        let (mut left, mut times) = (n, self.1.borrow_mut());
        while let Some((len, time)) = times.front_mut().filter(|_| left > 0) {
            if *time - self.2 > Duration::from_secs(60) {
                return Err(embedded_io_async::ErrorKind::TimedOut);
            }
            self.2 = *time;
            let taken = left.min(*len);
            (left, *len) = (left - taken, *len - taken);
            if *len == 0 {
                times.pop_front();
            }
        }
        Ok(n)
    }
}

impl embedded_io_async::Write for Strict {
    async fn write(&mut self, bytes: &[u8]) -> Result<usize, Self::Error> {
        self.0.write(bytes).await
    }
    async fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// Many notes in the folder and many on the device.
fn many_notes<'m>(arena: &'m mut Small, dir: &Path) -> Bench<'m> {
    let mut d = Device::start(formatted(64), arena.memory(), TestEnv::new());
    let key = paired(&mut d, &mut Random(3));
    let p = place(dir);
    std::fs::create_dir(p.folder.join("Notes")).unwrap();
    for i in 0..300 {
        std::fs::write(p.folder.join(format!("Notes/here {i}.md")), format!("here {i}\n")).unwrap();
        add(&mut d, Kind::NOTE, 0, &note(&format!("there {i}\n")));
    }
    Bench { d, key, p }
}

fn strictly(b: &mut Bench, seed: u64) -> (Ends, u32) {
    let cable = Cable::new(1 << 16);
    let (us, them) = strict(&cable);
    let ours = async {
        let mut m = Box::new(Memory::NEW);
        let (c, started) = Client::open(us, &b.key, &me(), false, &bytes(&mut Random(seed)), &mut m).await?;
        sync(c, started, &b.p, Options::default(), NOW + seed).await
    };
    let ends = both(&cable, ours, serve(them, &mut b.d, &mut Box::new(Memory::NEW)));
    (ends, cable.frames())
}

/// Hundreds of files on a slow disk take minutes. The device does not take the
/// computer for gone meanwhile.
#[test]
fn a_slow_disk_ends_no_sync() {
    let (mut arena, dir) = (small(), Scratch::new("slow"));
    let mut b = many_notes(&mut arena, &dir);
    let (start, flushes) = (disk::cut::clock(), disk::cut::flushes());
    disk::cut::takes(Duration::from_millis(300));
    let ((r, done), frames) = strictly(&mut b, 1);
    r.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(done, Ok(Done::Synced { written: 300, deleted: 0 }));
    let time = (disk::cut::clock() - start).as_secs();
    assert!(time > 180, "{time} s are no slow disk");
    // Each file once, and the folders, the state and the backup.
    let flushes = disk::cut::flushes() - flushes;
    assert!((600..620).contains(&flushes), "{flushes}");
    // Not more words than seconds.
    disk::cut::takes(Duration::ZERO);
    let mut arena = small();
    let quick = Scratch::new("quick");
    let (_, without) = strictly(&mut many_notes(&mut arena, &quick), 1);
    assert!(frames > without && u64::from(frames - without) <= time, "{frames} {without} {time}");
    assert_eq!(titles(&mut b.d).len(), 600);
    quiet(&mut b.d, &b.key, &b.p);

    // To read them can take long as well, also when there is nothing to do.
    disk::cut::takes(Duration::from_millis(300));
    let ((r, done), _) = strictly(&mut b, 2);
    assert!(r.is_ok_and(|r| r.lines.is_empty()) && done.is_ok());

    // Putting a backup back begins with one.
    let name = backup::list(&b.p).unwrap().pop().unwrap();
    let kept = Backup::load(&b.p.backups().join(name).join(backup::DEVICE)).unwrap().unwrap();
    let id = kept.records[0].id;
    put(&mut b.d, id, &note("changed"));
    let cable = Cable::new(1 << 16);
    let (us, them) = strict(&cable);
    let ours = async {
        let mut m = Box::new(Memory::NEW);
        let (c, started) = Client::open(us, &b.key, &me(), true, &[7; hand_sync::RANDOM], &mut m).await?;
        backup::restore(c, started, &b.p, &kept, Options::default(), NOW).await
    };
    let (r, done) = both(&cable, ours, serve(them, &mut b.d, &mut Box::new(Memory::NEW)));
    assert!(r.is_ok() && done == Ok(Done::Synced { written: 1, deleted: 0 }), "{done:?}");
}

/// A disk that does not answer any more is no progress: the device waits its
/// minute and not longer.
#[test]
fn a_disk_that_hangs_ends_it() {
    let (mut arena, dir) = (small(), Scratch::new("hangs"));
    let mut b = many_notes(&mut arena, &dir);
    disk::cut::takes(Duration::from_secs(61));
    let ((r, done), _) = strictly(&mut b, 1);
    assert!(r.is_err() && done == Err(Error::Late), "{done:?}");
    assert_eq!((backup::list(&b.p).unwrap().len(), titles(&mut b.d).len()), (0, 300));
}

/// What a sync says is done is on the disk, with every folder that it has made.
#[test]
fn what_is_done_outlives_a_power_cut() {
    for only_notes in [false, true] {
        let (mut arena, dir) = (small(), Scratch::new("done"));
        let mut b = if only_notes {
            let mut d = Device::start(formatted(48), arena.memory(), TestEnv::new());
            add(&mut d, Kind::NOTE, 0, &note("Plan"));
            Bench { key: paired(&mut d, &mut Random(3)), d, p: place(&dir) }
        } else {
            let (b, _) = bench(&mut arena, &dir);
            std::fs::remove_dir_all(b.p.folder.join("Notes")).unwrap();
            b
        };
        disk::cut::watch(true);
        go(&mut b.d, &b.key, &b.p);
        let all = tree(&dir);
        assert!(all.contains_key("folder/Notes/Plan.md"));
        disk::cut::power_cut(|| false);
        assert_eq!(tree(&dir), all);
        quiet(&mut b.d, &b.key, &b.p);
    }
}

/// The backup of a sync that broke off after it serves the next one.
#[test]
fn a_backup_is_made_once() {
    let (mut arena, dir) = (small(), Scratch::new("again"));
    let mut b = many_notes(&mut arena, &dir);
    b.d.no_answer = Some(hand_sync::Reason::NoAnswer);
    let broken = |b: &mut Bench, seed| {
        let before = disk::cut::flushes();
        assert!(over(&Cable::new(1 << 16), &mut b.d, &b.key, &b.p, Options::default(), seed).0.is_err());
        (disk::cut::flushes() - before, backup::list(&b.p).unwrap().len())
    };
    let (flushes, backups) = broken(&mut b, 1);
    assert!(flushes > 300 && backups == 1);
    assert_eq!(broken(&mut b, 2), (1, 1));
    // One that differs in anything is another one.
    std::fs::write(b.p.folder.join("Notes/here 7.md"), "here 7 again").unwrap();
    assert_eq!(broken(&mut b, 3).1, 2);
    std::fs::remove_file(b.p.folder.join("Notes/here 8.md")).unwrap();
    assert_eq!(broken(&mut b, 4).1, 3);
    std::fs::write(b.p.folder.join("Notes/new.md"), "new").unwrap();
    assert_eq!(broken(&mut b, 5).1, 4);
    add(&mut b.d, Kind::NOTE, 0, &note("new there"));
    assert_eq!(broken(&mut b, 6).1, 5);
    assert_eq!(broken(&mut b, 7), (1, 5));
    let last = || b.p.backups().join(backup::list(&b.p).unwrap().pop().unwrap());
    assert_eq!(tree(&last().join("files")), tree(&b.p.folder));
    // Nor does one do in which somebody has changed something.
    let file = last().join("files/Notes/new.md");
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink("/dev/null", file).unwrap();
    assert_eq!(broken(&mut b, 8).1, 6);
}

/// The disk does nothing at all before the device is done: it never waits for
/// it. Afterwards all is there.
#[test]
fn a_slow_disk_ends_no_get() {
    let mut arena = small();
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let key = paired(&mut d, &mut Random(3));
    // One is long enough to be flushed on the way.
    let long: Vec<u8> = (0..9_000_000u32).map(|i| (i.wrapping_mul(0x9E37_79B1) >> 24) as u8).collect();
    d.card.files = vec![("a".into(), b"words".to_vec()), ("b".into(), long.clone()), ("c".into(), b"last".to_vec())];
    let dir = Scratch::new("get-slow");
    let files = get::plan(&["/a", "/b", "/c", "/none"], &dir, false).unwrap();
    let gate = disk::cut::Gate::default();
    disk::cut::set_gate(Some(gate.clone()));
    let cable = Cable::new(1 << 16);
    let (us, them) = cable.ends();
    let mut m = Box::new(Memory::NEW);
    let mut told = Vec::new();
    let tell = |name: &str, _: u64, all: u64, end: Option<Result<(), hand_sync::Reason>>| {
        told.extend(end.map(|e| (name.to_owned(), all, e.is_ok())));
    };
    let (r, done) = both(
        &cable,
        async {
            get::get(Fetch::open(us, &key, &me(), &[7; hand_sync::RANDOM], &mut m).await?, &files, false, tell, None)
                .await
        },
        async {
            let done = serve(them, &mut d, &mut Box::new(Memory::NEW)).await;
            gate.open();
            done
        },
    );
    disk::cut::set_gate(None);
    assert_eq!(r.unwrap_or_else(|e| panic!("{e}")), 3);
    assert_eq!(done, Ok(Done::Gave { files: 3, bytes: 9_000_009 }));
    told.sort();
    let line = |n: &str, all, good| (n.to_owned(), all, good);
    assert_eq!(told, [line("a", 5, true), line("b", 9_000_000, true), line("c", 4, true), line("none", 0, false)]);
    assert!(std::fs::read(dir.join("b")).unwrap() == long);
    assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 3);
}

/// What is to go to the card was read before the device is asked. A file that
/// is left out is not in the way of the next one.
#[test]
fn files_are_read_ahead() {
    let mut arena = small();
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let key = paired(&mut d, &mut Random(3));
    let dir = Scratch::new("put-ahead");
    let send = |d: &mut Device, ready: &put::Ready| {
        let cable = Cable::new(1 << 16);
        let (us, them) = cable.ends();
        let mut m = Box::new(Memory::NEW);
        let ours = async {
            let device = hand_sync::Files::open(us, &key, &me(), &[7; hand_sync::RANDOM], &mut m).await?;
            put::put(device, ready, "/", false, |_, _, _, _| {}).await
        };
        both(&cable, ours, serve(them, d, &mut Box::new(Memory::NEW)))
    };
    let song: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
    let paths = ["song", "empty", "words"].map(|n| dir.join(n));
    for (path, bytes) in paths.iter().zip([&song[..], b"", b"words"]) {
        std::fs::write(path, bytes).unwrap();
    }
    let ready = put::read(&paths.each_ref().map(|p| &**p), |_, _, _| {}).unwrap();
    // The disk has gone.
    paths.iter().for_each(|p| std::fs::remove_file(p).unwrap());
    let (r, done) = send(&mut d, &ready);
    assert_eq!((r.unwrap(), done), (3, Ok(Done::Took { files: 3, bytes: 100_005 })));
    let card = |d: &Device| d.card.files.iter().map(|f| (f.0.clone(), f.1.len())).collect::<Vec<_>>();
    assert!(d.card.files[0].1 == song);

    // This one is longer than what is read ahead, and there already.
    let (long, short) = (dir.join("song"), dir.join("short"));
    std::fs::File::create(&long).unwrap().set_len(40 << 20).unwrap();
    std::fs::write(&short, "short").unwrap();
    let ready = put::read(&[&long, &short], |_, _, _| {}).unwrap();
    assert_eq!(send(&mut d, &ready).0.unwrap(), 1);
    let name = |n: &str, len| (n.to_owned(), len);
    assert_eq!(card(&d), [name("song", 100_000), name("empty", 0), name("words", 5), name("short", 5)]);

    // Shorter by the time that it is read, which is told.
    let long = dir.join("long");
    std::fs::File::create(&long).unwrap().set_len(20 << 20).unwrap();
    let ready = put::read(&[&long], |_, _, _| {}).unwrap();
    std::fs::File::options().write(true).open(&long).unwrap().set_len(17 << 20).unwrap();
    let e = send(&mut d, &ready).0.unwrap_err().to_string();
    assert!(e.contains("shorter just now"), "{e}");
}

/// What an earlier version has kept of a pairing: the key is old, and the rest
/// is what the computer needs to pair again as the same one.
#[test]
fn an_old_pairing_is_known() {
    use crate::state::Pairing;
    use sha2::{Digest, Sha256};
    let dir = Scratch::new("old");
    let file = dir.join("pairing");
    let texts = ["desk", "port", "/folder"].map(|t| [&(t.len() as u32).to_le_bytes()[..], t.as_bytes()].concat());
    for (number, is_old) in [(1, true), (2, false)] {
        let head = format!("handsync pairing {number}\n");
        let all = [head.as_bytes(), &[7; 16], &[8; 32], &[9], &texts.concat()].concat();
        std::fs::write(&file, [&all[..], &Sha256::digest(&all)].concat()).unwrap();
        let p = Pairing::load(&file).unwrap().unwrap();
        assert_eq!((p.computer, p.replica, &*p.folder, p.is_old), ([7; 16], 9, "/folder", is_old));
        std::fs::write(&file, &all).unwrap();
        assert!(Pairing::load(&file).is_err());
    }
}
