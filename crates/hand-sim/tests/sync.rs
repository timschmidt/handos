//! The device and the real `handsync`: how a computer becomes a partner, and
//! that nothing happens without the owner.

use hand_apps::Id;
use hand_apps::services::{
    Agenda, Computers as _, Field, LockStyle, Moment, Notes as _, Pairing, Record, Records as _, Vault as _,
};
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
        Self { s, dir, port }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.join("folder").join(name)
    }

    fn run(&self, args: &[&str], input: &str) -> Run {
        let mut c = Command::new(handsync());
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
        // Long, because the PC may have much else to do, above all with its
        // disk: the tool waits for that at each file.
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
    assert!(d.s.stage.sys.set_private(secret, true));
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
    d.s.stage.open(Id::EventEdit, id);
    d.sync(YES);
    d.s.wait(300);
    assert_eq!(d.s.stage.shell.screen(), Id::Calendar);
}

/// A serial port as the firmware has it, console and all, in front of the
/// simulator's device. What the console was told to do.
mod usb {
    use embassy_futures::select::{select, select3};
    use embassy_time::Timer;
    use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
    use hand_system::port::{Outside, Port};
    use std::os::fd::AsRawFd;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// Anything that says "not now" instead of waiting.
    struct Way<T>(T);

    impl<T> ErrorType for Way<T> {
        type Error = ErrorKind;
    }

    async fn when_ready(mut f: impl FnMut() -> std::io::Result<usize>) -> Result<usize, ErrorKind> {
        use std::io::ErrorKind::{Interrupted, TimedOut, WouldBlock};
        loop {
            match f() {
                Err(e) if matches!(e.kind(), WouldBlock | TimedOut | Interrupted) => Timer::after_millis(1).await,
                r => return r.map_err(|_| ErrorKind::Other),
            }
        }
    }

    impl<T: std::io::Read> Read for Way<T> {
        async fn read(&mut self, to: &mut [u8]) -> Result<usize, ErrorKind> {
            when_ready(|| self.0.read(to)).await
        }
    }

    impl<T: std::io::Write> Write for Way<T> {
        async fn write(&mut self, bytes: &[u8]) -> Result<usize, ErrorKind> {
            when_ready(|| self.0.write(bytes)).await
        }
        async fn flush(&mut self) -> Result<(), ErrorKind> {
            Ok(())
        }
    }

    struct Console(Arc<Mutex<Vec<String>>>);

    impl Outside for Console {
        async fn command(&mut self, line: &str) {
            self.0.lock().unwrap().push(line.into());
        }
        fn speak(&mut self, _: bool) {}
        fn serves(&self) -> bool {
            true
        }
        fn is_connected(&mut self) -> bool {
            true
        }
    }

    pub struct Plug {
        /// `/dev/pts/…`
        pub name: String,
        pub commands: Arc<Mutex<Vec<String>>>,
        /// The computer's end, for what is not the tool.
        pub typed: serial2::SerialPort,
        pub port: &'static Port,
    }

    /// It ends with the test.
    pub fn plug(device: String) -> Plug {
        let (mut ours, theirs) = serial2::SerialPort::pair().unwrap();
        let mut raw = theirs.get_configuration().unwrap();
        raw.set_raw();
        theirs.set_configuration(&raw).unwrap();
        ours.set_read_timeout(Duration::ZERO).unwrap();
        ours.set_write_timeout(Duration::ZERO).unwrap();
        let name = std::fs::read_link(format!("/proc/self/fd/{}", theirs.as_raw_fd())).unwrap();
        let (port, commands): (&'static Port, _) = (Box::leak(Box::new(Port::new())), Arc::default());
        let mut console = Console(Arc::clone(&commands));
        std::thread::spawn(move || {
            let tx = Way(ours.try_clone().unwrap());
            let sessions = async {
                loop {
                    let mut line = port.computer(|| false).await;
                    let net = std::net::TcpStream::connect(&device).unwrap();
                    net.set_nonblocking(true).unwrap();
                    let (mut to, mut from) = (Way(net.try_clone().unwrap()), Way(net));
                    let (mut a, mut b) = ([0; 700], [0; 700]);
                    // Both ways, until one of the ends is gone.
                    loop {
                        use embassy_futures::select::Either;
                        let ok = match select(line.read(&mut a), from.read(&mut b)).await {
                            Either::First(Ok(n)) if n > 0 => to.write_all(&a[..n]).await.is_ok(),
                            Either::Second(Ok(n)) if n > 0 => line.write_all(&b[..n]).await.is_ok(),
                            _ => false,
                        };
                        if !ok {
                            break;
                        }
                    }
                }
            };
            let nothing = std::future::pending::<()>();
            embassy_futures::block_on(select3(port.keep(Way(ours), tx, &mut console), sessions, nothing));
        });
        Plug { name: name.to_str().unwrap().into(), commands, typed: theirs, port }
    }
}

/// The real tool on a port that it shares with a console.
#[test]
fn over_a_port_with_a_console() {
    let mut d = Desk::new("sync-console");
    let plug = usb::plug(d.port.clone());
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
