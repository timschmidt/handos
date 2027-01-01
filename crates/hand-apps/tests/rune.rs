//! Programs in Rune, by keys and touches: making, changing, running and
//! getting rid of them. The fake's Rune knows only the packet's programs.

use hand_apps::bench::Memory;
use hand_apps::fake::rune::Desk;
use hand_apps::scenes::Stage;
use hand_apps::services::{Programs, RunState, Standing};
use hand_apps::{Id, Notice};
use hand_rune_abi::bytes::Writer;
use hand_rune_abi::link::Link;
use hand_rune_abi::msg::{Compiled, Problem, Run, Trouble, from_rune, to_rune};
use hand_ui::{Key, Press};
use std::sync::atomic::AtomicU32;

fn stage() -> Stage {
    let mut s = Stage::new();
    s.sys.rune.desk = Desk::new(Box::leak(Box::new(Memory::new()))).map(|d| Box::leak(Box::new(d)));
    s
}

fn source(s: &mut Stage) -> String {
    let mut out = String::new();
    s.sys.workshop(&mut |w| out = w.ed.text().parts(0..w.ed.text().len()).concat());
    out
}

fn line(s: &mut Stage) -> usize {
    let mut n = 0;
    s.sys.workshop(&mut |w| n = w.place().0);
    n
}

#[test]
fn a_template_becomes_a_program() {
    let mut s = stage();
    s.open(Id::Projects, 0);
    s.keys(&[Key::Command('N')]);
    assert_eq!(s.shell.screen(), Id::NewProject);
    // The name follows the template until somebody types one.
    s.keys(&[Key::Down, Key::Down, Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Code);
    let p = s.sys.program(0).unwrap();
    assert_eq!((&*p.name, p.standing), ("Dice", Standing::New));
    assert!(source(&mut s).contains("ui::canvas"));
    // Back leads to the list, not to the choice of a template.
    s.keys(&[Key::Backspace]);
    s.type_text("");
    assert_eq!(s.shell.screen(), Id::Code, "Backspace deletes in a text");
    s.tap(10, 10);
    assert_eq!(s.shell.screen(), Id::Projects);
    // Gone and back again.
    let count = s.sys.programs();
    s.keys(&[Key::Command('T')]);
    assert_eq!(s.sys.programs(), count - 1);
    s.keys(&[Key::Command('Z')]);
    assert_eq!(s.sys.programs(), count);
}

#[test]
fn what_is_typed_is_what_runs() {
    let mut s = stage();
    s.open(Id::Code, 3);
    s.keys(&[Key::Command('R')]);
    // It does not start; the caret is at the first error, E goes on.
    assert_eq!((s.shell.screen(), s.sys.progress()), (Id::Code, (3, RunState::Refused)));
    assert_eq!(line(&mut s), 10);
    s.keys(&[Key::Command('E')]);
    assert_eq!(line(&mut s), 21);
    // From the list of errors, Enter goes to the place.
    s.keys(&[Key::Command('O'), Key::Enter]);
    assert_eq!((s.shell.screen(), line(&mut s)), (Id::Code, 10));
    // Without the mistakes it runs.
    s.sys.workshop(&mut |w| {
        let all =
            w.ed.text().parts(0..w.ed.text().len()).concat().replace("in hours", "in s.rows").replace("HTU", "HUT");
        w.ed.select_all();
        w.ed.insert(&all).unwrap();
    });
    assert_eq!(s.sys.program_by(3).unwrap().standing, Standing::Changed);
    s.keys(&[Key::Command('R')]);
    assert_eq!((s.shell.screen(), s.sys.progress()), (Id::RuneApp, (3, RunState::Open)));
    assert_eq!(s.sys.program_by(3).unwrap().standing, Standing::Runs);
}

#[test]
fn an_app_of_ones_own_stays_open_behind_others() {
    let mut s = stage();
    s.home();
    s.type_text("ha");
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::RuneApp);
    // The third row gets its tick, and has it after a look elsewhere;
    // the focus is where it was too.
    s.keys(&[Key::Down, Key::Down, Key::Char(' ')]);
    let ticked = *s.frame();
    s.keys(&[Key::Home]);
    assert_eq!(s.sys.progress(), (1, RunState::Open));
    s.type_text("ha");
    s.keys(&[Key::Enter]);
    s.settle();
    assert!(*s.frame() == ticked);
    // Back closes it.
    s.keys(&[Key::Backspace]);
    assert_eq!((s.shell.screen(), s.sys.progress()), (Id::Launcher, (1, RunState::Ended)));
    // Its menu ends with the system's lines.
    s.keys(&[Key::Enter, Key::Command('I')]);
    assert_eq!(s.shell.screen(), Id::AppPage);
    s.keys(&[Key::Backspace, Key::Command('E')]);
    assert_eq!(s.shell.screen(), Id::Code);
}

/// An app may change its rows while its menu is open. A line that was chosen
/// for a row does nothing to the one that has taken its place.
#[test]
fn a_line_of_the_menu_is_meant_for_what_was_seen() {
    let mut s = stage();
    s.open(Id::RuneApp, 1);
    let page = |s: &mut Stage| *s.frame();
    let four = page(&mut s);
    s.keys(&[Key::Menu]);
    s.sys.rune.desk.as_mut().unwrap().first_row_goes();
    s.settle();
    s.keys(&[Key::Enter]);
    s.settle();
    let three = page(&mut s);
    assert!(three != four);

    // As long as nothing changes it does what it says.
    s.keys(&[Key::Menu, Key::Enter]);
    s.settle();
    let two = page(&mut s);
    assert!(two != three);
    s.keys(&[Key::Menu, Key::Backspace]);
    s.settle();
    assert!(page(&mut s) == two);

    // What the first part came to is one row less, not two.
    let mut t = stage();
    t.open(Id::RuneApp, 1);
    t.keys(&[Key::Menu, Key::Enter]);
    t.settle();
    assert!(page(&mut t) == three);
}

#[test]
fn a_foreign_app_closes_when_it_is_left() {
    let mut s = stage();
    s.sys.rune.receive();
    s.open(Id::Received, 0);
    // Nothing ran. Read it has the focus.
    assert_eq!(s.sys.progress().1, RunState::Nothing);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Code);
    // To keep it and to start it are two decisions.
    s.keys(&[Key::Command('R')]);
    assert_eq!((s.shell.screen(), s.sys.progress().1), (Id::Code, RunState::Nothing));
    s.keys(&[Key::Backspace]);
    s.tap(105, 303);
    assert!(s.sys.parcel().is_none() && s.sys.progress().1 == RunState::Nothing);
    s.open(Id::Code, 7);
    s.keys(&[Key::Command('R')]);
    assert_eq!(s.sys.progress(), (7, RunState::Open));
    s.keys(&[Key::Lock]);
    assert_eq!(s.sys.progress(), (7, RunState::Ended));
    // Another one can be thrown away without having run.
    let mut s = stage();
    let count = s.sys.programs();
    s.sys.rune.receive();
    s.open(Id::Received, 0);
    s.tap(205, 303);
    assert_eq!((s.sys.parcel(), s.sys.programs()), (None, count));
    assert_eq!(s.shell.screen(), Id::Launcher);
}

#[test]
fn an_app_that_does_not_answer_can_be_left_alone_or_stopped() {
    let mut s = stage();
    s.sys.rune.receive();
    s.open(Id::RuneApp, 7);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.sheet(), Some(Id::Busy));
    // Wait has the focus.
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.sheet(), s.shell.screen()), (None, Id::RuneApp));
    assert_eq!(s.sys.progress(), (7, RunState::Open));
    s.keys(&[Key::Enter]);
    s.tap(120, 233);
    assert_eq!((s.shell.sheet(), s.shell.screen()), (None, Id::Launcher));
    assert_eq!(s.sys.progress(), (7, RunState::Ended));
    // The system goes on in the meantime.
    s.open(Id::RuneApp, 7);
    s.keys(&[Key::Enter, Key::Home]);
    assert_eq!(s.shell.screen(), Id::Launcher);
}

#[test]
fn an_error_leads_to_its_line() {
    let mut s = stage();
    assert!(s.play("r19-stopped"));
    assert_eq!((s.shell.screen(), s.sys.progress()), (Id::Stopped, (1, RunState::Failed)));
    let n = s.sys.report().unwrap().failure.unwrap().line as usize;
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.screen(), line(&mut s)), (Id::Code, n));
    // The list says so as well.
    assert_eq!(s.sys.program_by(1).unwrap().standing, Standing::Wrong(n as u32));
}

#[test]
fn a_name_nobody_typed_gives_way() {
    let mut s = stage();
    s.open(Id::NewProject, 0);
    s.type_text("Water");
    s.keys(&[Key::Enter]);
    assert_eq!(&*s.sys.program(0).unwrap().name, "Water");
    // The empty template is called App; its page has a better name.
    s.open(Id::NewProject, 0);
    s.keys(&[Key::Down; 5]);
    s.keys(&[Key::Enter]);
    let id = s.sys.program(0).unwrap().id;
    assert_eq!(&*s.sys.program(0).unwrap().name, "App");
    s.sys.workshop(&mut |w| {
        w.ed.clear();
        w.ed.load("// ui::page(\"No\")\npub fn view(s) {\n    ui::page(\"Glasses\", [])\n}\n").unwrap();
    });
    s.open(Id::AddApp, id);
    s.keys(&[Key::Enter]);
    let p = s.sys.program_by(id).unwrap();
    assert_eq!((&*p.name, p.in_launcher), ("Glasses", true));
    // Now it has a name, and Find knows it.
    s.open(Id::Find, 0);
    s.type_text("glas");
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::RuneApp);
    // So it does the apps of HandOS.
    s.open(Id::Find, 0);
    s.type_text("calcu");
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Calculator);
}

#[test]
fn the_editor_offers_the_launcher_after_a_good_run() {
    let mut s = stage();
    s.open(Id::Code, 2);
    // Changed since its last run: P does nothing yet.
    s.keys(&[Key::Command('P')]);
    assert_eq!(s.shell.screen(), Id::Code);
    s.keys(&[Key::Command('R'), Key::Backspace]);
    s.open(Id::Code, 2);
    s.keys(&[Key::Command('P')]);
    assert_eq!(s.shell.screen(), Id::AddApp);
    s.keys(&[Key::Enter]);
    assert!(s.sys.program_by(2).unwrap().in_launcher);
    s.open(Id::Code, 2);
    s.keys(&[Key::Command('P')]);
    assert_eq!(s.shell.screen(), Id::Code);
}

#[test]
fn adding_to_the_launcher_and_drawing_an_icon() {
    let mut s = stage();
    s.open(Id::AddApp, 2);
    s.type_text("s 24");
    s.tap(190, 172);
    assert_eq!(s.shell.screen(), Id::IconEdit);
    // The cell in the middle, by key and by finger.
    s.keys(&[Key::Char(' '), Key::Char('f'), Key::Char(' ')]);
    s.tap(8 + 3, 25 + 3);
    s.tap(10, 10);
    assert_eq!(s.shell.screen(), Id::AddApp);
    let icon = s.sys.program_by(2).unwrap().icon.unwrap();
    assert_eq!(icon.iter().map(|b| b.count_ones()).sum::<u32>(), 3);
    assert_eq!((icon[0], icon[15 * 4 + 1]), (0x80, 0b0001_1000));
    s.tap(30, 303);
    let p = s.sys.program_by(2).unwrap();
    assert_eq!((&*p.name, p.in_launcher), ("Tips 24", true));
    s.home();
    s.keys(&[Key::Home]);
    s.type_text("tips");
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.screen(), s.sys.progress().0), (Id::RuneApp, 2));
}

#[test]
fn the_reference_opens_from_a_word_and_its_examples_can_be_tried() {
    let mut s = stage();
    s.open(Id::Code, 2);
    s.sys.workshop(&mut |w| {
        let at = (0..w.ed.text().len()).find(|i| w.ed.text().is_at(*i, "ui::slider")).unwrap() + 6;
        w.ed.select(at..at);
    });
    s.keys(&[Key::Command('L')]);
    assert_eq!(s.shell.screen(), Id::RefPage);
    let count = s.sys.programs();
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.screen(), s.sys.programs()), (Id::Code, count + 1));
    assert_eq!(&*s.sys.program(0).unwrap().name, "slider");
    assert!(source(&mut s).contains("ui::slider("));
    // Typing searches; the first hit opens with Enter.
    s.open(Id::Reference, 0);
    s.type_text("slider");
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::RefPage);
}

#[test]
fn sideways_and_back() {
    let mut s = stage();
    s.open(Id::Code, 1);
    let flat = *s.frame();
    s.keys(&[Key::Command('W')]);
    assert!(*s.frame() != flat);
    s.type_text("x");
    assert!(source(&mut s).starts_with('x'));
    s.keys(&[Key::Command('Z'), Key::Command('W')]);
    assert!(*s.frame() == flat);
}

#[test]
fn a_new_app_has_its_own_name_on_its_page() {
    for (name, title) in [("Shopping", "ui::page(\"Shopping\""), ("My \"own\"", "ui::page(\"Habits\"")] {
        let mut s = stage();
        s.open(Id::Projects, 0);
        s.keys(&[Key::Command('N')]);
        if s.shell.screen() != Id::NewProject {
            s.open(Id::NewProject, 0);
        }
        s.type_text(name);
        s.keys(&[Key::Enter]);
        assert_eq!((s.shell.screen(), line(&mut s)), (Id::Code, 1));
        assert!(source(&mut s).contains(title), "{}", source(&mut s));
        assert!(!s.says("Changed"));
    }
}

#[test]
fn digits_lead_to_a_line() {
    let mut s = stage();
    s.open(Id::Code, 1);
    s.keys(&[Key::Command('G')]);
    s.type_text("123");
    assert!(s.says("Line 123"));
    s.keys(&[Key::Backspace, Key::Enter]);
    assert_eq!((s.shell.screen(), line(&mut s)), (Id::Code, 12));
    // Further than the end is the end, and without digits it is as before.
    s.keys(&[Key::Command('G')]);
    s.type_text("99999");
    s.keys(&[Key::Enter]);
    let last = source(&mut s).split('\n').count();
    assert_eq!((s.shell.screen(), line(&mut s)), (Id::Code, last));
    s.keys(&[Key::Command('G')]);
    s.type_text("1");
    s.keys(&[Key::Backspace, Key::Backspace]);
    assert_eq!((s.shell.screen(), line(&mut s)), (Id::Code, last));
}

#[test]
fn what_was_undone_is_done_again() {
    let mut s = stage();
    s.open(Id::Code, 1);
    s.type_text("x");
    let with = source(&mut s);
    s.keys(&[Key::Command('Z')]);
    let without = source(&mut s);
    assert_ne!(with, without);
    s.keys(&[Key::Command('Y')]);
    assert_eq!(source(&mut s), with);
    s.keys(&[Key::Command('Y')]);
    assert!(s.says("Nothing to redo"));
    assert_eq!(source(&mut s), with);
}

#[test]
fn find_goes_on_and_back() {
    let mut s = stage();
    s.open(Id::Code, 1);
    let text = source(&mut s);
    let hits: Vec<usize> = (0..).zip(text.split('\n')).filter(|l| l.1.contains("ui::")).map(|l| l.0).collect();
    assert!(hits.len() > 2, "{hits:?}");
    s.keys(&[Key::Command('F')]);
    s.type_text("ui::");
    s.keys(&[Key::Enter]);
    let first = line(&mut s);
    s.keys(&[Key::Enter]);
    assert!(line(&mut s) > first);
    let back = Press { shift: true, ..Key::Enter.into() };
    s.shell.press(&mut s.sys, back, s.now + 50);
    s.settle();
    assert_eq!(line(&mut s), first);
    assert_eq!(source(&mut s), text);
    // F once more goes to the text, where the place is marked.
    s.keys(&[Key::Command('F')]);
    s.type_text("x");
    assert_eq!(source(&mut s), text.replacen("ui::", "x", 1));
    s.keys(&[Key::Command('Z')]);
    // How many were replaced is said.
    s.keys(&[Key::Command('F')]);
    s.type_text("ui::");
    s.tap(145, 303);
    let count = text.matches("ui::").count();
    assert!(s.says(&format!("{count} replaced")));
    assert!(!source(&mut s).contains("ui::"));
}

/// Without the memory for a desk, all of these screens still open.
#[test]
fn without_a_desk_nothing_breaks() {
    let mut s = Stage::new();
    s.sys.rune.receive();
    for id in [Id::Code, Id::Output, Id::Console, Id::RuneApp, Id::Stopped, Id::RefPage, Id::AddApp, Id::IconEdit] {
        s.open(id, 1);
        s.keys(&[Key::Enter, Key::Down, Key::Char('a'), Key::Command('R'), Key::Menu, Key::Backspace]);
        s.shell.notify(&mut s.sys, Notice::Changed, s.now);
        s.settle();
    }
}

/// Plays a Rune that panics on the run it was given.
fn panics(ring: &'static [AtomicU32]) {
    let link = Link::join(ring).unwrap();
    let mut inbox = vec![0; 200_000];
    while let Some((kind, len)) = link.receive(&mut inbox).unwrap() {
        let Some(run) = (kind == to_rune::RUN).then(|| Run::read(&inbox[..len]).unwrap().run) else { continue };
        let mut buf = [0; 200];
        let mut w = Writer::new(&mut buf);
        Problem { run, trouble: Trouble::Defect, text: "a panic", ..Problem::default() }.write(&mut w);
        link.send(from_rune::PROBLEM, &[w.done().unwrap()]).unwrap();
        link.send(from_rune::ENDED, &[&run.to_le_bytes(), &[0]]).unwrap();
    }
}

/// Plays a Rune whose program works long before it has a page.
struct Played {
    link: Link<'static>,
    inbox: Vec<u8>,
    run: u32,
}

impl Played {
    fn new(s: &mut Stage) -> Self {
        let (desk, ring) = Desk::for_rune(Box::leak(Box::new(Memory::new()))).unwrap();
        s.sys.rune.desk = Some(Box::leak(Box::new(desk)));
        Self { link: Link::join(ring).unwrap(), inbox: vec![0; 200_000], run: 0 }
    }

    /// The run that was asked for, and whether it shall end.
    fn hear(&mut self) -> bool {
        let mut close = false;
        while let Some((kind, len)) = self.link.receive(&mut self.inbox).unwrap() {
            match kind {
                to_rune::RUN => self.run = Run::read(&self.inbox[..len]).unwrap().run,
                to_rune::CLOSE => close = true,
                _ => {}
            }
        }
        close
    }

    fn tell(&self, s: &mut Stage, kind: u16, rest: &[u8]) {
        self.link.send(kind, &[&self.run.to_le_bytes(), rest]).unwrap();
        self.told(s);
    }

    fn told(&self, s: &mut Stage) {
        s.sys.poll_rune(s.now);
        s.shell.notify(&mut s.sys, Notice::Changed, s.now);
        s.settle();
    }

    fn is_slow(&self, s: &mut Stage) {
        self.tell(s, from_rune::SLOW, &3u32.to_le_bytes());
        assert_eq!((s.shell.sheet(), s.sys.progress().1), (Some(Id::Busy), RunState::Slow));
    }
}

#[test]
fn what_takes_long_to_start_can_be_stopped_from_where_it_was_started() {
    for from in [Id::Code, Id::Output, Id::Projects] {
        let mut s = stage();
        let mut rune = Played::new(&mut s);
        s.open(from, 2);
        if from == Id::Projects {
            s.keys(&[Key::Down]);
        }
        let before = *s.frame();
        s.keys(&[Key::Command('R')]);
        assert!(!rune.hear());
        assert_eq!((s.shell.screen(), s.sys.progress().1), (from, RunState::Starting));
        rune.is_slow(&mut s);
        // Wait has the focus. After that it asks again.
        s.keys(&[Key::Enter]);
        assert_eq!((s.shell.sheet(), s.shell.screen()), (None, from));
        assert_eq!(s.sys.progress().1, RunState::Starting);
        rune.is_slow(&mut s);
        // Stop, left of it. The program never opens, not even while it ends.
        s.tap(130, 233);
        assert!(rune.hear(), "{from:?}");
        rune.told(&mut s);
        assert_eq!((s.shell.sheet(), s.shell.screen()), (None, from));
        rune.tell(&mut s, from_rune::ENDED, &[1]);
        assert_eq!((s.shell.screen(), s.sys.progress().1), (from, RunState::Ended));
        if from == Id::Code {
            assert!(*s.frame() == before, "nothing works any more");
        }
    }
}

/// The question is not the last thing that is seen of a program which ends or
/// opens while it stands there.
#[test]
fn the_question_goes_when_the_program_ends() {
    let mut s = stage();
    let mut rune = Played::new(&mut s);
    s.open(Id::Code, 2);
    s.keys(&[Key::Command('R')]);
    rune.hear();
    rune.is_slow(&mut s);
    let mut buf = [0; 200];
    let mut w = Writer::new(&mut buf);
    let p = Problem { run: rune.run, trouble: Trouble::Endless, line: 3, text: "too long", ..Problem::default() };
    p.write(&mut w);
    rune.link.send(from_rune::PROBLEM, &[w.done().unwrap()]).unwrap();
    rune.tell(&mut s, from_rune::ENDED, &[0]);
    assert_eq!((s.shell.sheet(), s.shell.screen()), (None, Id::Stopped));
}

#[test]
fn a_defect_of_rune_does_not_block_the_next_start() {
    let mut s = Stage::new();
    let (desk, ring) = Desk::for_rune(Box::leak(Box::new(Memory::new()))).unwrap();
    s.sys.rune.desk = Some(Box::leak(Box::new(desk)));
    assert!(s.sys.run_program(1, true));
    // The next one is asked for before the end of this one is known.
    assert!(s.sys.run_program(3, true));
    panics(ring);
    s.sys.poll_rune(100);
    // Time to put another Rune in the place of this one: what waits has not
    // started yet, though the screen shows it already.
    assert_eq!(s.sys.progress(), (3, RunState::Starting));
    assert!(s.sys.rune_is_dead() && Link::join(ring).unwrap().receive(&mut [0; 9]).unwrap().is_none());
    // The device does that only when something starts again.
    s.sys.poll_rune(200);
    assert_eq!(s.sys.progress(), (3, RunState::Starting));
    assert!(!s.sys.rune_is_dead());
    panics(ring);
    s.sys.poll_rune(300);
    assert!(s.sys.rune_is_dead() && s.sys.run_program(1, true));
    assert_eq!(s.sys.progress(), (1, RunState::Starting));
}

/// Without Rune the page must not say that the app brought it down.
#[test]
fn no_rune_is_not_the_fault_of_the_app() {
    let mut s = Stage::new();
    let (desk, ring) = Desk::for_rune(Box::leak(Box::new(Memory::new()))).unwrap();
    s.sys.rune.desk = Some(Box::leak(Box::new(desk)));
    let stopped = |s: &mut Stage, compiled: bool| {
        assert!(s.sys.run_program(1, true));
        if compiled {
            let link = Link::join(ring).unwrap();
            let mut inbox = vec![0; 200_000];
            let run = loop {
                let (kind, len) = link.receive(&mut inbox).unwrap().unwrap();
                if kind == to_rune::RUN {
                    break Run::read(&inbox[..len]).unwrap().run;
                }
            };
            let mut buf = [0; 64];
            let mut w = Writer::new(&mut buf);
            let c = Compiled { run, uses: 0, script: false, wakes: false, took: 1, peak: 1, kept: 1 };
            c.write(&mut w);
            link.send(from_rune::COMPILED, &[w.done().unwrap()]).unwrap();
            s.sys.poll_rune(50);
        }
        s.sys.stage(&mut |session, _, services, _| session.give_up(services, "Rune is not installed"));
        s.open(Id::Stopped, 1);
        let picture = *s.frame();
        s.sys.bury_rune();
        picture
    };
    let (absent, fell) = (stopped(&mut s, false), stopped(&mut s, true));
    assert!(absent != fell);
}

/// Whatever an app from somebody else calls itself, the title bar has a mark.
#[test]
fn the_title_bar_tells_whose_app_it_is() {
    let title = |foreign: bool| {
        let mut s = stage();
        s.sys.rune.receive();
        let id = 7;
        assert!(s.sys.program_by(id).is_some_and(|p| p.foreign));
        if !foreign {
            s.sys.adopt_program(id);
        }
        s.open(Id::RuneApp, id);
        s.settle();
        let f = *s.frame();
        // The rows of the title bar.
        f[..22 * 8].to_vec()
    };
    let (theirs, own) = (title(true), title(false));
    assert!(theirs != own);
}

/// Enter on nothing opens nothing, and the way back leads to the search, not
/// to the start of the book.
#[test]
fn a_search_in_the_reference_is_still_there_after_a_page() {
    let mut s = stage();
    s.open(Id::Reference, 0);
    s.type_text("qqzzxx");
    s.keys(&[Key::Enter, Key::Command('O')]);
    assert_eq!(s.shell.screen(), Id::Reference);
    s.keys(&[Key::Backspace; 6]);
    s.type_text("pick");
    s.keys(&[Key::Down]);
    let found = *s.frame();
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::RefPage);
    s.keys(&[Key::Backspace]);
    s.settle();
    assert_eq!(s.shell.screen(), Id::Reference);
    assert!(*s.frame() == found);
    // Opened anew it begins anew.
    s.home();
    s.open(Id::Reference, 0);
    assert!(*s.frame() != found);
}
