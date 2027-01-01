//! The device and the real `handsync`: how a computer becomes a partner, and
//! that nothing happens without the owner.

mod usb;

use hand_apps::Id;
use hand_apps::services::{
    Agenda, Computers as _, Drawer, Field, LockStyle, Maps as _, Moment, Notes as _, Pairing, Pictures as _, Record,
    Records as _, Trash as _, Vault as _, Wants,
};
use hand_sim::card::Card;
use hand_sim::machine::{Disk, Real, Sim, start_with_sync};
use hand_testkit::Scratch;
use hand_ui::Key;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// The tool as it is now, built once for all tests here.
fn handsync() -> &'static Path {
    static TOOL: OnceLock<PathBuf> = OnceLock::new();
    TOOL.get_or_init(|| {
        let done = Command::new(env!("CARGO")).args(["build", "-q", "-j", "4", "-p", "handsync"]).status().unwrap();
        assert!(done.success());
        // …/debug/deps/sync-1234 and …/debug/handsync
        std::env::current_exe().unwrap().ancestors().nth(2).unwrap().join("handsync")
    })
}

/// A device on the desk, and beside it a computer with a folder.
struct Desk {
    s: Sim<Real>,
    dir: Scratch,
    port: String,
    /// Not always the one that belongs to this device.
    tool: PathBuf,
    /// So many milliseconds the disk needs for each flush. It is not the one of
    /// this PC, which may have much else to do.
    flush: u32,
}

/// The program while it runs, and the file with what it says.
struct Run(Child, PathBuf);

impl Run {
    fn end(mut self) -> (i32, String) {
        let exit = self.0.wait().unwrap();
        (exit.code().unwrap_or(-1), std::fs::read_to_string(self.1).unwrap())
    }
}

const YES: &[Key] = &[Key::Right, Key::Enter];

impl Desk {
    fn new(name: &str) -> Self {
        let mut s = Sim::new(start_with_sync(Disk::new(), Vec::new(), 0).unwrap());
        s.started();
        let port = s.helpers.dock.as_ref().unwrap().address().to_string();
        let dir = Scratch::new(name);
        std::fs::create_dir_all(dir.join("folder/Notes")).unwrap();
        Self { s, dir, port, tool: handsync().into(), flush: 0 }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.join("folder").join(name)
    }

    fn run(&self, args: &[&str], input: &str) -> Run {
        let mut c = Command::new(&self.tool);
        c.env("HANDSYNC_TEST_FLUSH_MS", self.flush.to_string());
        c.arg("--state").arg(self.dir.join("state")).args(args);
        let said = self.dir.join("said");
        // Another file each time: the last one may still be read.
        _ = std::fs::remove_file(&said);
        let file = std::fs::File::create(&said).unwrap();
        let mut c = c.stdin(Stdio::piped()).stdout(file.try_clone().unwrap()).stderr(file).spawn().unwrap();
        // It may end without reading.
        _ = c.stdin.take().unwrap().write_all(input.as_bytes());
        Run(c, said)
    }

    /// Lets both go on until `done`.
    fn until(&mut self, what: &str, mut done: impl FnMut(&mut Sim<Real>) -> bool) {
        // Long, because the PC may have much else to do.
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(600) {
            if done(&mut self.s) {
                return;
            }
            // The PC's time must not stand still either.
            std::thread::sleep(Duration::from_millis(1));
            self.s.wait(2);
        }
        let said = std::fs::read_to_string(self.dir.join("said"));
        panic!("{what}: {:?} {:?}, the tool: {said:?}", self.s.stage.shell.screen(), self.s.stage.shell.sheet());
    }

    fn until_over(&mut self, mut r: Run) -> (i32, String) {
        self.until("the end", |_| r.0.try_wait().unwrap().is_some());
        // The device needs a moment more than the computer.
        self.until("the device's end", |s| s.stage.sys.syncing().is_none() && s.stage.sys.asked().is_none());
        self.s.wait(100);
        r.end()
    }

    fn until_asked(&mut self) {
        self.until("a question", |s| s.stage.shell.sheet() == Some(Id::ComputerAsks));
        self.s.wait(1100);
    }

    fn answer(&mut self, keys: &[Key]) {
        self.until_asked();
        let number = self.s.stage.sys.asked().unwrap().number;
        self.s.stage.keys(keys);
        assert!(self.s.stage.sys.asked().is_none_or(|a| a.number != number), "no answer");
    }

    /// Yes to all, and to private entries if there are any.
    fn sync(&mut self, connect: &[Key]) -> String {
        let mut r = self.run(&[], "");
        self.answer(connect);
        self.until("a question or the end", |s| s.stage.sys.asked().is_some() || r.0.try_wait().unwrap().is_some());
        if self.s.stage.sys.asked().is_some() {
            self.answer(YES);
        }
        let (exit, text) = self.until_over(r);
        assert_eq!(exit, 0, "{text}");
        text
    }

    /// Nothing is to change, so there is only the first question.
    fn sync_quietly(&mut self) -> String {
        let r = self.run(&[], "");
        self.answer(YES);
        let (exit, text) = self.until_over(r);
        assert_eq!(exit, 0, "{text}");
        text
    }

    fn code(&self) -> String {
        match self.s.stage.sys.pairing() {
            Pairing::Code(c) => c.to_string(),
            p => panic!("{p:?}"),
        }
    }

    fn pair_with(&mut self, code: &str) -> (i32, String) {
        let (port, folder) = (self.port.clone(), self.dir.join("folder"));
        let r = self.run(&["pair", &port, folder.to_str().unwrap()], code);
        self.until_over(r)
    }

    fn pair(&mut self) {
        self.s.stage.open(Id::Computers, 0);
        self.s.stage.open(Id::Pair, 0);
        self.s.wait(100);
        let code = self.code();
        let (exit, text) = self.pair_with(&code);
        assert_eq!(exit, 0, "{text}");
        self.s.stage.keys(&[Key::Home]);
        assert_eq!(self.s.stage.shell.screen(), Id::Launcher);
    }

    fn note(&mut self, text: &str) -> u32 {
        let sys = &mut self.s.stage.sys;
        let id = sys.add_note();
        assert!(sys.note_text(id).unwrap().splice(0..0, text));
        sys.organiser.save().unwrap();
        id
    }

    fn titles(&self) -> Vec<String> {
        let sys = &self.s.stage.sys;
        let mut all: Vec<_> = (0..sys.notes()).map(|i| sys.note(i).unwrap().title.to_string()).collect();
        all.sort();
        all
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.file(name), text).unwrap();
    }
}

#[test]
fn a_code_is_good_for_one_try() {
    let mut d = Desk::new("sync-pair");
    // Without the page nobody can pair.
    let (exit, text) = d.pair_with("123456");
    assert!(exit == 1 && text.contains("Pair"), "{text}");
    d.s.stage.open(Id::Computers, 0);
    d.s.stage.keys(&[Key::Enter]);
    d.s.wait(100);
    assert_eq!(d.s.stage.shell.screen(), Id::Pair);
    let code = d.code();
    // What covers the page ends its code, and another one comes afterwards.
    let s = &mut d.s.stage;
    s.shell.go(&mut s.sys, Id::QuickPanel, 0, s.now);
    d.s.wait(100);
    assert_eq!(d.s.stage.sys.pairing(), Pairing::Off);
    d.s.stage.keys(&[Key::Backspace]);
    d.s.wait(100);
    let second = d.code();
    assert_ne!(code, second);
    let (exit, text) = d.pair_with(&code);
    assert!(exit == 1 && text.contains("Wrong code"), "{text}");
    assert_eq!(d.s.stage.sys.pairing(), Pairing::Used);
    // Also the right one would not do any more.
    assert_eq!(d.pair_with(&second).0, 1);
    assert_eq!(d.s.stage.sys.pairing(), Pairing::Used);
    // Enter closes the page; the button beside it asks for another code.
    d.s.stage.tap(100, 303);
    let third = d.code();
    assert!(![&code, &second].contains(&&third));
    let (exit, text) = d.pair_with(&third);
    assert_eq!(exit, 0, "{text}");
    // The page has gone, and with it the code.
    assert_eq!((d.s.stage.shell.screen(), d.s.stage.sys.pairing()), (Id::Computers, Pairing::Off));
    let c = d.s.stage.sys.computer(0).unwrap();
    assert!(!c.name.is_empty() && !c.last.is_known() && d.s.stage.sys.computer(1).is_none());
    assert_eq!(c.paired.day, 20_811);
}

#[test]
fn both_sides_get_what_is_new() {
    let mut d = Desk::new("sync-both");
    d.pair();
    let open = d.note("From the device\nx");
    let secret = d.note("Hidden\ny");
    assert!(d.s.stage.sys.set_private(Record::Note, secret, true));
    d.write("Notes/here.md", "From the folder\ny");
    let event = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:x\r\nBEGIN:VEVENT\r\nUID:a@b\r\nSUMMARY:Tide\r\n\
                 DTSTART:20261224T150000Z\r\nDTEND:20261224T160000Z\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\n\
                 TRIGGER:-PT10M\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    d.write("Calendar.ics", event);
    let before = d.s.stage.sys.next_alarm();
    // The editor is open meanwhile.
    d.s.stage.open(Id::NoteEdit, open);
    let text = d.sync(YES);
    assert!(text.contains("From the folder") && !text.contains("Hidden"), "{text}");
    assert_eq!(d.titles(), ["From the device", "From the folder", "Hidden"]);
    assert_eq!(std::fs::read_to_string(d.file("Notes/From the device.md")).unwrap(), "From the device\nx");
    assert!(!d.file("Notes/Hidden.md").exists());
    // The day and the alarms are made anew.
    assert!((0..).map_while(|i| d.s.stage.sys.event(20_811, i)).any(|e| e.title == "Tide"));
    let bell = d.s.stage.sys.next_alarm();
    assert!(bell.is_some() && bell != before, "{bell:?}");
    let c = d.s.stage.sys.computer(0).unwrap();
    assert!(c.last.is_known());

    // The page that is open shows the newer version.
    d.write("Notes/From the device.md", "From the device\nand then the PC");
    assert_eq!(d.s.stage.shell.screen(), Id::NoteEdit);
    d.sync(YES);
    assert_eq!(d.s.stage.sys.note_text(open).unwrap().text(), "From the device\nand then the PC");
    d.s.stage.type_text("!");
    d.s.wait(2000);
    assert_eq!(d.titles().len(), 3);

    // With the tick, and it is off again the next time.
    let text = d.sync(&[Key::Up, Key::Char(' '), Key::Down, Key::Right, Key::Enter]);
    assert!(d.file("Notes/Hidden.md").exists(), "{text}");
    let r = d.run(&[], "");
    d.answer(YES);
    assert_eq!(d.until_over(r).0, 0);
}

#[test]
fn no_means_no() {
    let mut d = Desk::new("sync-no");
    d.pair();
    d.note("Stays here");
    d.write("Notes/a.md", "Stays there");
    let r = d.run(&[], "");
    d.until("a question", |s| s.stage.shell.sheet() == Some(Id::ComputerAsks));
    // Meant for what was there before.
    d.s.stage.keys(YES);
    d.s.stage.tap(150, 200);
    d.s.stage.keys(&[Key::Backspace]);
    assert_eq!(d.s.stage.shell.sheet(), Some(Id::ComputerAsks));
    assert!(d.s.stage.sys.asked().is_some());
    d.answer(&[Key::Enter]);
    let (exit, text) = d.until_over(r);
    assert!(exit == 1 && text.contains("Refused"), "{text}");
    assert!(!d.file("Notes/Stays here.md").exists());
    assert_eq!(d.s.stage.shell.screen(), Id::Launcher);

    let r = d.run(&[], "");
    d.answer(YES);
    d.answer(&[Key::Backspace]);
    let (exit, text) = d.until_over(r);
    assert!(exit == 1 && text.contains("Refused"), "{text}");
    assert_eq!(d.titles(), ["Stays here"]);
    // Nothing was changed, so there is nothing to tell.
    d.s.wait(300);
    assert_eq!((d.s.stage.shell.screen(), d.s.stage.shell.sheet()), (Id::Launcher, None));
}

/// Many notes in the folder, so that there is a middle.
fn with_many(name: &str) -> Desk {
    let mut d = Desk::new(name);
    d.pair();
    for i in 0..300 {
        d.write(&format!("Notes/{i}.md"), &format!("Note {i:03}\n{}", "words ".repeat(300)));
    }
    d
}

/// The sheet "Sync not finished" is there: over the launcher nothing else is
/// a black bar between the title and the bar below.
fn is_told(d: &mut Desk) -> bool {
    let all: Vec<bool> = hand_sim::pixels(d.s.stage.frame()).collect();
    (40..280).any(|y| (30..200).all(|x| !all[y * 240 + x]))
}

/// All of them arrive in the end, and each once.
fn goes_on(d: &mut Desk) {
    d.sync(YES);
    let want: Vec<String> = (0..300).map(|i| format!("Note {i:03}")).collect();
    assert_eq!(d.titles(), want);
    assert_eq!(std::fs::read_dir(d.file("Notes")).unwrap().count(), 300);
}

#[test]
fn a_lock_ends_it() {
    let mut d = with_many("sync-lock");
    d.s.stage.sys.set_code("", LockStyle::Pin, "2468", false);
    d.s.wait(300);
    let r = d.run(&[], "");
    d.until_asked();
    d.s.stage.keys(&[Key::Lock]);
    // Nothing of it over the lock, and nothing that a key could answer.
    d.s.stage.keys(YES);
    assert_eq!((d.s.stage.sys.asked(), d.s.stage.shell.sheet()), (None, None));
    let (exit, text) = d.until_over(r);
    assert!(exit != 0, "{text}");
    // Locked from the start: it is told so.
    let r = d.run(&[], "");
    let (exit, text) = d.until_over(r);
    assert!(exit == 1 && text.contains("locked"), "{text}");
    assert_eq!(d.s.stage.sys.notes(), 0);

    let unlock = |d: &mut Desk| {
        d.s.stage.type_text(" 2468");
        d.s.stage.keys(&[Key::Enter]);
        d.until("open", |s| s.stage.shell.screen() == Id::Launcher);
        d.s.wait(100);
    };
    unlock(&mut d);
    assert!(!is_told(&mut d));
    let r = d.run(&[], "");
    d.answer(YES);
    d.answer(YES);
    d.until("the middle", |s| s.stage.sys.notes() > 20);
    d.s.stage.keys(&[Key::Lock]);
    let count = d.s.stage.sys.notes();
    let (exit, text) = d.until_over(r);
    assert!(exit != 0, "{text}");
    assert!(count < 300 && d.s.stage.sys.notes() == count);
    d.s.wait(300);
    assert_eq!(d.s.stage.shell.screen(), Id::Lock);
    unlock(&mut d);
    assert!(is_told(&mut d));
    d.s.stage.keys(&[Key::Enter]);
    assert!(is_told(&mut d), "too early to be read");
    d.s.wait(1100);
    d.s.stage.keys(&[Key::Enter]);
    d.s.wait(300);
    assert!(!is_told(&mut d));
    goes_on(&mut d);
}

#[test]
fn a_cut_line_loses_nothing() {
    let mut d = with_many("sync-cut");
    let mut r = d.run(&[], "");
    d.answer(YES);
    d.until_asked();
    r.0.kill().unwrap();
    r.0.wait().unwrap();
    // The question goes with whoever asked it.
    d.until("no question", |s| s.stage.shell.sheet().is_none());
    d.s.wait(300);
    assert!(!is_told(&mut d));
    let mut r = d.run(&[], "");
    d.answer(YES);
    d.answer(YES);
    d.until("the middle", |s| s.stage.sys.notes() > 20);
    r.0.kill().unwrap();
    r.0.wait().unwrap();
    d.until("the end", |s| s.stage.sys.syncing().is_none());
    d.s.wait(1300);
    assert!(is_told(&mut d) && d.s.stage.sys.notes() < 300);
    d.s.stage.keys(&[Key::Enter]);
    goes_on(&mut d);
}

/// A disk that needs twelve seconds for the backup, and a device that waits
/// only five: it hears that the work goes on.
#[test]
fn a_slow_disk_ends_no_sync() {
    let mut d = with_many("sync-slow");
    d.note("From the device");
    d.s.helpers.dock.as_mut().unwrap().wait_only(Duration::from_secs(5));
    d.flush = 40;
    let text = d.sync(YES);
    assert_eq!(d.titles().len(), 301, "{text}");
    assert!(d.file("Notes/From the device.md").exists());
    assert!(d.sync_quietly().contains("No changes."));
}

/// Two versions of the tool take turns with one state folder and one pairing.
/// `HANDSYNC_OLD` names the program of the other version.
#[test]
#[ignore = "needs another version of handsync"]
fn an_older_tool_and_this_one_take_turns() {
    let old = PathBuf::from(std::env::var_os("HANDSYNC_OLD").expect("HANDSYNC_OLD"));
    let mut d = Desk::new("sync-versions");
    d.tool = old.clone();
    d.pair();
    let secret = d.note("Hidden");
    assert!(d.s.stage.sys.set_private(Record::Note, secret, true));
    d.write("Notes/0.md", "Here 0");
    for (i, tool) in [&old, handsync(), &old, handsync(), handsync(), &old].into_iter().enumerate() {
        d.tool = tool.into();
        d.note(&format!("There {i}"));
        d.write(&format!("Notes/here {i}.md"), &format!("Here {}", i + 1));
        std::fs::remove_file(d.file("Notes/0.md")).ok();
        d.sync(if i % 2 == 0 { YES } else { &[Key::Up, Key::Char(' '), Key::Down, Key::Right, Key::Enter] });
        // The other one finds nothing left to do.
        d.tool = if tool == old { handsync().into() } else { old.clone() };
        assert!(d.sync_quietly().contains("No changes."), "{i}");
    }
    let mut want: Vec<String> = (0..6).flat_map(|i| [format!("Here {}", i + 1), format!("There {i}")]).collect();
    want.push("Hidden".into());
    want.sort();
    assert_eq!(d.titles(), want);
    let backups = d.run(&["backups"], "").end().1;
    let last = backups.lines().last().unwrap().to_owned();
    // A backup of one is good for the other.
    for tool in [&old, handsync()] {
        d.tool = tool.into();
        let r = d.run(&["restore", "--dry-run", &last], "");
        d.answer(YES);
        assert_eq!(d.until_over(r).0, 0);
    }

    // One goes on where the other was killed.
    for (first, second) in [(&*old, handsync()), (handsync(), &*old)] {
        let mut d = with_many("sync-versions-cut");
        d.tool = first.into();
        let mut r = d.run(&[], "");
        d.answer(YES);
        d.answer(YES);
        d.until("the middle", |s| s.stage.sys.notes() > 20);
        r.0.kill().unwrap();
        r.0.wait().unwrap();
        d.until("the end", |s| s.stage.sys.syncing().is_none());
        d.s.wait(1300);
        assert!(d.s.stage.sys.notes() < 300);
        d.s.stage.keys(&[Key::Enter]);
        d.tool = second.into();
        goes_on(&mut d);
    }
}

#[test]
fn a_computer_that_was_removed_is_nobody() {
    let mut d = with_many("sync-removed");
    // In the middle of a sync: it ends there.
    let r = d.run(&[], "");
    d.answer(YES);
    d.answer(YES);
    d.until("the middle", |s| s.stage.sys.notes() > 20);
    d.s.stage.open(Id::Computers, 0);
    d.s.stage.keys(&[Key::Enter]);
    d.s.stage.tap(180, 180);
    d.s.stage.keys(&[Key::Right, Key::Enter]);
    assert_eq!(d.s.stage.sys.computer(0), None);
    let count = d.s.stage.sys.notes();
    let (exit, text) = d.until_over(r);
    assert!(exit == 1 && text.contains("does not know this computer"), "{text}");
    assert!(count < 300 && d.s.stage.sys.notes() == count);
    let r = d.run(&[], "");
    let (exit, text) = d.until_over(r);
    assert!(exit == 1 && text.contains("does not know this computer"), "{text}");
}

/// What is typed in the second before it goes to flash meets a newer version
/// from the computer: both are there afterwards.
#[test]
fn typing_against_the_computer_loses_nothing() {
    let mut d = Desk::new("sync-typing");
    d.pair();
    let id = d.note("Plan\nfirst");
    d.sync(YES);
    d.write("Notes/Plan.md", "Plan\nfrom the PC");
    d.s.stage.open(Id::NoteEdit, id);
    let mut r = d.run(&[], "");
    d.answer(YES);
    d.until_asked();
    d.s.stage.keys(YES);
    // The clock of the interface stands still from here on.
    assert!(d.s.stage.sys.note_text(id).unwrap().splice(0..0, "My "));
    while r.0.try_wait().unwrap().is_none() {
        d.s.beat();
    }
    let (exit, text) = r.end();
    assert_eq!(exit, 0, "{text}");
    d.s.wait(2000);
    assert_eq!(d.s.stage.sys.note_text(id).unwrap().text(), "My Plan\nfirst");
    assert_eq!(d.titles(), ["My Plan"]);
    use hand_apps::services::Trash as _;
    assert_eq!((d.s.stage.sys.thrown(), d.s.stage.sys.thrown_at(0).unwrap().title.as_str()), (2, "Plan"));
    // Both are sealed there, but were never private to the owner.
    assert!((0..2).all(|i| !d.s.stage.sys.thrown_at(i).unwrap().private));
}

#[test]
fn an_event_that_a_computer_deletes_closes_its_page() {
    let mut d = Desk::new("sync-gone");
    d.pair();
    let sys = &mut d.s.stage.sys;
    let id = sys.add(Record::Event, Moment { day: 20_811, minute: 900 });
    assert!(sys.text(Field::EventTitle, id).unwrap().splice(0..0, "Swim"));
    sys.organiser.save().unwrap();
    d.sync(YES);
    let all = std::fs::read_to_string(d.file("Calendar.ics")).unwrap();
    let (head, rest) = all.split_once("BEGIN:VEVENT").unwrap();
    let (_, tail) = rest.split_once("END:VEVENT").unwrap();
    d.write("Calendar.ics", &format!("{head}{}", tail.trim_start()));
    d.s.stage.open(Id::Calendar, 0);
    let stage = &mut d.s.stage;
    stage.shell.go(&mut stage.sys, Id::EventEdit, id, stage.now);
    d.sync(YES);
    d.s.wait(300);
    assert_eq!(d.s.stage.shell.screen(), Id::Calendar);
}

/// The real tool on a port that it shares with a console.
#[test]
fn over_a_port_with_a_console() {
    let mut d = Desk::new("sync-console");
    let plug = usb::plug(usb::to_net(d.port.clone()));
    plug.typed.write_all(b"state\nhalf a li").unwrap();
    d.port = plug.name.clone();
    d.pair();
    d.note("From the device\nwith some words");
    d.write("Notes/From the folder.md", &"A long one\n".repeat(2900));
    let text = d.sync(YES);
    assert!(d.file("Notes/From the device.md").exists(), "{text}");
    assert_eq!(d.titles(), ["A long one", "From the device"]);
    // A lock in the middle: the tool hears of it at once.
    let r = d.run(&[], "");
    d.until_asked();
    d.s.stage.keys(&[Key::Lock]);
    let start = Instant::now();
    let (exit, _) = d.until_over(r);
    assert!(exit == 1 && start.elapsed().as_secs() < 60);
    // The console has what was typed before and after, and no more.
    std::thread::sleep(Duration::from_millis(500));
    plug.typed.write_all(b"stats\n").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(*plug.commands.lock().unwrap(), ["state", "stats"]);
    let c = plug.port.counts();
    assert_eq!((c.sessions, c.refused, c.pulled, c.stuck, c.anew), (3, 0, 0, 0, 0));
}

/// No two pieces of it are alike.
fn sound(len: u32) -> Vec<u8> {
    (0..len).map(|i| (i.wrapping_mul(0x9E37_79B1) >> 24) as u8).collect()
}

impl Desk {
    /// Files beside the folder, and `handsync put` for them.
    fn put(&self, files: &[&str]) -> Run {
        let files: Vec<String> = files.iter().map(|f| self.dir.join(f).to_str().unwrap().to_owned()).collect();
        let mut args = vec!["put", "--to", "/Music"];
        args.extend(files.iter().map(String::as_str));
        self.run(&args, "")
    }

    fn is_coming(&mut self) {
        self.until("the middle", |s| s.stage.sys.receiving().is_some_and(|r| r.done > 1_000_000));
    }

    /// What the card has of the owner's, and that nothing half is left.
    fn music(&mut self) -> Vec<String> {
        self.until("rest", |s| s.stage.sys.syncing().is_none());
        self.s.wait(300);
        assert_eq!(self.s.helpers.names("/.handos/incoming"), [""; 0]);
        self.s.helpers.names("/Music")
    }
}

#[test]
fn files_come_onto_the_card() {
    let mut d = Desk::new("sync-put");
    d.pair();
    let before = d.music();
    let song = sound(3_000_001);
    std::fs::write(d.dir.join("Ein Lied für Dich.mp3"), &song).unwrap();
    std::fs::write(d.dir.join("empty.txt"), "").unwrap();
    let files = ["Ein Lied für Dich.mp3", "empty.txt"];
    let r = d.put(&files);
    d.until_asked();
    let Wants::ToSend(f) = d.s.stage.sys.asked().unwrap().wants else { panic!() };
    assert_eq!((f.files, f.bytes, f.folder.as_str()), (2, 3_000_001, "Music"));
    d.answer(YES);
    let (exit, text) = d.until_over(r);
    assert!(exit == 0 && text.contains("empty.txt: 0 B on the card"), "{text}");
    assert_eq!(d.music().len(), before.len() + 2);
    assert!(d.s.helpers.contents("/Music/Ein Lied für Dich.mp3").unwrap() == song);
    assert_eq!(d.s.helpers.contents("/Music/empty.txt").unwrap(), b"");

    // Nothing is replaced, and what is new comes all the same.
    std::fs::write(d.dir.join("empty.txt"), "not any more").unwrap();
    std::fs::write(d.dir.join("new"), "words").unwrap();
    let r = d.put(&["empty.txt", "new"]);
    d.answer(YES);
    let (exit, text) = d.until_over(r);
    assert!(exit == 3 && text.contains("empty.txt: left out. There is something of this name"), "{text}");
    assert_eq!(d.s.helpers.contents("/Music/empty.txt").unwrap(), b"");
    assert_eq!(d.s.helpers.contents("/Music/new").unwrap(), b"words");

    // A list that was made before gets what has come.
    d.s.stage.open(Id::Pictures, 0);
    d.s.wait(500);
    let before = d.s.stage.sys.pictures();
    let file = d.dir.join("sea.bmp");
    std::fs::write(&file, hand_sim::card::bitmap(60, 40, |x, _| x * 4)).unwrap();
    let r = d.run(&["put", file.to_str().unwrap(), "--to", "/Pictures"], "");
    d.answer(YES);
    assert_eq!(d.until_over(r).0, 0);
    d.until("the new picture", |s| s.stage.sys.pictures() == before + 1);

    // So does Maps, without anybody taking the card out for it.
    d.s.stage.open(Id::Maps, 0);
    d.s.wait(500);
    assert!(d.s.stage.sys.area(0).is_none());
    let file = d.dir.join("ferrow.hmap");
    std::fs::write(&file, hand_sim::village::build()).unwrap();
    let r = d.run(&["put", file.to_str().unwrap(), "--to", "/Maps"], "");
    d.answer(YES);
    assert_eq!(d.until_over(r).0, 0);
    d.until("the new map", |s| s.stage.sys.area(0).is_some());
}

#[test]
fn files_need_a_yes_a_card_and_room() {
    let mut d = Desk::new("sync-put-no");
    d.pair();
    let before = d.music();
    std::fs::write(d.dir.join("a"), "words").unwrap();
    let r = d.put(&["a"]);
    d.answer(&[Key::Enter]);
    let (exit, text) = d.until_over(r);
    assert!(exit == 1 && text.contains("Refused"), "{text}");
    // A lock while it asks is a no as well.
    let r = d.put(&["a"]);
    d.until_asked();
    d.s.stage.keys(&[Key::Lock]);
    assert_eq!(d.until_over(r).0, 1);
    d.s.stage.keys(&[Key::Char(' ')]);
    d.until("open", |s| s.stage.shell.screen() == Id::Launcher);
    // No question that has no use.
    std::fs::File::create(d.dir.join("large")).unwrap().set_len(80 << 20).unwrap();
    let (r, asked) = (d.put(&["large"]), d.s.stage.sys.asked());
    let (exit, text) = d.until_over(r);
    assert!(exit == 1 && asked.is_none() && text.contains("not enough room"), "{text}");
    for to in ["/.handos/apps", "/Music/../x", "/Mu\u{202e}sic"] {
        let r = d.run(&["put", d.dir.join("a").to_str().unwrap(), "--to", to], "");
        let (exit, text) = d.until_over(r);
        assert!(exit == 1 && text.contains("cannot have such a folder"), "{to}: {text}");
    }
    assert_eq!(d.music(), before);
    d.s.helpers.insert(&mut d.s.stage.sys, None).unwrap();
    let r = d.put(&["a"]);
    let (exit, text) = d.until_over(r);
    assert!(exit == 1 && text.contains("no card"), "{text}");
}

/// Files that were agreed to come also while the device is locked. The owner
/// can stop them.
#[test]
fn files_come_through_a_lock_until_somebody_stops_them() {
    let mut d = Desk::new("sync-put-lock");
    d.pair();
    let before = d.music().len();
    let song = sound(8_000_000);
    std::fs::write(d.dir.join("long"), &song).unwrap();
    std::fs::write(d.dir.join("other"), &song).unwrap();
    d.s.stage.sys.set_code("", LockStyle::Pin, "2468", false);
    let r = d.put(&["long"]);
    d.answer(YES);
    d.is_coming();
    d.s.stage.keys(&[Key::Lock]);
    let (exit, text) = d.until_over(r);
    assert_eq!((exit, d.s.stage.shell.screen()), (0, Id::Lock), "{text}");
    assert!(d.s.helpers.contents("/Music/long").unwrap() == song);
    d.s.stage.type_text(" 2468");
    d.s.stage.keys(&[Key::Enter]);
    d.until("open", |s| s.stage.shell.screen() == Id::Launcher);

    let r = d.put(&["other"]);
    d.answer(YES);
    d.is_coming();
    d.s.stage.open(Id::Computers, 0);
    d.s.stage.tap(30, 303);
    assert_eq!(d.s.stage.sys.receiving(), None);
    let (exit, text) = d.until_over(r);
    assert!(exit == 1 && text.contains("Stopped on the device"), "{text}");
    assert_eq!(d.music().len(), before + 1);
}

#[test]
fn half_a_file_is_none() {
    let mut d = Desk::new("sync-put-cut");
    d.pair();
    let before = d.music();
    let song = sound(8_000_000);
    std::fs::write(d.dir.join("long"), &song).unwrap();
    let mut r = d.put(&["long"]);
    d.answer(YES);
    d.is_coming();
    r.0.kill().unwrap();
    r.0.wait().unwrap();
    assert_eq!(d.music(), before);
    // Another card, though a good one, is not the one that was agreed to.
    let r = d.put(&["long"]);
    d.answer(YES);
    d.is_coming();
    d.s.helpers.insert(&mut d.s.stage.sys, Some(Card::sample())).unwrap();
    let (exit, text) = d.until_over(r);
    assert!(exit == 1 && text.contains("no card, or it was taken out"), "{text}");
    assert_eq!(d.music(), before);
    // The computer is removed.
    let r = d.put(&["long"]);
    d.answer(YES);
    d.is_coming();
    let id = d.s.stage.sys.computer(0).unwrap().id;
    assert!(d.s.stage.sys.remove_computer(&id));
    let (exit, text) = d.until_over(r);
    assert!(exit == 1 && text.contains("Stopped"), "{text}");
    assert_eq!(d.music(), before);
}

impl Desk {
    /// `handsync get`, into a folder beside the other one.
    fn get(&self, args: &[&str]) -> Run {
        std::fs::create_dir_all(self.dir.join("here")).unwrap();
        let to = self.dir.join("here").to_str().unwrap().to_owned();
        self.run(&[&["get", "--to", &to], args].concat(), "")
    }

    /// What is there, hidden files too.
    fn here(&self) -> Vec<String> {
        let mut all: Vec<_> = std::fs::read_dir(self.dir.join("here"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_str().unwrap().to_owned())
            .collect();
        all.sort();
        all
    }

    /// Puts files there without a computer.
    fn lay(&mut self, path: &str, bytes: &[u8]) {
        assert!(self.s.helpers.lay(path, bytes), "{path}");
    }
}

#[test]
fn files_go_to_the_computer() {
    let mut d = Desk::new("sync-get");
    d.pair();
    let song = sound(3_000_001);
    d.lay("/Music/Ein Lied für Dich.mp3", &song);
    d.lay("/Recordings/REC-1.wav", b"voice");
    let r = d.run(&["get", "--list", "/music"], "");
    d.until_asked();
    let wants = d.s.stage.sys.asked().unwrap().wants;
    assert_eq!(wants, Wants::ToList { folder: "Music".into(), drawer: Drawer::Other });
    d.answer(YES);
    let (exit, text) = d.until_over(r);
    assert!(exit == 0 && text.contains("3.0 MB  Ein Lied für Dich.mp3\n"), "{text}");

    // The recording has a question of its own, though it was named first.
    let r = d.get(&["/Recordings/REC-1.wav", "/Music/Ein Lied für Dich.mp3", "/Music/nowhere"]);
    let mut asked = Vec::new();
    for _ in 0..2 {
        d.until_asked();
        let Wants::ToFetch(f) = d.s.stage.sys.asked().unwrap().wants else { panic!() };
        asked.push((f.files, f.bytes, f.folder.to_string(), f.drawer));
        d.answer(YES);
    }
    let (exit, text) = d.until_over(r);
    assert!(exit == 3 && text.contains("nowhere: left out. There is no such file"), "{text}");
    let music = (2, 3_000_001, "Music".to_owned(), Drawer::Other);
    assert_eq!(asked, [music, (1, 5, "Recordings".to_owned(), Drawer::Recordings)]);
    assert_eq!(d.here(), ["Ein Lied für Dich.mp3", "REC-1.wav"]);
    assert!(std::fs::read(d.dir.join("here/Ein Lied für Dich.mp3")).unwrap() == song);
    assert_eq!(std::fs::read(d.dir.join("here/REC-1.wav")).unwrap(), b"voice");

    // Not in the place of another one, and nobody is asked for nothing.
    let r = d.get(&["/Recordings/REC-1.wav"]);
    let (exit, text) = d.until_over(r);
    assert!(exit == 1 && text.contains("there already"), "{text}");
    std::fs::write(d.dir.join("here/REC-1.wav"), "mine").unwrap();
    let r = d.get(&["--replace", "/Recordings/REC-1.wav"]);
    d.answer(YES);
    assert_eq!(d.until_over(r).0, 0);
    assert_eq!(std::fs::read(d.dir.join("here/REC-1.wav")).unwrap(), b"voice");
}

/// The disk needs longer for one file than the device waits. The next file is
/// on its way by then, and the end of the last needs no device.
#[test]
fn a_slow_disk_ends_no_get() {
    let mut d = Desk::new("sync-get-slow");
    d.pair();
    let song = sound(300_000);
    d.lay("/Music/one", &song);
    d.lay("/Music/two", &song);
    d.s.helpers.dock.as_mut().unwrap().wait_only(Duration::from_secs(3));
    d.flush = 4000;
    let r = d.get(&["/Music/one", "/Music/two"]);
    d.answer(YES);
    let (exit, text) = d.until_over(r);
    assert_eq!(exit, 0, "{text}");
    assert_eq!(d.here(), ["one", "two"]);
    assert!(std::fs::read(d.dir.join("here/two")).unwrap() == song);
}

/// Nothing without a yes, nothing of the system, and nothing any more when the
/// device is locked.
#[test]
fn a_lock_ends_what_goes_to_the_computer() {
    let mut d = Desk::new("sync-get-lock");
    d.pair();
    d.lay("/Music/long", &sound(20_000_000));
    d.lay("/.handos/apps/one", b"secret");
    let r = d.get(&["/Music/long"]);
    d.answer(&[Key::Enter]);
    let (exit, text) = d.until_over(r);
    assert!(exit == 1 && text.contains("Refused"), "{text}");
    for args in [&["/.handos/apps/one"][..], &["/Music/../.handos/apps/one"]] {
        let r = d.get(args);
        let (exit, text) = d.until_over(r);
        assert!(exit == 1 && text.contains("cannot have such a folder"), "{text}");
    }
    for how in ["lock", "stop"] {
        let r = d.get(&["/Music/long"]);
        d.answer(YES);
        d.until("the middle", |s| s.stage.sys.receiving().is_some_and(|r| r.out && r.done > 1_000_000));
        if how == "lock" {
            d.s.stage.keys(&[Key::Lock]);
            assert!(d.s.stage.sys.receiving().is_none_or(|r| r.done < r.all));
        } else {
            d.s.stage.open(Id::Computers, 0);
            d.s.stage.tap(30, 303);
        }
        let (exit, text) = d.until_over(r);
        let why = if how == "lock" { "device was locked" } else { "Stopped on the device" };
        assert!(exit == 1 && text.contains(why), "{text}");
        assert_eq!(d.here(), [""; 0]);
        d.s.stage.keys(&[Key::Char(' ')]);
        d.until("open", |s| s.stage.shell.screen() == Id::Launcher || how == "stop");
    }
}

#[test]
fn a_file_takes_the_place_of_another() {
    let mut d = Desk::new("sync-put-replace");
    d.pair();
    d.lay("/Music/a.mp3", b"old");
    std::fs::write(d.dir.join("a.mp3"), "newer").unwrap();
    std::fs::write(d.dir.join("b.mp3"), "words").unwrap();
    let files = [d.dir.join("a.mp3"), d.dir.join("b.mp3")].map(|f| f.to_str().unwrap().to_owned());
    let r = d.run(&["put", "--replace", "--to", "/Music", &files[0], &files[1]], "");
    d.until_asked();
    let Wants::ToSend(f) = d.s.stage.sys.asked().unwrap().wants else { panic!() };
    assert_eq!((f.files, f.bytes, f.replaces), (2, 10, 1));
    d.answer(YES);
    let (exit, text) = d.until_over(r);
    assert_eq!(exit, 0, "{text}");
    assert_eq!(d.s.helpers.contents("/Music/a.mp3").unwrap(), b"newer");
    // It is in the trash like any other, and comes back beside the new one.
    d.until("the trash", |s| (0..s.stage.sys.thrown()).any(|i| s.stage.sys.thrown_at(i).unwrap().title == "a.mp3"));
    let id = d.s.stage.sys.thrown_at(0).unwrap();
    assert!(d.s.stage.sys.bring_back(id.what, id.id));
    d.until("both", |s| s.helpers.contents("/Music/a (2).mp3").is_some_and(|b| b == b"old"));
}
