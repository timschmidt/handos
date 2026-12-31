//! What was deleted, and what was typed but not finished: nothing of it is
//! lost by going somewhere else, by an alarm or by the lock.

use hand_apps::Id;
use hand_apps::services::*;
use hand_pim::record::Kind;
use hand_pim::store::{Class, Env};
use hand_sim::card::Card;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::script;
use hand_system::finish;
use hand_ui::{Key, Str, Switch};

fn boot() -> Sim<Real> {
    let mut s = Sim::new(start(Disk::new(), Vec::new()).unwrap());
    s.started();
    s
}

fn play(s: &mut Sim<Real>, script: &str) {
    script::run(s, script, 1).unwrap();
}

fn undo(s: &mut Sim<Real>) {
    s.stage.keys(&[Key::Command('Z')]);
    s.wait(300);
}

/// By the letter, and yes to the question.
fn delete(s: &mut Sim<Real>, id: Id, arg: u32) {
    s.stage.open(id, arg);
    s.stage.keys(&[Key::Command('T')]);
    play(s, "key right; key enter; wait 100");
}

/// How many tasks, notes, contacts and hosts there are.
fn there(s: &Sim<Real>) -> [usize; 4] {
    let sys = &s.stage.sys;
    let hosts = (0..).take_while(|i| sys.host_form(*i).is_some()).count();
    [sys.tasks(), sys.notes(), sys.contacts(), hosts]
}

/// Makes one of each; their ids.
fn fill(s: &mut Sim<Real>) -> [u32; 3] {
    play(s, "open tasks; tap 30 303; type Oil the hinge");
    play(s, "open notes; tap 30 303; type Hut rules");
    play(s, "open contacts; tap 30 303; type Ida");
    let form = HostForm { name: "shed".into(), address: "10.0.0.7".into(), port: 22, ..HostForm::default() };
    assert!(s.stage.sys.set_host(0, &form));
    s.stage.open(Id::Launcher, 0);
    let sys = &s.stage.sys;
    [sys.task_row(0).unwrap().id, sys.note(0).unwrap().id, sys.contact_row(0).unwrap().id]
}

#[test]
fn undo_works_wherever_the_owner_is() {
    let mut s = boot();
    let [task, note, contact] = fill(&mut s);
    let all = there(&s);
    let ways = [(Id::TaskEdit, task, 0), (Id::NoteEdit, note, 1), (Id::ContactEdit, contact, 2), (Id::HostEdit, 1, 3)];
    for (id, arg, which) in ways {
        // The page has no list below it, as when Find opened it; and then the
        // owner goes home.
        for home in [false, true] {
            s.stage.open(Id::Launcher, 0);
            s.stage.open(id, arg);
            s.stage.keys(&[Key::Command('T')]);
            assert_eq!(there(&s), all, "{id:?} asks first");
            play(&mut s, "key right; key enter; wait 100");
            let mut fewer = all;
            fewer[which] -= 1;
            assert_eq!(there(&s), fewer, "{id:?}");
            if home {
                play(&mut s, "key home; wait 100");
                assert_eq!(s.stage.shell.screen(), Id::Launcher);
            }
            undo(&mut s);
            assert_eq!(there(&s), all, "{id:?} {home}");
        }
    }
    // By touch, from another app.
    delete(&mut s, Id::TaskEdit, task);
    play(&mut s, "open calculator; wait 100; tap 210 268; wait 100");
    assert_eq!(there(&s), all);
}

#[test]
fn undo_is_for_the_last_one_and_not_after_a_lock() {
    let mut s = boot();
    let [task, note, _] = fill(&mut s);
    let all = there(&s);
    delete(&mut s, Id::TaskEdit, task);
    delete(&mut s, Id::NoteEdit, note);
    undo(&mut s);
    undo(&mut s);
    assert_eq!(there(&s), [all[0] - 1, all[1], all[2], all[3]]);
    assert_eq!(s.stage.sys.thrown(), 1);

    s.stage.sys.set_code("", LockStyle::Pin, "2468", false);
    s.wait(300);
    delete(&mut s, Id::NoteEdit, note);
    s.stage.switch(Switch::Side);
    s.stage.settle();
    undo(&mut s);
    play(&mut s, "press space; type 2468; key enter; wait 300");
    undo(&mut s);
    assert_eq!((s.stage.sys.notes(), s.stage.sys.thrown()), (all[1] - 1, 2));
}

#[test]
fn records_and_files_lie_in_one_trash() {
    let mut all = start(Disk::new(), Vec::new()).unwrap();
    all.1.insert(&mut all.0, Some(Card::sample())).unwrap();
    let mut s = Sim::new(all);
    s.started();
    let [task, note, contact] = fill(&mut s);
    play(&mut s, "open files; wait 500");
    let files = s.stage.sys.files();
    s.stage.sys.trash(Record::Contact, contact);
    s.forward(2);
    let name = s.stage.sys.file(0).unwrap().name;
    assert!(s.stage.sys.file(0).unwrap().folder);
    s.stage.keys(&[Key::Command('T')]);
    s.wait(500);
    s.forward(2);
    s.stage.sys.trash_note(note);
    s.forward(2);
    let last = s.stage.sys.files() - 1;
    let id = s.stage.sys.trash_file(last).unwrap();
    s.wait(500);
    s.forward(2);
    s.stage.sys.trash(Record::Task, task);
    let list = |s: &Sim<Real>| (0..s.stage.sys.thrown()).map(|i| s.stage.sys.thrown_at(i).unwrap()).collect::<Vec<_>>();
    let kinds: Vec<_> = list(&s).iter().map(|t| t.what).collect();
    assert_eq!([kinds[0], kinds[2], kinds[3], kinds[4]], [Waste::Task, Waste::Note, Waste::Folder, Waste::Contact]);
    assert!(kinds[1].is_on_card() && kinds.len() == 5);
    assert_eq!((list(&s)[1].id, list(&s)[3].title.as_str()), (id, name.as_str()));
    s.wait(2000);
    assert!(s.stage.sys.trash_on_card() > 0);
    // Restored from the page, by its button.
    play(&mut s, "open trash; key down; key down; key down; tap 30 303; wait 500");
    assert_eq!((s.stage.sys.thrown(), s.stage.sys.files()), (4, files - 1));
    // And all of the rest goes.
    play(&mut s, "tap 205 303; key right; key enter; wait 3000");
    assert_eq!((s.stage.sys.thrown(), s.stage.sys.trash_on_card()), (0, 0));
    assert_eq!(s.stage.sys.files(), files - 1);
}

fn part(s: &Sim<Real>, id: u32, what: Piece) -> String {
    let mut t: Str<256> = Str::new();
    s.stage.sys.reveal(id, what, &mut t);
    t.as_str().into()
}

fn vault() -> Sim<Real> {
    let mut s = boot();
    s.stage.sys.set_code("", LockStyle::Pin, "2468", false);
    s.wait(300);
    for i in 0..3 {
        s.stage.sys.set_wake(i, &Wake::default());
    }
    s
}

/// An alarm rings over what is open, and is ended.
fn alarm(s: &mut Sim<Real>) {
    let minute = s.stage.sys.now().moment().minute + 1;
    s.stage.sys.set_wake(0, &Wake { minute, days: 127, on: true, ..Wake::default() });
    while s.stage.shell.screen() != Id::Alarm {
        s.wait(500);
    }
    s.wait(1000);
    s.stage.keys(&[Key::Char('s')]);
    s.stage.sys.set_wake(0, &Wake::default());
    s.wait(200);
}

fn lock(s: &mut Sim<Real>) {
    s.stage.switch(Switch::Side);
    s.stage.settle();
    assert_eq!(s.stage.sys.secrets(1), 0);
    play(s, "press space; type 2468; key enter; wait 300");
}

#[test]
fn the_form_of_the_vault_goes_on_after_an_alarm_and_the_lock() {
    let mut s = vault();
    play(&mut s, "open vault 1; tap 95 303; type Bank; key down; type ida");
    assert_eq!(s.stage.shell.screen(), Id::SecretEdit);
    alarm(&mut s);
    assert_eq!(s.stage.shell.screen(), Id::SecretEdit);
    play(&mut s, "key down; key down; type numbat-7");
    lock(&mut s);
    // The device is open and the vault as well, by the same PIN; or it asks.
    if !s.stage.sys.is_open(Lock::Vault) {
        assert_eq!(s.stage.sys.secrets(1), 0);
        play(&mut s, "key enter; type 2468; key enter; wait 300");
    }
    assert_eq!(s.stage.shell.screen(), Id::SecretEdit);
    play(&mut s, "wait 100; key down; key down; key down; type b.example; key enter; wait 100");
    assert_eq!((s.stage.shell.screen(), s.stage.sys.secrets(1)), (Id::Vault, 1), "one entry");
    let e = s.stage.sys.secret(1, 0).unwrap();
    assert_eq!((&*e.title, &*e.sub), ("Bank", "ida"));
    assert_eq!([part(&s, e.id, Piece::Password), part(&s, e.id, Piece::Address)], ["numbat-7", "b.example"]);

    // Cancel after an alarm: the old entry is as it was.
    s.stage.open(Id::SecretEdit, e.id);
    play(&mut s, "type s; key down; key down; type 8");
    alarm(&mut s);
    play(&mut s, "type z; tap 205 303; wait 100");
    assert_eq!(s.stage.sys.secret(1, 0).unwrap().title, "Bank");
    assert_eq!(part(&s, e.id, Piece::Password), "numbat-7");
    // And a new one is gone, also if it has no title yet.
    s.stage.open(Id::Vault, 1);
    play(&mut s, "tap 95 303; key down; type sam");
    alarm(&mut s);
    assert_eq!(s.stage.sys.secrets(1), 2);
    let title = s.stage.sys.secret_draft(Piece::Title).unwrap().text().to_string();
    assert_eq!(title, "");
    play(&mut s, "tap 205 303; wait 100");
    assert_eq!(s.stage.sys.secrets(1), 1);

    // The name of a key that is not made yet.
    play(&mut s, "open vault 2; tap 95 303; type shed");
    alarm(&mut s);
    lock(&mut s);
    if !s.stage.sys.is_open(Lock::Vault) {
        play(&mut s, "key enter; type 2468; key enter; wait 300");
    }
    play(&mut s, "wait 100; key enter; wait 200");
    let e = s.stage.sys.secret(2, 0).unwrap();
    assert_eq!((s.stage.sys.secrets(2), &*e.title, &*e.sub), (1, "shed", "ED25519"));
    assert_eq!(s.stage.shell.screen(), Id::Secret);
}

/// Through the form, as its owner does it: there is a key behind the name, each
/// time another one, and its public half is on the page and in Copy.
#[test]
fn the_form_for_a_key_makes_one() {
    let mut s = vault();
    // Without a name it stays, and makes nothing.
    play(&mut s, "open vault 2; tap 95 303; key enter; wait 100");
    assert_eq!((s.stage.shell.screen(), s.stage.sys.secrets(2)), (Id::SecretEdit, 0));
    play(&mut s, "type shed; key enter; wait 200");
    assert_eq!((s.stage.shell.screen(), s.stage.sys.secrets(2)), (Id::Secret, 1));
    let first = s.stage.sys.secret(2, 0).unwrap();
    let line = part(&s, first.id, Piece::PublicKey);
    assert!(line.starts_with("ssh-ed25519 AAAA") && line.ends_with(" shed"), "{line}");
    // There is something to copy, and that is the line.
    play(&mut s, "key enter; open vault 1; tap 95 303");
    s.stage.keys(&[Key::Command('V')]);
    assert_eq!(s.stage.sys.secret_draft(Piece::Title).unwrap().text(), line);
    play(&mut s, "tap 205 303; wait 100");
    play(&mut s, "open vault 2; tap 95 303; type barn; key enter; wait 200");
    assert_eq!(s.stage.sys.secrets(2), 2);
    let second = (0..2).map(|i| s.stage.sys.secret(2, i).unwrap()).find(|e| e.id != first.id).unwrap();
    assert_ne!(line.split(' ').nth(1), part(&s, second.id, Piece::PublicKey).split(' ').nth(1));
    // A new name leaves the key as it is, and Cancel makes none.
    s.stage.open(Id::SecretEdit, first.id);
    play(&mut s, "type er; key enter; wait 200");
    assert_eq!(s.stage.sys.secret_by_id(first.id).unwrap().title, "sheder");
    assert_eq!(part(&s, first.id, Piece::PublicKey), line);
    play(&mut s, "open vault 2; tap 95 303; type attic; tap 205 303; wait 200");
    assert_eq!(s.stage.sys.secrets(2), 2);
}

#[test]
fn a_code_that_is_none_is_kept_and_put_right() {
    let mut s = vault();
    play(&mut s, "open vault 0; tap 95 303; type Forge; key down; key down; type JBSW1");
    // Done says what is wrong, and stays.
    play(&mut s, "key enter; wait 100");
    assert_eq!((s.stage.shell.screen(), s.stage.sys.secrets(0)), (Id::SecretEdit, 0));
    play(&mut s, "key home; wait 100");
    assert_eq!(s.stage.sys.secrets(0), 1);
    let e = s.stage.sys.secret(0, 0).unwrap();
    assert!(s.stage.sys.code(e.id).is_none());
    assert_eq!((&*e.title, &*part(&s, e.id, Piece::Otp)), ("Forge", "JBSW1"));
    // The page is there and leads back to the form, where it can be mended.
    s.stage.open(Id::Secret, e.id);
    s.stage.open(Id::SecretEdit, e.id);
    play(&mut s, "wait 100; key down; key down");
    s.stage.keys(&[Key::Backspace]);
    play(&mut s, "type Y3DPEHPK3PXP; key enter; wait 100");
    assert_eq!(part(&s, e.id, Piece::Otp), "");
    assert!(s.stage.sys.code(e.id).is_some_and(|c| c.digits.len() == 7));
    // A bad one does not push out one that works.
    s.stage.open(Id::SecretEdit, e.id);
    play(&mut s, "wait 100; key down; key down; type 0; key home; wait 100");
    assert_eq!(part(&s, e.id, Piece::Otp), "0");
    assert!(s.stage.sys.code(e.id).is_some());
}

/// Nothing stays of what was opened with New and left as it was: not by Back,
/// not by Home, not from below another page. What has a day only stays.
#[test]
fn an_empty_record_leaves_no_trace() {
    let mut s = boot();
    let all = there(&s);
    let used = |s: &Sim<Real>| s.stage.sys.thrown();
    for app in ["tasks", "notes", "contacts"] {
        for way in ["key back", "key home", "type a; key back; wait 900; key back"] {
            play(&mut s, &format!("open {app}; tap 30 303; wait 100; {way}; wait 100"));
            assert_eq!((there(&s), used(&s)), (all, 0), "{app}: {way}");
        }
    }
    let day = s.stage.sys.now().moment().day;
    play(&mut s, "open calendar; tap 30 303; key back; wait 100");
    assert_eq!(s.stage.sys.event(day, 0), None);

    // The pages below go too, but nothing goes while the way back leads there.
    play(&mut s, "open tasks; tap 30 303");
    let id = s.stage.sys.task_row(0).unwrap().id;
    s.stage.shell.go(&mut s.stage.sys, Id::PickDay, 0, s.stage.now);
    assert!(s.stage.sys.task(id).is_some());
    s.stage.shell.go(&mut s.stage.sys, Id::Notes, 0, s.stage.now);
    s.stage.switch(Switch::Side);
    s.wait(3000);
    assert!(s.stage.sys.task(id).is_some());
    s.stage.keys(&[Key::Char(' '), Key::Home]);
    assert!(s.stage.sys.task(id).is_none());

    play(&mut s, "open tasks; tap 30 303");
    let id = s.stage.sys.task_row(0).unwrap().id;
    let t = Task { due: Some(day), ..s.stage.sys.task(id).unwrap() };
    s.stage.sys.set_task(id, &t);
    s.stage.home();
    assert_eq!(s.stage.sys.task(id), Some(t));
}

/// A task that repeats is not done but moves on, which must be seen, and Undo
/// takes back the day too.
#[test]
fn a_ticked_task_that_repeats_comes_back_to_its_day() {
    let mut s = boot();
    let [id, ..] = fill(&mut s);
    let day = s.stage.sys.now().moment().day;
    let was = Task { due: Some(day), repeat: Repeat::Weekly, remind: Some(540), ..s.stage.sys.task(id).unwrap() };
    s.stage.sys.set_task(id, &was);
    s.stage.open(Id::Tasks, 0);
    s.stage.keys(&[Key::Char(' ')]);
    s.wait(200);
    let now = s.stage.sys.task(id).unwrap();
    assert_eq!((now.done, now.due), (false, Some(day + 7)));
    undo(&mut s);
    assert_eq!(s.stage.sys.task(id), Some(was));
}

/// A tap on the reminder used to remove it.
#[test]
fn a_reminder_is_changed_or_removed_by_choice() {
    let mut s = boot();
    let [id, ..] = fill(&mut s);
    let day = s.stage.sys.now().moment().day;
    let was = Task { due: Some(day), remind: Some(540), ..s.stage.sys.task(id).unwrap() };
    s.stage.sys.set_task(id, &was);
    s.stage.open(Id::TaskEdit, id);
    s.stage.tap(90, 162);
    s.stage.keys(&[Key::Backspace]);
    assert_eq!(s.stage.sys.task(id), Some(was));
    s.stage.tap(90, 162);
    s.stage.keys(&[Key::Down, Key::Enter]);
    assert_eq!((s.stage.shell.sheet(), s.stage.sys.task(id)), (Some(Id::PickTime), Some(was)));
    s.stage.tap(118, 186);
    s.stage.tap(90, 162);
    s.stage.keys(&[Key::Enter]);
    assert_eq!(s.stage.sys.task(id).unwrap().remind, None);
}

/// Nobody knows the time.
struct Now;
impl Env for Now {
    fn now(&mut self) -> u32 {
        0
    }
    fn random(&mut self, out: &mut [u8]) {
        out.fill(4);
    }
}

/// What a computer replaced lies sealed in the trash, though it was public. To
/// restore it while the private notes are locked asks for the PIN first.
#[test]
fn an_old_version_comes_back_after_the_pin() {
    let mut s = boot();
    let [_, note, _] = fill(&mut s);
    s.stage.sys.set_code("", LockStyle::Pin, "2468", false);
    s.wait(3000);
    {
        let mut store = s.stage.sys.organiser.store();
        let mut buf = [0; 4096];
        let old = finish(store.read(note, &mut buf)).unwrap().1.to_vec();
        let new = [&old[..], b" and more"].concat();
        finish(store.replace(note, Class::new(Kind::NOTE), &new, true, 0, &mut Now)).unwrap();
    }
    s.stage.sys.close(Lock::Notes);
    s.wait(300);
    assert_eq!((s.stage.sys.notes(), s.stage.sys.thrown()), (1, 1));
    s.stage.open(Id::Trash, 0);
    s.stage.tap(30, 303);
    assert_eq!((s.stage.shell.screen(), s.stage.sys.thrown()), (Id::Pin, 1));
    s.stage.type_text("2468");
    s.stage.keys(&[Key::Enter]);
    s.wait(300);
    assert_eq!((s.stage.shell.screen(), s.stage.sys.notes(), s.stage.sys.thrown()), (Id::Trash, 2, 0));
    assert!((0..2).all(|i| !s.stage.sys.note(i).unwrap().private));
}

/// The way of an owner who clears up: the card, its editor, the bin. The card
/// used to stay, with nothing on it.
#[test]
fn a_contact_deleted_in_its_editor_leaves_no_empty_card() {
    let mut s = boot();
    let contact = fill(&mut s)[2];
    let all = s.stage.sys.contacts();
    s.stage.open(Id::Contacts, 0);
    s.stage.keys(&[Key::Enter]);
    assert_eq!((s.stage.shell.screen(), s.stage.sys.contact(contact).is_some()), (Id::ContactCard, true));
    // "Edit", and the bin beside "Done".
    s.stage.tap(25, 304);
    assert_eq!(s.stage.shell.screen(), Id::ContactEdit);
    s.stage.tap(77, 304);
    play(&mut s, "key right; key enter; wait 100");
    assert_eq!((s.stage.shell.screen(), s.stage.sys.contacts()), (Id::Contacts, all - 1));
    undo(&mut s);
    assert_eq!((s.stage.shell.screen(), s.stage.sys.contacts()), (Id::Contacts, all));
}
