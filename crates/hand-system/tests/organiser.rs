//! The organiser through the traits that the screens use, on simulated flash.

use hand_apps::services::*;
use hand_apps::strings::EN;
use hand_pim::record;
use hand_pim::store::{Class, Env, MAX_CONTENT};
use hand_pim::time::Local;
use hand_pim::zone::Zone;
use hand_sim::flash::Flash;
use hand_system::Work;
use hand_system::organiser::{Memories, Organiser};

/// Less than the device has, so that the tests are quick.
type Small = Memories<2048, 4096, 256, 40_000>;
type Org = Organiser<'static, Flash>;

const SIZE: usize = 1 << 20;
/// Thursday 24 December 2026.
const TODAY: Day = 20_811;
const KEY: [u8; 32] = [7; 32];

fn random(out: &mut [u8]) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEED: AtomicU32 = AtomicU32::new(1);
    for b in out {
        *b = (SEED.fetch_add(1, Ordering::Relaxed).wrapping_mul(2_654_435_761) >> 24) as u8;
    }
}

struct Now;
impl Env for Now {
    fn now(&mut self) -> u32 {
        1
    }
    fn random(&mut self, out: &mut [u8]) {
        random(out);
    }
}

fn wait<T>(f: impl Future<Output = T>) -> T {
    let mut f = std::pin::pin!(f);
    loop {
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        if let std::task::Poll::Ready(t) = f.as_mut().poll(&mut cx) {
            return t;
        }
    }
}

/// Memory that no stack has to hold, given up for the length of the test.
fn memory() -> &'static mut Small {
    let make = std::thread::Builder::new().stack_size(32 << 20).spawn(|| Box::new(Small::new()));
    Box::leak(make.unwrap().join().unwrap())
}

fn mount(flash: &Flash) -> Org {
    let (mut o, _) = Organiser::mount(flash.clone(), memory(), random, &EN).unwrap();
    o.set_time(at(TODAY, 10 * 60 + 41), Zone::Floating, 0);
    o
}

fn new() -> (Flash, Org) {
    let (mut flash, mut work) = (Flash::new(SIZE), hand_pim::store::Work::NEW);
    Org::format(&mut flash, &mut work).unwrap();
    let o = mount(&flash);
    (flash, o)
}

fn at(day: Day, minute: i64) -> i64 {
    i64::from(day) * 86_400 + minute * 60
}

fn write(o: &mut Org, f: Field, id: u32, s: &str) {
    let t = o.text(f, id).unwrap();
    let end = t.text().len();
    assert!(t.splice(0..end, s));
}

fn event(o: &mut Org, title: &str, t: Times) -> u32 {
    let id = o.add(Record::Event, Moment { day: t.day, minute: t.from });
    write(o, Field::EventTitle, id, title);
    o.set_times(id, t);
    id
}

fn day(o: &Org, d: Day) -> Vec<(String, u16, u16)> {
    (0..).map_while(|i| o.event(d, i)).map(|e| (e.title.as_str().into(), e.from, e.to)).collect()
}

#[test]
fn what_is_typed_survives_a_restart() {
    let (flash, mut o) = new();
    let id = o.add_note();
    let t = o.note_text(id).unwrap();
    for c in "Shopping\nRice, limes".chars() {
        let end = t.text().len();
        assert!(t.splice(end..end, c.encode_utf8(&mut [0; 4])));
    }
    // The page asks for this at each letter: it is right, and nothing is written.
    let steps = flash.steps();
    assert_eq!(o.note_head(id).unwrap().title, "Shopping");
    assert_eq!(o.work(), Work::Idle);
    assert_eq!(flash.steps(), steps);
    // A second later it is stored by itself.
    o.set_time(at(TODAY, 642), Zone::Floating, 1100);
    assert_eq!(o.work(), Work::More);
    assert!(flash.steps() > steps);
    drop(o);
    let mut o = mount(&flash);
    assert_eq!(o.notes(), 1);
    let head = o.note(0).unwrap();
    assert_eq!((head.title.as_str(), head.preview.as_str()), ("Shopping", "Rice, limes"));
    assert_eq!(o.note_text(head.id).unwrap().text(), "Shopping\nRice, limes");
}

#[test]
fn power_can_go_at_any_step_of_saving() {
    let mut old = 0;
    for steps in 0..60 {
        let (flash, mut o) = new();
        let id = o.add_note();
        write_note(&mut o, id, "first");
        o.save().unwrap();
        write_note(&mut o, id, "second, and longer");
        flash.cut_after(Some(steps));
        let done = o.save();
        drop(o);
        flash.cut_after(None);
        let mut o = mount(&flash);
        let text = o.note_text(id).unwrap().text().to_string();
        assert!(text == "first" || text == "second, and longer", "{steps}: {text}");
        assert!(done.is_err() || text != "first", "{steps}: said that it was stored");
        old += u32::from(text == "first");
    }
    assert!((1..60).contains(&old), "{old}: no cut hit the middle");
}

fn write_note(o: &mut Org, id: u32, s: &str) {
    let t = o.note_text(id).unwrap();
    let end = t.text().len();
    assert!(t.splice(0..end, s));
}

#[test]
fn text_stays_in_memory_when_flash_fails() {
    let (flash, mut o) = new();
    let (a, b) = (o.add_note(), o.add_note());
    write_note(&mut o, a, "keep me");
    flash.cut_after(Some(0));
    assert!(o.save().is_err());
    // Opening another one would lose it.
    assert!(o.note_text(b).is_none());
    assert!(o.problem().is_some());
    assert_eq!(o.note_text(a).unwrap().text(), "keep me");
    flash.cut_after(None);
    assert!(o.note_text(b).is_some());
    assert_eq!(o.note_text(a).unwrap().text(), "keep me");
}

#[test]
fn a_day_lists_all_kinds_of_events_in_order() {
    let (_, mut o) = new();
    let t = Times { day: TODAY, from: 600, to: 660, ..Times::default() };
    event(&mut o, "Late", Times { from: 1380, to: 1500, ..t });
    event(&mut o, "Ten", t);
    event(&mut o, "Fair", Times { all_day: true, ..t });
    // Every weekday since Monday the 7th: also on the 24th, not on the 26th.
    event(&mut o, "Stand-up", Times { day: TODAY - 17, from: 555, to: 570, repeat: Repeat::Weekdays, ..t });
    let names = |o: &Org, d| day(o, d).into_iter().map(|e| e.0).collect::<Vec<_>>();
    assert_eq!(names(&o, TODAY), ["Fair", "Stand-up", "Ten", "Late"]);
    // Over midnight it is on both days, cut at the day's ends.
    assert_eq!(day(&o, TODAY)[3].1..day(&o, TODAY)[3].2, 1380..1440);
    assert_eq!(day(&o, TODAY + 1), [("Late".into(), 0, 60), ("Stand-up".into(), 555, 570)]);
    assert_eq!(day(&o, TODAY + 2), []);
    assert!(o.event(TODAY, 0).unwrap().all_day);
    assert_eq!(o.parts(TODAY), 0b101);
    assert_eq!(o.next_busy(TODAY + 2), Some(TODAY + 4));
    assert_eq!(o.last_busy(TODAY), Some(TODAY - 1));
    assert_eq!(o.last_busy(TODAY - 17), None);
}

#[test]
fn far_days_are_found_both_ways() {
    let (_, mut o) = new();
    let t = Times { day: TODAY, from: 600, to: 660, ..Times::default() };
    event(&mut o, "Before", Times { day: TODAY - 300, ..t });
    event(&mut o, "After", Times { day: TODAY + 300, ..t });
    assert_eq!(o.next_busy(TODAY), Some(TODAY + 300));
    assert_eq!(o.next_busy(TODAY + 300), Some(TODAY + 300));
    assert_eq!(o.next_busy(TODAY + 301), None);
    assert_eq!(o.last_busy(TODAY), Some(TODAY - 300));
    assert_eq!(o.last_busy(TODAY - 300), None);
    assert_eq!(o.last_busy(TODAY + 60), Some(TODAY - 300));
    assert_eq!(o.last_busy(TODAY + 90), None, "a year is enough");
}

#[test]
fn a_crowded_calendar_loses_no_day() {
    let (_, mut o) = new();
    // 25 each day for 50 days is more than one span holds.
    for d in 0..50 {
        for i in 0..25 {
            o.add(Record::Event, Moment { day: TODAY + d, minute: 60 + i });
        }
    }
    for d in 0..50 {
        assert_eq!(day(&o, TODAY + d).len(), 25, "day {d}");
    }
    assert_eq!(o.next_busy(TODAY + 50), None);
    assert_eq!(o.last_busy(TODAY + 80), Some(TODAY + 49));
}

#[test]
fn times_come_back_as_they_were_set() {
    let (_, mut o) = new();
    let id = o.add(Record::Event, Moment { day: TODAY, minute: 600 });
    let start = Times { day: TODAY, from: 600, to: 660, ..Times::default() };
    assert_eq!(o.times(id), Some(start));
    for repeat in Repeat::ALL {
        for alarms in [&[][..], &[0], &[15, 1440], &[0, 5, 60, 10_080]] {
            let alarms = alarms.iter().copied().collect();
            for (from, to) in [(0, 1), (600, 660), (1380, 1500), (600, 600 + 3 * 1440)] {
                let t = Times { day: TODAY + 3, from, to, all_day: false, repeat, alarms };
                o.set_times(id, t);
                assert_eq!(o.times(id), Some(t));
            }
        }
    }
    // The picker gives an end before the start for the next day.
    o.set_times(id, Times { from: 1380, to: 60, ..start });
    assert_eq!(o.times(id).unwrap().to, 1500);
    o.set_times(id, Times { all_day: true, ..start });
    assert!(o.times(id).unwrap().all_day);
    o.set_times(id, Times { all_day: false, ..start });
    assert_eq!(o.times(id), Some(start));
}

/// A record as an import would leave it.
fn put(o: &mut Org, kind: record::Kind, encode: impl FnOnce(&mut [u8]) -> usize) -> u32 {
    let mut buf = vec![0; MAX_CONTENT];
    let len = encode(&mut buf);
    wait(o.store().add(Class::new(kind), &buf[..len], &mut Now)).unwrap()
}

#[test]
fn what_the_screens_cannot_say_is_kept() {
    let (_, mut o) = new();
    let start = Local { day: TODAY, secs: 36_000 };
    let mut alarms = record::Alarms::default();
    alarms.add(10);
    alarms.add(60);
    let e = record::Event {
        title: "Class",
        start,
        length: 5400,
        other_rule: "FREQ=MONTHLY;BYDAY=-1FR",
        alarms,
        uid: "a@b",
        ..record::Event::default()
    };
    let id = put(&mut o, record::Kind::EVENT, |b| e.encode(b).unwrap().len());
    let t = o.times(id).unwrap();
    assert_eq!((t.repeat, t.alarms.as_slice()), (Repeat::Other, &[10, 60][..]));
    write(&mut o, Field::EventTitle, id, "Class, moved");
    o.set_times(id, Times { from: 660, to: 750, ..t });
    let mut buf = vec![0; MAX_CONTENT];
    let content = wait(o.store().read(id, &mut buf)).unwrap().1;
    let new = record::Event::decode(content).unwrap();
    assert_eq!((new.title, new.start.secs, new.length), ("Class, moved", 39_600, 5400));
    assert_eq!((new.other_rule, new.uid, new.alarms.as_slice()), (e.other_rule, e.uid, e.alarms.as_slice()));

    // A contact with more numbers than the screen has fields.
    use record::{Contact, Label, Reach, ReachKind, Reaches};
    let r = |kind, label, value| Reach { kind, label, value };
    let all = [
        r(ReachKind::Phone, Label::Work, "+15550100"),
        r(ReachKind::Phone, Label::Mobile, "+15550101"),
        r(ReachKind::Email, Label::Home, "p@example.org"),
    ];
    let c = Contact { given: "Priya", reach: Reaches::List(&all), ..Contact::default() };
    let id = put(&mut o, record::Kind::CONTACT, |b| c.encode(b).unwrap().len());
    assert_eq!(o.text(Field::Mobile, id).unwrap().text(), "+15550101");
    write(&mut o, Field::Mobile, id, "");
    write(&mut o, Field::Email, id, "q@example.org");
    write(&mut o, Field::Mesh, id, "ab12");
    let content = wait(o.store().read(id, &mut buf)).unwrap().1;
    let new = Contact::decode(content).unwrap();
    let got: Vec<_> = new.reach.iter().map(|r| (r.kind, r.label, r.value)).collect();
    assert_eq!(
        got,
        [
            (ReachKind::Phone, Label::Work, "+15550100"),
            (ReachKind::Email, Label::Home, "q@example.org"),
            (ReachKind::Mesh, Label::None, "ab12")
        ]
    );
}

#[test]
fn contacts_are_sorted_and_looked_up() {
    let (_, mut o) = new();
    let people = [("Sam", "Bright"), ("Priya", "Devi"), ("", "Adler"), ("Zoë", "Émile"), ("Fox", "")];
    for (given, family) in people {
        let id = o.add(Record::Contact, Moment::default());
        write(&mut o, Field::Given, id, given);
        write(&mut o, Field::Family, id, family);
    }
    let names = |o: &Org| (0..o.contacts()).map(|i| o.contact_row(i).unwrap().name.to_string()).collect::<Vec<_>>();
    assert_eq!(names(&o), ["Adler", "Bright, Sam", "Devi, Priya", "Émile, Zoë", "Fox"]);
    for (what, want) in [("pri", "Devi, Priya"), ("emi", "Émile, Zoë"), ("BRI", "Bright, Sam")] {
        o.look_up(what);
        assert_eq!(names(&o), [want]);
    }
    o.look_up("xyz");
    assert_eq!(o.contacts(), 0);
    o.look_up("");
    let id = o.contact_row(2).unwrap().id;
    write(&mut o, Field::Mobile, id, "+1 (555) 010-0163");
    assert_eq!(o.whose("+15550100163").unwrap().1, "Priya Devi");
    let c = Contact { star: true, birthday: Some((2, 29)), category: Some(3), ..o.contact(id).unwrap() };
    o.set_contact(id, &c);
    assert_eq!(o.contact(id), Some(c));
}

#[test]
fn tasks_repeat_and_come_back() {
    let (_, mut o) = new();
    let id = o.add(Record::Task, Moment::default());
    write(&mut o, Field::TaskTitle, id, "Water the plants");
    let t = Task { due: Some(TODAY), repeat: Repeat::Weekly, remind: Some(480), priority: 2, ..o.task(id).unwrap() };
    o.set_task(id, &t);
    assert_eq!(o.task(id), Some(t));
    // Done: it waits for next week.
    o.set_task(id, &Task { done: true, ..t });
    let next = o.task(id).unwrap();
    assert_eq!((next.due, next.done, next.remind), (Some(TODAY + 7), false, Some(480)));
    let once = Task { repeat: Repeat::Never, ..next };
    o.set_task(id, &once);
    o.set_task(id, &Task { done: true, ..once });
    assert!(o.task(id).unwrap().done);
    o.show_done(false);
    assert_eq!(o.tasks(), 0);
    o.show_done(true);
    assert_eq!(o.tasks(), 1);
    o.trash(Record::Task, id);
    assert_eq!((o.tasks(), o.task(id)), (0, None));
    o.restore(Record::Task, id);
    assert_eq!(o.task_row(0).unwrap().title, "Water the plants");
}

#[test]
fn alarms_ring_once_and_can_wait() {
    let (_, mut o) = new();
    let t = Times { day: TODAY, from: 660, to: 720, alarms: [10].into_iter().collect(), ..Times::default() };
    let id = event(&mut o, "Lunch", t);
    write(&mut o, Field::EventPlace, id, "Pier café");
    assert_eq!(o.next_alarm(), Some(at(TODAY, 650)));
    assert!(!o.rings());
    let a = o.alarm().unwrap();
    assert_eq!((a.title.as_str(), a.note.as_str(), a.at.moment().minute), ("Lunch", "Pier café", 650));
    assert_eq!(a.more, "Starts at 11:00");
    o.set_time(at(TODAY, 650) + 1, Zone::Floating, 0);
    assert!(o.rings());
    assert!(!o.rings());
    o.snooze(5);
    assert_eq!(o.next_alarm(), Some(at(TODAY, 655) + 1));
    o.set_time(at(TODAY, 656), Zone::Floating, 0);
    assert!(o.rings());
    o.stop_alarm();
    assert_eq!(o.next_alarm(), None);
}

#[test]
fn private_notes_are_shut_without_the_key() {
    let (flash, mut o) = new();
    let id = o.add_note();
    write_note(&mut o, id, "The gate code is 2491");
    assert!(!o.set_private(Record::Note, id, true), "there is no key yet");
    o.unlock(&KEY).unwrap();
    assert!(o.set_private(Record::Note, id, true));
    write_note(&mut o, id, "The gate code is 2492");
    let found = |o: &Org| {
        let mut n = 0;
        o.find("gate", &mut |_| n += 1);
        n
    };
    assert_eq!(found(&o), 1);
    o.lock();
    let shut = |o: &mut Org| {
        let head = o.note(0).unwrap();
        assert!(head.private && head.title.is_empty() && head.preview.is_empty());
        assert!(o.note_text(id).is_none());
        assert_eq!(found(o), 0);
    };
    shut(&mut o);
    drop(o);
    let mut o = mount(&flash);
    shut(&mut o);
    assert!(o.unlock(&[8; 32]).is_err());
    o.unlock(&KEY).unwrap();
    assert_eq!(o.note_text(id).unwrap().text(), "The gate code is 2492");
}

#[test]
fn categories_have_names_and_filter() {
    let (flash, mut o) = new();
    assert!(o.name_category(Record::Note, 0, "Workshop"));
    assert!(o.name_category(Record::Note, 1, "Hut"));
    assert!(o.name_category(Record::Contact, 0, "Neighbours"));
    let (a, b) = (o.add_note(), o.add_note());
    o.set_note_category(a, Some(0));
    write_note(&mut o, b, "Other");
    o.show_category(Record::Note, Some(0));
    assert_eq!((o.notes(), o.note(0).unwrap().id), (1, a));
    // A new one belongs to what is shown.
    let c = o.add_note();
    assert_eq!((o.notes(), o.note_head(c).unwrap().category.as_str()), (2, "Workshop"));
    drop(o);
    let o = mount(&flash);
    assert_eq!(o.category(Record::Note, 1).unwrap(), "Hut");
    assert_eq!(o.category(Record::Note, 2), None);
    // Each kind has its own.
    assert_eq!(o.category(Record::Contact, 0).unwrap(), "Neighbours");
    assert_eq!(o.category(Record::Contact, 1), None);
}

#[test]
fn a_new_category_has_none_of_the_records_of_one_that_was_deleted() {
    let (flash, mut o) = new();
    let hut = o.make_category(Record::Task, "Hut").unwrap();
    let home = o.make_category(Record::Task, "Home").unwrap();
    let id = o.add(Record::Task, Moment::default());
    o.set_category(Record::Task, id, Some(hut));
    // Without its name it is none, and with it it is as before.
    assert!(o.name_category(Record::Task, hut, ""));
    assert_eq!((o.category(Record::Task, hut.into()), o.category_of(Record::Task, id)), (None, None));
    assert!(o.name_category(Record::Task, hut, "Hut"));
    assert_eq!(o.category_of(Record::Task, id), Some(hut));
    assert!(o.name_category(Record::Task, hut, ""));
    // The others get numbers that nobody has, as long as there are any.
    let new: Vec<u8> = (2..CATEGORIES).map(|i| o.make_category(Record::Task, &format!("C{i}")).unwrap()).collect();
    assert!(!new.contains(&hut) && !new.contains(&home));
    assert_eq!(o.category_of(Record::Task, id), None);
    // Then its own, which it loses.
    assert_eq!(o.make_category(Record::Task, "Last"), Some(hut));
    assert_eq!(o.make_category(Record::Task, "One more"), None);
    drop(o);
    let o = mount(&flash);
    assert_eq!((0..).map_while(|i| o.category(Record::Task, i)).count(), CATEGORIES);
    assert_eq!((o.category_of(Record::Task, id), o.category(Record::Note, 0)), (None, None));
}

#[test]
fn a_category_and_letters_narrow_the_contacts_together() {
    let (_, mut o) = new();
    let mut add = |name: &str, category| {
        let id = o.add(Record::Contact, Moment::default());
        write(&mut o, Field::Family, id, name);
        let c = o.contact(id).unwrap();
        o.set_contact(id, &Contact { category, ..c });
        id
    };
    let brandt = add("Brandt", Some(0));
    let ids = [add("Braun", None), add("Abel", Some(0)), brandt, add("Bruns", Some(0)), add("Zeller", None)];
    let seen = |o: &Org| (0..).map_while(|i| o.contact_row(i)).map(|r| r.id).collect::<Vec<_>>();
    assert_eq!(seen(&o), [ids[1], ids[2], ids[0], ids[3], ids[4]]);
    o.look_up("br");
    assert_eq!(seen(&o), [ids[2], ids[0], ids[3]]);
    o.show_category(Record::Contact, Some(0));
    assert_eq!(seen(&o), [ids[2], ids[3]]);
    o.look_up("");
    assert_eq!(seen(&o), [ids[1], ids[2], ids[3]]);
    o.trash(Record::Contact, ids[2]);
    assert_eq!(seen(&o), [ids[1], ids[3]]);
}

/// Lets the organiser do all that waits, long after the last touch.
fn rest(o: &mut Org, day: Day, ms: u64) {
    o.set_time(at(day, 700), Zone::Floating, ms);
    let mut steps = 0;
    while o.work() != Work::Idle {
        steps += 1;
        assert!(steps < 10_000, "the work never ends");
    }
}

#[test]
fn the_trash_keeps_for_thirty_days_and_not_longer() {
    let (flash, mut o) = new();
    let note = o.add_note();
    write_note(&mut o, note, "Seeds");
    let weekly = Times { day: TODAY, from: 600, to: 660, repeat: Repeat::Weekly, ..Times::default() };
    let series = event(&mut o, "Choir", weekly);
    let moved = o.take_out(series, TODAY + 7).unwrap();
    let list = |o: &Org| (o.notes(), day(o, TODAY).len(), day(o, TODAY + 7).len());
    assert_eq!(list(&o), (1, 1, 1));
    o.trash_note(note);
    o.trash(Record::Event, series);
    assert_eq!(list(&o), (0, 0, 0));
    assert!(o.note_text(note).is_none() && o.note_head(note).is_none());
    drop(o);

    // After a restart and nearly a month everything can still come back.
    let mut o = mount(&flash);
    rest(&mut o, TODAY + 29, 10_000);
    o.restore_note(note);
    o.restore(Record::Event, series);
    assert_eq!(list(&o), (1, 1, 1));
    assert_eq!(o.event(TODAY + 7, 0).unwrap().id, moved);
    assert_eq!(o.note_text(note).unwrap().text(), "Seeds");

    o.trash_note(note);
    rest(&mut o, TODAY + 60, 20_000);
    o.restore_note(note);
    assert_eq!(o.notes(), 0);
    assert_eq!(o.problem(), None);
}

/// What the trash lists, each with the days it has left.
fn thrown(o: &Org) -> Vec<(Waste, String, Option<u8>)> {
    let all = (0..o.thrown()).map(|i| o.thrown_at(i).unwrap());
    all.map(|t| (t.what, t.title.as_str().into(), t.since.map(|s| s.1))).collect()
}

#[test]
fn the_trash_lists_all_kinds_and_gives_them_back() {
    let (flash, mut o) = new();
    o.unlock(&KEY).unwrap();
    let weekly = Times { day: TODAY, from: 600, to: 660, repeat: Repeat::Weekly, ..Times::default() };
    let series = event(&mut o, "Choir", weekly);
    // It goes along with its series, and is no row of its own.
    o.take_out(series, TODAY + 7).unwrap();
    let person = o.add(Record::Contact, Moment::default());
    write(&mut o, Field::Family, person, "Okafor");
    let task = o.add(Record::Task, Moment::default());
    write(&mut o, Field::TaskTitle, task, "Oil the hinge");
    let secret = o.add_note();
    write_note(&mut o, secret, "The gate code is 2491");
    assert!(o.set_private(Record::Note, secret, true));
    let all = [(Record::Event, series), (Record::Contact, person), (Record::Task, task), (Record::Note, secret)];
    for (i, (what, id)) in all.into_iter().enumerate() {
        o.set_time(at(TODAY + i as Day, 700), Zone::Floating, 0);
        o.trash(what, id);
    }
    let row = |what, title: &str, left| (what, title.to_string(), Some(left));
    let rest =
        [row(Waste::Task, "Oil the hinge", 29), row(Waste::Contact, "Okafor", 28), row(Waste::Event, "Choir", 27)];
    assert_eq!(thrown(&o)[0], row(Waste::Note, "The gate code is 2491", 30));
    assert_eq!(thrown(&o)[1..], rest);
    drop(o);

    // Without the key a private one keeps its title to itself.
    let mut o = mount(&flash);
    o.set_time(at(TODAY + 3, 700), Zone::Floating, 0);
    assert_eq!(thrown(&o)[0], row(Waste::Note, "", 30));
    assert!(o.thrown_at(0).unwrap().private);
    assert_eq!(thrown(&o)[1..], rest);
    for (what, id) in all {
        o.restore(what, id);
    }
    assert_eq!((o.thrown(), o.notes(), o.tasks(), o.contacts()), (0, 1, 1, 1));
    assert_eq!((day(&o, TODAY).len(), day(&o, TODAY + 7).len()), (1, 1));
    o.unlock(&KEY).unwrap();
    assert_eq!(o.note_text(secret).unwrap().text(), "The gate code is 2491");
    assert_eq!(o.problem(), None);
}

#[test]
fn what_leaves_the_trash_by_hand_is_gone() {
    let (flash, mut o) = new();
    let ids: Vec<u32> = (0..100)
        .map(|i| {
            let id = o.add_note();
            write_note(&mut o, id, &format!("Note {i}"));
            id
        })
        .collect();
    ids[1..].iter().for_each(|id| o.trash_note(*id));
    let one = o.thrown_at(5).unwrap();
    o.drop_thrown(one.what, one.id);
    // One that is not in the trash is none of its business.
    o.drop_thrown(Waste::Note, ids[0]);
    assert_eq!((o.thrown(), o.notes()), (98, 1));
    assert!(thrown(&o).iter().all(|t| t.1 != *one.title));

    // What is thrown away or brought back while it is being emptied stays.
    let back = o.thrown_at(0).unwrap().id;
    o.empty_trash();
    assert_eq!(o.thrown(), 0);
    o.restore_note(back);
    o.trash_note(ids[0]);
    rest(&mut o, TODAY, 100);
    assert_eq!(thrown(&o), [(Waste::Note, "Note 0".into(), Some(30))]);
    assert_eq!((o.notes(), o.note(0).unwrap().id, o.problem()), (1, back, None));
    drop(o);
    let mut o = mount(&flash);
    assert_eq!((o.thrown(), o.notes()), (1, 1));
    o.restore_note(ids[50]);
    assert_eq!(o.notes(), 1);
    // Switched off at once, it is empty all the same, and goes on.
    let _ = o.problem();
    o.empty_trash();
    o.save().unwrap();
    drop(o);
    let mut o = mount(&flash);
    assert_eq!(o.thrown(), 0);
    rest(&mut o, TODAY, 100);
    o.restore_note(ids[0]);
    assert_eq!((o.thrown(), o.notes()), (0, 1), "only those that were brought back");
}

#[test]
fn nothing_is_too_old_without_a_clock() {
    let (flash, mut o) = new();
    let note = o.add_note();
    write_note(&mut o, note, "Seeds");
    o.trash_note(note);
    drop(o);
    let mut o = Organiser::mount(flash.clone(), memory(), random, &EN).unwrap().0;
    o.set_time(0, Zone::Floating, 10_000);
    while o.work() != Work::Idle {}
    // It counts from the first moment that is known.
    assert_eq!(thrown(&o), [(Waste::Note, "Seeds".into(), Some(30))]);
    o.restore_note(note);
    assert_eq!(o.notes(), 1);
}

#[test]
fn old_text_is_overwritten_at_once() {
    let (flash, mut o) = new();
    let lies_there = |what: &str| flash.bytes().windows(what.len()).any(|w| w == what.as_bytes());
    let id = o.add_note();
    write_note(&mut o, id, "The gate code is 2491");
    o.save().unwrap();
    assert!(lies_there("gate code"));
    o.unlock(&KEY).unwrap();
    // The owner is still at it: `ms` does not move on.
    assert!(o.set_private(Record::Note, id, true));
    let mut steps = 0;
    while o.has_remains() {
        assert_eq!(o.work(), Work::More);
        steps += 1;
        assert!(steps < 2000);
    }
    assert!(!lies_there("gate code"));
    assert_eq!(o.note_text(id).unwrap().text(), "The gate code is 2491");
    assert_eq!(o.work(), Work::Idle);
}

#[test]
fn search_goes_through_everything_step_by_step() {
    let (_, mut o) = new();
    let long = "All work and no play. ".repeat(40);
    for i in 0..300 {
        let id = o.add_note();
        write_note(&mut o, id, &format!("Note {i}\n{long}"));
    }
    let id = o.add_note();
    write_note(&mut o, id, "Zebra crossing");
    let t = Times { day: TODAY + 1, from: 600, to: 660, ..Times::default() };
    let e = event(&mut o, "Zebras at the zoo", t);
    let hits = |o: &Org| {
        let mut all = Vec::new();
        o.find("zebra", &mut |h| all.push((h.kind, h.id, h.detail.to_string())));
        all
    };
    hits(&o);
    let mut steps = 0;
    while o.work() != Work::Idle {
        steps += 1;
        assert!(steps < 1000);
    }
    let all = hits(&o);
    assert_eq!((all[0].0, all[0].1), (Kind::Event, e));
    assert_eq!(all[0].2, "Fri 25 Dec, 10:00");
    assert_eq!((all[1].0, all[1].1, all.len()), (Kind::Note, id, 2));
}

#[test]
fn a_full_store_says_so_and_loses_nothing() {
    let (_, mut o) = new();
    let long = "x".repeat(30_000);
    let mut stored = 0;
    let id = loop {
        let id = o.add_note();
        write_note(&mut o, id, &long);
        if o.save().is_err() {
            break id;
        }
        stored += 1;
    };
    assert!((10..50).contains(&stored), "{stored}");
    // The text that did not fit is still there. Making room lets it in.
    assert_eq!(o.note_text(id).unwrap().text(), long);
    let old = (0..o.notes()).map(|i| o.note(i).unwrap().id).find(|i| *i != id).unwrap();
    o.trash_note(old);
    o.save().unwrap();
    let whole = (0..o.notes()).filter(|i| o.note(*i).unwrap().title.starts_with("xx")).count();
    assert_eq!(whole, stored);
}

/// One of a series is changed and one left out; the rest stays as it was,
/// also after a restart, and what was left out can come back.
#[test]
fn one_of_a_series_goes_its_own_way() {
    let (flash, mut o) = new();
    let t = Times { day: TODAY, from: 1380, to: 1500, repeat: Repeat::Daily, ..Times::default() };
    let id = event(&mut o, "Night watch", t);
    let one = o.take_out(id, TODAY + 3).unwrap();
    assert_ne!(one, id);
    let new = o.times(one).unwrap();
    assert_eq!(new, Times { day: TODAY + 3, repeat: Repeat::Never, ..t });
    o.set_times(one, Times { from: 600, to: 660, ..new });
    write(&mut o, Field::EventTitle, one, "Day watch");
    o.leave_out(id, TODAY + 5);
    let check = |o: &Org, fifth: usize| {
        let titles = |d| day(o, TODAY + d).into_iter().map(|e| (e.0, e.1)).collect::<Vec<_>>();
        let watch = |from| ("Night watch".to_string(), from);
        // The night before reaches into each day.
        assert_eq!(titles(2), [watch(0), watch(1380)]);
        assert_eq!(titles(3), [watch(0), ("Day watch".into(), 600)]);
        assert_eq!(titles(4), [watch(1380)]);
        assert_eq!(titles(5).len(), 1 + fifth);
        assert_eq!(titles(7), [watch(0), watch(1380)]);
    };
    check(&o, 0);
    o.save().unwrap();
    check(&mount(&flash), 0);
    o.restore(Record::Event, id);
    check(&o, 1);
    // A day on which it is not, and an event that does not repeat.
    assert_eq!(o.take_out(id, TODAY - 9), None);
    assert_eq!(o.take_out(one, TODAY + 3), None);
    // With the series goes what came from it.
    o.trash(Record::Event, id);
    assert!((0..9).all(|d| day(&o, TODAY + d).is_empty()));
}

/// An alarm after the start, which the screens do not know, stays when
/// another one is added.
#[test]
fn alarms_from_elsewhere_stay() {
    let (_, mut o) = new();
    let mut alarms = record::Alarms::default();
    alarms.add(-20);
    let e = record::Event { start: Local { day: TODAY, secs: 0 }, length: 60, alarms, ..record::Event::default() };
    let id = put(&mut o, record::Kind::EVENT, |b| e.encode(b).unwrap().len());
    let mut t = o.times(id).unwrap();
    assert!(t.alarms.toggle(15));
    o.set_times(id, t);
    let mut buf = vec![0; MAX_CONTENT];
    let content = wait(o.store().read(id, &mut buf)).unwrap().1;
    assert_eq!(record::Event::decode(content).unwrap().alarms.as_slice(), [-20, 15]);
}

/// Every work area counts, whatever was done with a private event last.
#[test]
fn a_lock_leaves_nothing_private_in_memory() {
    const SECRET: &str = "Zzyzx by night";
    type Act = fn(&mut Org, u32);
    let acts: [(&str, Act); 5] = [
        ("written", |_, _| {}),
        ("one day changed", |o, id| assert!(o.take_out(id, TODAY + 2).is_some())),
        ("one day left out", |o, id| o.leave_out(id, TODAY + 1)),
        ("one day left out, another event deleted", |o, id| {
            o.leave_out(id, TODAY + 1);
            let other = o.add(Record::Event, Moment { day: TODAY, minute: 700 });
            o.trash(Record::Event, other);
        }),
        ("deleted and restored", |o, id| {
            o.trash(Record::Event, id);
            assert!(o.restore(Record::Event, id));
        }),
    ];
    let mut left = Vec::new();
    for (what, act) in acts {
        let (flash, _) = new();
        let place: *mut Small = memory();
        // SAFETY: from a box that is given up, and used by nobody else.
        let mut o = Organiser::mount(flash, unsafe { &mut *place }, random, &EN).unwrap().0;
        o.set_time(at(TODAY, 641), Zone::Floating, 0);
        o.unlock(&KEY).unwrap();
        let id = o.add(Record::Event, Moment { day: TODAY, minute: 600 });
        write(&mut o, Field::EventTitle, id, SECRET);
        assert!(o.set_private(Record::Note, id, true));
        o.set_times(id, Times { repeat: Repeat::Daily, ..o.times(id).unwrap() });
        act(&mut o, id);
        o.lock();
        drop(o);
        let found = (0..size_of::<Small>() - SECRET.len()).find(|at| {
            // SAFETY: inside, and all of it was written when it was made.
            SECRET.bytes().enumerate().all(|(i, b)| unsafe { place.cast::<u8>().add(at + i).read_volatile() } == b)
        });
        left.extend(found.map(|at| (what, at)));
    }
    assert_eq!(left, []);
}

/// The next days on which there is anything, from today on.
fn days(o: &Org, n: usize) -> Vec<Day> {
    let mut all = Vec::new();
    let mut from = TODAY;
    while let Some(d) = o.next_busy(from).filter(|_| all.len() < n) {
        all.push(d);
        from = d + 1;
    }
    all.iter().map(|d| d - TODAY).collect()
}

/// Every rule that the owner can make is kept as it was made, and is on the
/// days that it says.
#[test]
fn rules_of_the_owners_own() {
    let cycle = |unit, every, days, spot, until| Cycle { unit, every, days, spot, until };
    let (week, month, year) = (Unit::Week, Unit::Month, Unit::Year);
    let (date, never) = (Spot::Date, Until::Never);
    let jan_28 = day_number(2027, 1, 28) - TODAY;
    let nov_25 = day_number(2027, 11, 25) - TODAY;
    let dec_23 = day_number(2027, 12, 23) - TODAY;
    let (_, mut o) = new();
    for (c, first, want) in [
        (cycle(Unit::Day, 3, 0, date, never), 0, &[0, 3, 6, 9][..]),
        (cycle(Unit::Day, 3, 0, date, Until::Day(TODAY + 8)), 0, &[0, 3, 6]),
        (cycle(Unit::Day, 1, 0, date, Until::Times(2)), 0, &[0, 1]),
        // Mondays and Thursdays of every second week; the week begins on Monday.
        (cycle(week, 2, 0b1001, date, never), 0, &[0, 11, 14, 25]),
        (cycle(week, 1, 0b1001, date, Until::Times(3)), 0, &[0, 4, 7]),
        // The fourth Thursday, and the last one.
        (cycle(month, 1, 0, Spot::Nth, never), 0, &[0, jan_28]),
        (cycle(month, 11, 0, Spot::Nth, never), 0, &[0, nov_25]),
        (cycle(month, 1, 0, Spot::Last, never), 7, &[7, jan_28]),
        // Not in February, April and June.
        (cycle(month, 1, 0, date, Until::Times(3)), 7, &[7, 38, 97]),
        (cycle(year, 1, 0, Spot::Nth, never), 0, &[0, dec_23]),
        (cycle(year, 1, 0, date, Until::Times(2)), 0, &[0, 365]),
    ] {
        let t = Times { day: TODAY + first, from: 600, to: 660, repeat: Repeat::Own(c), ..Times::default() };
        let id = event(&mut o, "All", t);
        assert_eq!(o.times(id), Some(t));
        assert_eq!(days(&o, want.len()), want, "{c:?}");
        if c.until != never {
            assert_eq!(days(&o, 99), want, "{c:?}");
        }
        // Another alarm or title does not touch the rule.
        o.set_times(id, Times { alarms: [10].into_iter().collect(), ..t });
        assert_eq!(o.times(id).unwrap().repeat, t.repeat);
        // A task has the same rules.
        let task = o.add(Record::Task, Moment::default());
        let due = Task { due: Some(t.day), repeat: t.repeat, ..o.task(task).unwrap() };
        o.set_task(task, &due);
        assert_eq!(o.task(task).unwrap(), due);
        o.set_task(task, &Task { done: true, ..due });
        let (after, next) = (o.task(task).unwrap(), want[1]);
        assert_eq!((after.due, after.done), (Some(TODAY + next), false), "{c:?}");
        // And back, with Undo.
        o.set_task(task, &due);
        assert_eq!(o.task(task).unwrap(), due);
        o.trash(Record::Task, task);
        o.trash(Record::Event, id);
    }
}

/// What comes from a computer is told in the same words if they fit exactly,
/// and is kept if they do not.
#[test]
fn rules_from_elsewhere_are_understood_or_left() {
    use hand_pim::rule::Rule;
    let (_, mut o) = new();
    let own = |unit, every, days, spot, until| Repeat::Own(Cycle { unit, every, days, spot, until });
    let (week, month, year, date, never) = (Unit::Week, Unit::Month, Unit::Year, Spot::Date, Until::Never);
    for (rule, want) in [
        ("FREQ=WEEKLY;BYDAY=TH", Repeat::Weekly),
        ("FREQ=DAILY;BYDAY=MO,TU,WE,TH,FR", Repeat::Weekdays),
        ("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TH", own(week, 2, 0b1001, date, never)),
        // It begins on Sundays, which is another rule; not for each week.
        ("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TH;WKST=SU", Repeat::Other),
        ("FREQ=WEEKLY;BYDAY=MO,TH;WKST=SU", own(week, 1, 0b1001, date, never)),
        ("FREQ=WEEKLY;COUNT=6", own(week, 1, 0, date, Until::Times(6))),
        ("FREQ=WEEKLY;COUNT=10000", Repeat::Other),
        ("FREQ=DAILY;INTERVAL=1000", Repeat::Other),
        // 9 in the morning, and a minute less: the last day is one before.
        ("FREQ=DAILY;UNTIL=20261231T090000Z", own(Unit::Day, 1, 0, date, Until::Day(TODAY + 7))),
        ("FREQ=DAILY;UNTIL=20261231T085900Z", own(Unit::Day, 1, 0, date, Until::Day(TODAY + 6))),
        ("FREQ=MONTHLY;BYDAY=4TH", own(month, 1, 0, Spot::Nth, never)),
        ("FREQ=MONTHLY;BYDAY=-1TH", own(month, 1, 0, Spot::Last, never)),
        ("FREQ=MONTHLY;BYMONTHDAY=24;INTERVAL=3", own(month, 3, 0, date, never)),
        ("FREQ=MONTHLY;BYDAY=2TU", Repeat::Other),
        ("FREQ=MONTHLY;BYDAY=4TH,-1TH", Repeat::Other),
        ("FREQ=MONTHLY;BYDAY=-2TH", Repeat::Other),
        ("FREQ=MONTHLY;BYMONTHDAY=-1", Repeat::Other),
        ("FREQ=MONTHLY;BYDAY=TH;BYSETPOS=4", Repeat::Other),
        ("FREQ=YEARLY;BYMONTH=12;BYDAY=4TH", own(year, 1, 0, Spot::Nth, never)),
        ("FREQ=YEARLY;BYDAY=4TH", Repeat::Other),
        ("FREQ=YEARLY;BYMONTH=12;BYMONTHDAY=24", Repeat::Yearly),
        ("FREQ=YEARLY;BYMONTH=6,12", Repeat::Other),
    ] {
        let rule = Rule::parse(rule);
        assert!(rule.is_some());
        let e = record::Event {
            title: "Elsewhere",
            start: Local::new(TODAY, 9, 0),
            zone: Zone::Utc,
            length: 3600,
            rule,
            ..record::Event::default()
        };
        let id = put(&mut o, record::Kind::EVENT, |b| e.encode(b).unwrap().len());
        let t = o.times(id).unwrap();
        assert_eq!(t.repeat, want, "{rule:?}");
        let before = days(&o, 5);
        // Another alarm leaves it all as it was, a minute later only that.
        for to in [t.to, t.to + 1] {
            o.set_times(id, Times { to, alarms: [10].into_iter().collect(), ..t });
            assert_eq!((days(&o, 5), o.times(id).unwrap().repeat), (before.clone(), want), "{rule:?}");
        }
        o.trash(Record::Event, id);
    }
}

/// The days of an event from far away are those of its own zone: as soon as the
/// owner gives it a rule, they are the owner's.
#[test]
fn days_of_another_zone_are_not_taken_for_the_owners() {
    use hand_pim::rule::Rule;
    let (_, mut o) = new();
    let (title, zone) = ("Call", Zone::by_name("Asia/Tokyo").unwrap());
    // Friday at 8 there is Thursday night here.
    let (start, rule) = (Local::new(TODAY + 1, 8, 0), Rule::parse("FREQ=WEEKLY;BYDAY=TU,FR"));
    let e = record::Event { title, start, zone, length: 3600, rule, ..record::Event::default() };
    let id = put(&mut o, record::Kind::EVENT, |b| e.encode(b).unwrap().len());
    let t = o.times(id).unwrap();
    assert_eq!((t.day, t.from, t.repeat), (TODAY, 23 * 60, Repeat::Other));
    assert_eq!(days(&o, 3), [0, 4, 7]);
    let repeat = Repeat::Own(Cycle { every: 1, days: 0b1001, ..Cycle::default() });
    o.set_times(id, Times { repeat, ..t });
    assert_eq!(o.times(id).unwrap(), Times { repeat, ..t });
    assert_eq!(days(&o, 3), [0, 4, 7]);
}

/// From one day on it is another event, and the first part stays as it was.
#[test]
fn a_series_is_changed_from_a_day_on() {
    let (flash, mut o) = new();
    let weekly = Times { day: TODAY, from: 600, to: 660, repeat: Repeat::Weekly, ..Times::default() };
    let id = event(&mut o, "Choir", weekly);
    o.leave_out(id, TODAY + 21);
    assert_eq!(o.split(id, TODAY + 5), None, "it is not on that day");
    assert_eq!(o.split(id, TODAY), Some(id), "there is nothing before the first");
    let new = o.split(id, TODAY + 14).unwrap();
    assert_ne!(new, id);
    assert_eq!(days(&o, 5), [0, 7, 14, 28, 35]);
    assert_eq!(day(&o, TODAY + 14), [("Choir".into(), 600, 660)]);
    o.set_times(new, Times { from: 1080, to: 1140, ..o.times(new).unwrap() });
    write(&mut o, Field::EventTitle, new, "Evening");
    o.times(new);
    drop(o);
    let mut o = mount(&flash);
    assert_eq!(day(&o, TODAY + 7), [("Choir".into(), 600, 660)]);
    assert_eq!(day(&o, TODAY + 14), [("Evening".into(), 1080, 1140)]);
    let c = Cycle { every: 1, until: Until::Day(TODAY + 13), ..Cycle::default() };
    assert_eq!(o.times(id).unwrap().repeat, Repeat::Own(c));
    // Each goes alone.
    o.trash(Record::Event, new);
    assert_eq!(days(&o, 9), [0, 7]);
    o.restore(Record::Event, new);
    o.trash(Record::Event, id);
    assert_eq!(days(&o, 2), [14, 28]);
}
