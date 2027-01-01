//! Records from files of the card and into such, as the owner does it: by keys
//! and by fingers, over the real services. What becomes of each single entry is
//! tried in `hand-pim`.

use hand_apps::Id;
use hand_apps::services::*;
use hand_pim::record::Kind;
use hand_pim::store::{Class, Env};
use hand_sim::card::Card;
use hand_sim::machine::{Disk, Sim, Unit, audio_model, start_unit_with};
use hand_sim::script;
use hand_system::finish;

const PIN: &str = "2468";
/// 24 December 2026, 10:41.
const START: i64 = 20_811 * 86_400 + 38_460;
const TODAY: Day = 20_811;
const OUT: &str = "/HandOS/Export";

type Owned = Sim<Unit>;

fn boot(disk: &Disk, card: Card) -> Owned {
    let mut s = Sim::at(start_unit_with(disk.clone(), Vec::new(), card, audio_model).unwrap(), START);
    s.started();
    s.stage.sys.set_code("", LockStyle::Pin, PIN, true);
    s.wait(300);
    assert!(s.stage.sys.confirm_recovery());
    s.stage.sys.end_check();
    s.wait(1500);
    s
}

fn play(s: &mut Owned, script: &str) {
    script::run(s, script, 1).unwrap();
}

fn state(s: &Owned) -> ExchangeState {
    s.stage.sys.exchange_state()
}

/// Until it says something else than how far it is.
fn settle(s: &mut Owned) -> ExchangeState {
    use ExchangeState::{Looking, Storing, Writing};
    for _ in 0..4000 {
        if !matches!(state(s), Looking(_) | Storing(_) | Writing(_)) {
            break;
        }
        s.wait(100);
    }
    state(s)
}

/// Opens the file of this name in the root of the card, by keys alone.
fn open(s: &mut Owned, name: &str) {
    play(s, "open files; wait 500");
    let i = (0..).map_while(|i| s.stage.sys.file(i)).position(|f| &*f.name == name).expect(name);
    (0..i).for_each(|_| play(s, "key down"));
    play(s, "key enter; wait 100");
}

fn look(s: &mut Owned, name: &str) -> Intake {
    open(s, name);
    assert_eq!(s.stage.shell.screen(), Id::TakeIn);
    match settle(s) {
        ExchangeState::Found(x) => x,
        other => panic!("{other:?}"),
    }
}

/// Yes, by a finger on the button.
fn agree(s: &mut Owned) -> Intake {
    play(s, "tap 50 303; wait 100");
    match settle(s) {
        ExchangeState::Stored(x) => x,
        other => panic!("{other:?}"),
    }
}

/// From the page of the app, by its menu.
fn export(s: &mut Owned, app: &str) -> Handed {
    play(s, &format!("open {app}; wait 300; press sym e; wait 300"));
    assert_eq!(s.stage.shell.screen(), Id::HandOut, "{app}");
    play(s, "key enter; wait 100");
    match settle(s) {
        ExchangeState::Written(h) => h,
        other => panic!("{other:?}"),
    }
}

fn text(s: &mut Owned, path: &str) -> String {
    String::from_utf8(s.helpers.contents(path).expect(path)).unwrap()
}

fn events(s: &Owned, day: Day) -> Vec<String> {
    (0..).map_while(|i| s.stage.sys.event(day, i)).map(|e| e.title.to_string()).collect()
}

fn contacts(s: &Owned) -> usize {
    usize::from(s.stage.sys.to_hand_out(Record::Contact).0)
}

fn all(s: &Owned) -> [(u16, u16); 4] {
    [Record::Event, Record::Contact, Record::Task, Record::Note].map(|k| s.stage.sys.to_hand_out(k))
}

fn note(s: &mut Owned, text: &str, private: bool) {
    let sys = &mut s.stage.sys;
    let id = sys.add_note();
    sys.note_text(id).unwrap().splice(0..0, text);
    assert!(!private || sys.set_private(Record::Note, id, true));
    s.wait(1500);
}

fn event(uid: &str, day: u32, title: &str, more: &str) -> String {
    format!("BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:202612{day:02}T090000\r\nSUMMARY:{title}\r\n{more}END:VEVENT\r\n")
}

fn calendar(inside: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{inside}END:VCALENDAR\r\n")
}

const PEOPLE: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:a\r\nN:Sample;Ada;;;\r\nFN:Ada Sample\r\nTEL:+1 555 0100\r\n\
END:VCARD\r\nBEGIN:VCARD\r\nVERSION:3.0\r\nN:Sample;Ben;;;\r\nFN:Ben Sample\r\nEND:VCARD\r\n";

#[test]
fn a_calendar_comes_in_after_the_owner_has_seen_what_is_in_it() {
    let mut s = boot(&Disk::new(), Card::empty());
    let task = "BEGIN:VTODO\r\nUID:t\r\nSUMMARY:Pack\r\nEND:VTODO\r\n";
    let gone = event("x", 24, "Not any more", "STATUS:CANCELLED\r\n");
    let file = calendar(&(event("1", 24, "Ferry", "") + &event("2", 24, "Dinner", "") + task + &gone));
    assert!(s.helpers.lay("/trip.ics", file.as_bytes()));
    let x = look(&mut s, "trip.ics");
    assert_eq!((x.counts, x.new, x.newer, x.same, x.left), ([3, 0, 1, 0], 3, 0, 0, 1));
    // Only looked at so far, and going back leaves it at that.
    play(&mut s, "key back; wait 300");
    assert_eq!((events(&s, TODAY).len(), state(&s)), (0, ExchangeState::Rest));

    look(&mut s, "trip.ics");
    assert!(s.stage.says("Nothing of yours is deleted."));
    assert_eq!(agree(&mut s).new, 3);
    assert_eq!(events(&s, TODAY), ["Ferry", "Dinner"]);
    assert_eq!(s.stage.sys.to_hand_out(Record::Task).0, 1);
    play(&mut s, "key enter; wait 200");
    assert_eq!(s.stage.shell.screen(), Id::Files);

    // The same once more brings nothing, and there is no button to press.
    let x = look(&mut s, "trip.ics");
    assert_eq!((x.new, x.newer, x.same), (0, 0, 3));
    assert!(s.stage.says("The file brings nothing new."));
    play(&mut s, "key enter; wait 300");
    assert_eq!((s.stage.shell.screen(), events(&s, TODAY).len()), (Id::Files, 2));
}

#[test]
fn contacts_tasks_and_notes_come_too() {
    let mut s = boot(&Disk::new(), Card::empty());
    assert!(s.helpers.lay("/people.vcf", PEOPLE.as_bytes()));
    assert!(s.helpers.lay("/list.CSV", b"title,done,priority\nBread,,1\nMilk,yes,\n"));
    assert!(s.helpers.lay("/idea.md", b"# A hut\nWith a stove.\n"));
    assert_eq!(look(&mut s, "people.vcf").counts, [0, 2, 0, 0]);
    assert_eq!((agree(&mut s).new, contacts(&s)), (2, 2));
    // One of them has no name of its own in the file, and is known by what is in it.
    let x = look(&mut s, "people.vcf");
    assert_eq!((x.new, x.same), (0, 2));
    assert_eq!(look(&mut s, "list.CSV").counts, [0, 0, 2, 0]);
    assert_eq!((agree(&mut s).new, s.stage.sys.to_hand_out(Record::Task).0), (2, 2));

    // A text opens as a book. As a note it comes in by "Open with".
    play(&mut s, "open files; wait 500");
    let i = (0..).map_while(|i| s.stage.sys.file(i)).position(|f| &*f.name == "idea.md").unwrap();
    (0..i).for_each(|_| play(&mut s, "key down"));
    play(&mut s, "press sym w; wait 200; key down; key down; key enter; wait 100");
    assert_eq!(s.stage.shell.screen(), Id::TakeIn);
    assert!(matches!(settle(&mut s), ExchangeState::Found(x) if x.counts == [0, 0, 0, 1]));
    agree(&mut s);
    assert_eq!(s.stage.sys.note(0).unwrap().title.as_str(), "A hut");
}

/// To another device and back. Nothing comes twice, and what is private does
/// not go into a file at all.
#[test]
fn what_was_exported_comes_in_elsewhere_and_is_known_at_home() {
    let mut s = boot(&Disk::new(), Card::empty());
    let daily = event("s", 24, "Swim", "RRULE:FREQ=DAILY;COUNT=3\r\n")
        + "BEGIN:VEVENT\r\nUID:s\r\nRECURRENCE-ID:20261225T090000\r\nDTSTART:20261225T110000\r\nSUMMARY:Swim late\r\nEND:VEVENT\r\n";
    assert!(s.helpers.lay("/swim.ics", calendar(&daily).as_bytes()));
    look(&mut s, "swim.ics");
    agree(&mut s);
    play(&mut s, "open calendar; tap 30 303; type Own; wait 1500");
    play(&mut s, "open contacts; tap 30 303; type Zoe; wait 1500; open tasks; tap 30 303; type Water; wait 1500");
    note(&mut s, "Shared words", false);
    note(&mut s, "Secret words", true);
    let before = all(&s);
    assert_eq!(before[3], (1, 1));

    let h = export(&mut s, "calendar");
    assert_eq!(h.path.as_str(), "HandOS/Export/Calendar 2026-12-24.ics");
    assert!(s.stage.says("It is on the card"));
    // Nothing that is there already is replaced.
    assert_eq!(export(&mut s, "calendar").path.as_str(), "HandOS/Export/Calendar 2026-12-24 2.ics");
    assert_eq!(export(&mut s, "contacts").path.as_str(), "HandOS/Export/Contacts 2026-12-24.vcf");
    assert_eq!(export(&mut s, "tasks").count, 1);
    let h = export(&mut s, "notes");
    assert_eq!((h.path.as_str(), h.count), ("HandOS/Export/Notes 2026-12-24", 1));
    assert_eq!(s.helpers.names("/HandOS/Export/Notes 2026-12-24"), ["Shared words.md"]);
    assert_eq!(text(&mut s, "/HandOS/Export/Notes 2026-12-24/Shared words.md"), "Shared words");

    let files = ["Calendar 2026-12-24.ics", "Contacts 2026-12-24.vcf", "Tasks 2026-12-24.ics"];
    let inside: Vec<_> = files.iter().map(|f| text(&mut s, &format!("{OUT}/{f}"))).collect();
    assert!(inside[0].contains("SUMMARY:Own") && inside[0].contains("RECURRENCE-ID"), "{}", inside[0]);
    let mut other = boot(&Disk::new(), Card::empty());
    for d in [&mut s, &mut other] {
        for (name, text) in ["c.ics", "p.vcf", "t.ics"].iter().zip(&inside) {
            assert!(d.helpers.lay(&format!("/{name}"), text.as_bytes()));
        }
    }
    for name in ["c.ics", "p.vcf", "t.ics"] {
        let x = look(&mut s, name);
        assert_eq!((x.new, x.newer, x.kept), (0, 0, 0), "{name} {x:?}");
        let x = look(&mut other, name);
        assert!(x.brings(), "{name} {x:?}");
        agree(&mut other);
        assert!(!look(&mut other, name).brings(), "{name}");
    }
    assert_eq!(all(&s), before);
    assert_eq!(all(&other)[..3], before[..3]);
    for day in TODAY..TODAY + 4 {
        assert_eq!(events(&s, day), events(&other, day), "{day}");
    }
    assert!(events(&s, TODAY + 1).contains(&"Swim late".to_string()));
}

/// As in a firmware that has no room for it.
#[test]
fn without_it_nothing_of_it_is_shown() {
    let mut s = boot(&Disk::new(), Card::empty());
    s.stage.sys.rest.lacks = &[Id::TakeIn];
    assert!(s.helpers.lay("/me.vcf", PEOPLE.as_bytes()));
    for app in ["calendar", "contacts", "tasks", "notes", "vault"] {
        play(&mut s, &format!("open {app}; wait 300; key menu; wait 300"));
        assert!(s.stage.says("Settings") || s.stage.says("New"), "{app}: no menu");
        assert!(!s.stage.says("Export…"), "{app}");
        play(&mut s, "key back");
    }
    open(&mut s, "me.vcf");
    assert_ne!(s.stage.shell.screen(), Id::TakeIn);
}

struct Now;

impl Env for Now {
    fn now(&mut self) -> u32 {
        START as u32
    }
    fn random(&mut self, out: &mut [u8]) {
        out.fill(3);
    }
}

/// A newer HandOS has written it. The others go out all the same, and the page
/// says so.
#[test]
fn what_nobody_can_read_is_left_out_and_counted() {
    let mut s = boot(&Disk::new(), Card::empty());
    note(&mut s, "Plain words", false);
    let class = Class::new(Kind::NOTE);
    finish(s.stage.sys.organiser.store().add(class, b"\x09what is this", &mut Now)).unwrap();
    let h = export(&mut s, "notes");
    assert_eq!((h.count, h.left), (1, 1));
    assert!(s.stage.says("1 cannot be read and is not in it."));
    assert_eq!(s.helpers.names("/HandOS/Export/Notes 2026-12-24"), ["Plain words.md"]);
}

/// Tasks as a table, chosen in the bar by a finger.
#[test]
fn tasks_go_into_a_table_as_well() {
    let mut s = boot(&Disk::new(), Card::empty());
    play(&mut s, "open tasks; tap 30 303; type Bread; wait 1500");
    play(&mut s, "open handout 2; wait 200; tap 215 303; wait 300; key down; key enter; wait 300");
    assert!(s.stage.says("for a spreadsheet."));
    play(&mut s, "tap 50 303; wait 100");
    assert!(matches!(settle(&mut s), ExchangeState::Written(h) if h.path.ends_with("Tasks 2026-12-24.csv")));
    assert!(text(&mut s, "/HandOS/Export/Tasks 2026-12-24.csv").contains("Bread"));
}

/// As many as somebody has after years, so that it takes more than one step.
fn many(n: u32) -> String {
    let note = "DESCRIPTION:".to_string() + &"Bring the long rope. ".repeat(20) + "\r\n";
    calendar(&(0..n).map(|i| event(&format!("m{i}"), 1 + i % 28, &format!("Thing {i}"), &note)).collect::<String>())
}

/// The owner goes back in the middle, or the power goes: what came stays, and
/// the next time brings the rest and nothing twice.
#[test]
fn an_import_that_was_stopped_goes_on_the_next_time() {
    let disk = Disk::new();
    let mut s = boot(&disk, Card::empty());
    assert!(s.helpers.lay("/all.ics", many(600).as_bytes()));
    assert_eq!(look(&mut s, "all.ics").new, 600);
    play(&mut s, "key enter");
    while !matches!(state(&s), ExchangeState::Storing(n) if n > 300) {
        s.wait(20);
        assert!(matches!(state(&s), ExchangeState::Storing(_)), "{:?}", state(&s));
    }
    play(&mut s, "key back; wait 500");
    let there = all(&s)[0].0;
    assert!((1..600).contains(&there), "{there}");
    let x = look(&mut s, "all.ics");
    assert_eq!((u32::from(x.new), x.same), (600 - u32::from(there), there));
    // Now the power.
    play(&mut s, "key enter");
    disk.store.cut_after(Some(40));
    s.wait(3000);
    let card = s.helpers.eject(&mut s.stage.sys).unwrap();
    drop(s);
    disk.store.cut_after(None);
    let mut s = Sim::at(start_unit_with(disk.clone(), Vec::new(), card, audio_model).unwrap(), START);
    s.started();
    play(&mut s, &format!("wait 1500; press space; type {PIN}; key enter; wait 500"));
    look(&mut s, "all.ics");
    agree(&mut s);
    assert_eq!(all(&s)[0].0, 600);
    assert!(!look(&mut s, "all.ics").brings());
}

/// Half a file never has the name of a whole one.
#[test]
fn an_export_that_was_stopped_leaves_nothing() {
    let mut s = boot(&Disk::new(), Card::empty());
    assert!(s.helpers.lay("/all.ics", many(600).as_bytes()));
    look(&mut s, "all.ics");
    agree(&mut s);
    let begin = |s: &mut Owned| {
        play(s, "open handout 0; wait 200; key enter");
        while !matches!(state(s), ExchangeState::Writing(n) if n > 100) {
            s.wait(20);
            assert!(matches!(state(s), ExchangeState::Writing(_)), "{:?}", state(s));
        }
    };
    begin(&mut s);
    // Somebody wants the card out. Not now.
    s.stage.sys.request(Request::EjectCard);
    s.wait(20);
    assert!(s.stage.sys.has(Part::Card));
    begin(&mut s);
    play(&mut s, "key back; wait 500");
    assert_eq!(s.helpers.names(OUT), [""; 0]);
    assert_eq!(s.helpers.names("/.handos/export"), [""; 0]);
    // The card is torn out.
    begin(&mut s);
    s.helpers.insert(&mut s.stage.sys, None).unwrap();
    s.wait(300);
    assert!(matches!(state(&s), ExchangeState::Failed(_)));
    assert!(s.stage.says("There is no card, or it is another one now."));
}

/// The memory is wanted for comparing the code, and what is private closes.
#[test]
fn locking_ends_it() {
    let mut s = boot(&Disk::new(), Card::empty());
    assert!(s.helpers.lay("/all.ics", many(600).as_bytes()));
    look(&mut s, "all.ics");
    play(&mut s, "key enter");
    s.wait(20);
    assert!(s.stage.sys.exchange_wants());
    s.stage.sys.close(Lock::Device);
    s.wait(300);
    assert!(!s.stage.sys.exchange_wants());
    assert_eq!(state(&s), ExchangeState::Rest);
}

/// A note that is marked as private only comes in while those are open.
#[test]
fn private_notes_stay_out_while_they_are_locked() {
    let mut s = boot(&Disk::new(), Card::empty());
    assert!(s.helpers.lay("/diary.md", b"---\nprivate: true\n---\nDear diary\n"));
    s.stage.sys.close(Lock::Notes);
    play(&mut s, "open files; wait 500");
    let i = (0..).map_while(|i| s.stage.sys.file(i)).position(|f| &*f.name == "diary.md").unwrap();
    assert!(s.stage.sys.look_into(i, true));
    assert!(matches!(settle(&mut s), ExchangeState::Found(x) if (x.new, x.locked) == (0, 1)), "{:?}", state(&s));
}

/// Also events, contacts and tasks can be private: none goes into a file, and a
/// newer one from a file does not make it open.
#[test]
fn private_entries_of_every_kind_stay_private() {
    let mut s = boot(&Disk::new(), Card::empty());
    let person = |more: &str| {
        format!("BEGIN:VCARD\r\nVERSION:3.0\r\nUID:p\r\n{more}N:Hidden;Hal;;;\r\nFN:Hal Hidden\r\nEND:VCARD\r\n")
    };
    let task = "BEGIN:VTODO\r\nUID:t\r\nSUMMARY:Hidden chore\r\nEND:VTODO\r\n";
    let first = event("e", 24, "Hidden dinner", "DTSTAMP:20261201T000000Z\r\nLAST-MODIFIED:20261201T000000Z\r\n");
    assert!(s.helpers.lay("/a.ics", calendar(&(first + task)).as_bytes()));
    assert!(s.helpers.lay("/a.vcf", person("").as_bytes()));
    for name in ["a.ics", "a.vcf"] {
        look(&mut s, name);
        agree(&mut s);
    }
    let day = (0..60_000).find(|d| !events(&s, *d).is_empty()).unwrap();
    let sys = &mut s.stage.sys;
    let ids = [
        (Record::Event, sys.event(day, 0).unwrap().id),
        (Record::Contact, sys.contact_row(0).unwrap().id),
        (Record::Task, sys.task_row(0).unwrap().id),
    ];
    for (kind, id) in ids {
        assert!(sys.set_private(kind, id, true), "{kind:?}");
    }
    s.wait(1500);
    for (kind, _) in ids {
        assert_eq!(s.stage.sys.to_hand_out(kind), (0, 1), "{kind:?}");
    }
    let newer = event("e", 24, "Later dinner", "DTSTAMP:20271201T000000Z\r\nLAST-MODIFIED:20271201T000000Z\r\n");
    assert!(s.helpers.lay("/b.ics", calendar(&newer).as_bytes()));
    look(&mut s, "b.ics");
    play(&mut s, "key enter; wait 1500");
    for (kind, id) in ids {
        assert_eq!(s.stage.sys.is_private(kind, id), Some(true), "{kind:?}");
        assert_eq!(s.stage.sys.to_hand_out(kind), (0, 1), "{kind:?}");
    }
}

/// Whatever is in the file, and where it ends.
#[test]
fn damaged_files_do_no_harm() {
    let mut s = boot(&Disk::new(), Card::empty());
    let mut random = 7u32;
    let mut next = || {
        random = random.wrapping_mul(0x5d58_8b65).wrapping_add(1);
        (random >> 16) as usize
    };
    let whole = [many(4), PEOPLE.to_string(), "title,done\nA,yes\nB,\n".to_string()];
    for round in 0..60 {
        let (name, mut b) = match round % 3 {
            0 => ("a.ics", whole[0].clone().into_bytes()),
            1 => ("a.vcf", whole[1].clone().into_bytes()),
            _ => ("a.csv", whole[2].clone().into_bytes()),
        };
        for _ in 0..1 + next() % 12 {
            let at = next() % b.len();
            b[at] = next() as u8;
        }
        b.truncate(1 + next() % b.len());
        assert!(s.helpers.lay(&format!("/{name}"), &b));
        open(&mut s, name);
        if let ExchangeState::Found(x) = settle(&mut s)
            && x.brings()
        {
            agree(&mut s);
            let x = look(&mut s, name);
            assert!(!x.brings(), "{round} {x:?} {:?}", String::from_utf8_lossy(&b));
        }
    }
    for (name, b) in [("no.ics", &b"\0\x01\x02 no calendar"[..]), ("empty.vcf", b"")] {
        assert!(s.helpers.lay(&format!("/{name}"), b));
        open(&mut s, name);
        assert!(matches!(settle(&mut s), ExchangeState::Failed(_)), "{name}");
        assert!(s.stage.says("There is nothing in this file that HandOS knows."));
    }
}

fn secrets(s: &Owned) -> Vec<(String, String)> {
    let all = (0..3).flat_map(|tab| (0..s.stage.sys.secrets(tab)).map(move |i| (tab, i)));
    let mut all: Vec<_> = all.map(|(tab, i)| s.stage.sys.secret(tab, i).unwrap()).collect();
    all.sort_by_key(|x| x.title.to_string());
    let password = |id| {
        let mut p = String::new();
        s.stage.sys.reveal(id, Piece::Password, &mut p);
        p
    };
    all.iter().map(|x| (x.title.to_string(), password(x.id))).collect()
}

fn add_secret(s: &mut Owned, title: &str, password: &str) {
    play(
        s,
        &format!(
            "open vault 1; tap 95 303; type {title}; key down; type sam; key down; type {password}; key enter; wait 500"
        ),
    );
    assert!(secrets(s).iter().any(|x| x.0 == title && x.1 == password), "{:?}", secrets(s));
}

const WORDS: &str = "lamp orbit fern";

/// From the vault's menu, with a password that is typed. What is in the file.
fn seal(s: &mut Owned) -> Vec<u8> {
    play(s, &format!("open vault; wait 300; press sym x; wait 300; type {WORDS}; key enter; wait 1000"));
    let ExchangeState::Written(h) = settle(s) else { panic!("{:?}", state(s)) };
    assert_eq!(h.path.as_str(), "HandOS/Export/Vault 2026-12-24.hve");
    s.helpers.contents(&format!("/{}", h.path)).unwrap()
}

/// Opens the vault's file and types this password.
fn unseal(s: &mut Owned, name: &str, password: &str) -> ExchangeState {
    open(s, name);
    assert!(matches!(settle(s), ExchangeState::Sealed(..)), "{:?}", state(s));
    play(s, &format!("type {password}; key enter; wait 1000"));
    settle(s)
}

#[test]
fn the_vault_goes_to_another_device_under_its_own_password() {
    let mut s = boot(&Disk::new(), Card::empty());
    add_secret(&mut s, "Forge", "x-7");
    add_secret(&mut s, "Attic", "y-8");
    play(&mut s, "open vault 2; tap 30 303; type laptop; key enter; wait 1000");
    let key = (0..s.stage.sys.secrets(2)).map(|i| s.stage.sys.secret(2, i).unwrap().id).next();
    let public = |s: &Owned, id| {
        let mut p = String::new();
        s.stage.sys.reveal(id, Piece::PublicKey, &mut p);
        p
    };
    let all = secrets(&s);
    let file = seal(&mut s);
    // Nothing of it can be read there.
    for word in ["Forge", "Attic", "x-7", "y-8", "sam", "lamp"] {
        assert!(!file.windows(word.len()).any(|w| w == word.as_bytes()), "{word}");
    }

    let mut other = boot(&Disk::new(), Card::empty());
    add_secret(&mut other, "Forge", "x-7");
    add_secret(&mut other, "Attic", "another");
    assert!(other.helpers.lay("/v.hve", &file));
    // A wrong one is no end: the next may be right.
    assert!(matches!(unseal(&mut other, "v.hve", "lamp orbit ferm"), ExchangeState::Sealed(_, true)));
    assert!(other.stage.says("This is not its password, or the file is damaged."));
    play(&mut other, &format!("type {WORDS}; tap 30 303; wait 1000"));
    let ExchangeState::Found(x) = settle(&mut other) else { panic!("{:?}", state(&other)) };
    assert_eq!((usize::from(x.sealed), usize::from(x.new), x.same), (all.len(), all.len() - 1, 1));
    assert_eq!(secrets(&other).len(), 2, "nothing is stored before the yes");
    agree(&mut other);
    // What was there stays beside it.
    let now = secrets(&other);
    assert_eq!(now.len(), all.len() + 1);
    assert!(all.iter().all(|x| now.contains(x)) && now.contains(&("Attic".into(), "another".into())), "{now:?}");
    if let Some(id) = key {
        let there = other.stage.sys.secret(2, 0).unwrap().id;
        assert_eq!(public(&s, id), public(&other, there));
    }
    // And once more nothing.
    assert!(matches!(unseal(&mut other, "v.hve", WORDS), ExchangeState::Found(x) if !x.brings()));
}

/// Whatever is wrong with it, nothing of it is stored.
#[test]
fn a_damaged_vault_brings_nothing() {
    let mut s = boot(&Disk::new(), Card::empty());
    add_secret(&mut s, "Forge", "x-7");
    add_secret(&mut s, "Attic", "y-8");
    let file = seal(&mut s);
    let mut other = boot(&Disk::new(), Card::empty());
    let end = file.len();
    let damaged = |at: usize| {
        let mut f = file.clone();
        f[at] ^= 4;
        f
    };
    let cases = [
        damaged(end - 60),
        damaged(end - 1),
        file[..end - 1].to_vec(),
        file[..end - 53].to_vec(),
        [&file[..], b"more"].concat(),
    ];
    for (i, f) in cases.iter().enumerate() {
        assert!(other.helpers.lay("/v.hve", f));
        let done = unseal(&mut other, "v.hve", WORDS);
        assert!(matches!(done, ExchangeState::Failed(w) if w.starts_with("This file is damaged")), "{i} {done:?}");
        assert!(secrets(&other).is_empty(), "{i}");
    }
    for f in [&file[..30], b"no vault at all, but long enough for one to be there"] {
        assert!(other.helpers.lay("/v.hve", f));
        open(&mut other, "v.hve");
        assert!(matches!(settle(&mut other), ExchangeState::Failed(_)));
    }
    // It asks for more memory than there is.
    let mut f = file.clone();
    f[12..16].copy_from_slice(&65_536u32.to_le_bytes());
    assert!(other.helpers.lay("/v.hve", &f));
    open(&mut other, "v.hve");
    assert!(matches!(settle(&mut other), ExchangeState::Failed(w) if w.contains("more memory")));
}

/// The key of the file goes with those of the vault.
#[test]
fn a_locked_vault_neither_goes_nor_comes() {
    let mut s = boot(&Disk::new(), Card::empty());
    add_secret(&mut s, "Forge", "x-7");
    let file = seal(&mut s);
    assert!(s.helpers.lay("/v.hve", &file));
    assert!(matches!(unseal(&mut s, "v.hve", WORDS), ExchangeState::Found(_)));
    s.stage.sys.close(Lock::Vault);
    s.stage.sys.take_in();
    s.wait(500);
    assert_eq!(state(&s), ExchangeState::Rest);
    open(&mut s, "v.hve");
    assert_eq!(s.stage.shell.screen(), Id::Pin);
    play(&mut s, "key back; open vaultout; wait 300");
    assert!(s.stage.says("The vault is locked"));
}

/// It says so before anything is stored.
#[test]
fn what_does_not_fit_is_refused_as_a_whole() {
    let mut s = boot(&Disk::new(), Card::empty());
    let note = "DESCRIPTION:".to_string() + &"x".repeat(7000) + "\r\n";
    let file: String = (0..900).map(|i| event(&format!("b{i}"), 1 + i % 28, "Big", &note)).collect();
    assert!(s.helpers.lay("/big.ics", calendar(&file).as_bytes()));
    open(&mut s, "big.ics");
    let why = settle(&mut s);
    assert!(matches!(why, ExchangeState::Failed(w) if w.starts_with("There is not enough room inside")), "{why:?}");
    assert_eq!(all(&s)[0].0, 0);
}
