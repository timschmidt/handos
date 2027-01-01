//! What the screen reader says while somebody uses the device.

use hand_apps::bench::Memory;
use hand_apps::fake::rune::Desk;
use hand_apps::scenes::Stage;
use hand_apps::services::{
    Computers as _, Device, Flag, Lock, Messages as _, Pairing, Pref, Programs as _, SecretKind, Settings, Vault as _,
    Wants,
};
use hand_apps::strings::EN;
use hand_apps::{Id, Narrator, Notice, Slot};
use hand_ui::{Key, Panel, Point, Rect, Surface, Switch, Told, WORDS};

struct Listener {
    s: Stage,
    n: Box<Narrator>,
}

impl Listener {
    fn new() -> Self {
        let mut s = Stage::new();
        s.sys.set_pref(Pref::Speech, 1);
        Self { s, n: Box::new(Narrator::new()) }
    }

    /// Draws, lets a moment pass, and listens. A pause is written as " | ".
    fn hear(&mut self) -> String {
        self.draw();
        self.s.now += 200;
        self.n.say(self.s.now, &EN).unwrap_or("").replace('\n', " | ")
    }

    fn draw(&mut self) {
        let mut frame = [0; WORDS];
        let mut panel = Panel(&mut frame);
        self.s.shell.draw(&mut self.s.sys, &mut self.n.listen(&mut panel, self.s.now), self.s.now);
        // Listening changes no pixel.
        assert!(*self.s.frame() == frame);
    }

    fn keys(&mut self, keys: &[Key]) -> String {
        self.s.keys(keys);
        self.s.settle();
        self.hear()
    }

    /// `sym` and the space bar, so often. The next picture answers.
    fn speak(&mut self, times: usize) -> String {
        for _ in 0..times {
            self.s.now += 100;
            self.s.shell.press(&mut self.s.sys, Key::Speak.into(), self.s.now);
        }
        let said = self.hear();
        self.s.now += 1000;
        said
    }

    fn swipe(&mut self, a: (i32, i32), b: (i32, i32)) -> String {
        self.s.swipe(Point::new(a.0, a.1), Point::new(b.0, b.1));
        self.hear()
    }

    fn open(&mut self, id: Id, arg: u32) -> String {
        self.s.open(id, arg);
        self.hear()
    }
}

/// The page of the sounds: see `settings.rs`.
const SOUND: u32 = 2;

#[test]
fn a_page_is_read_and_then_only_what_has_the_focus() {
    let mut l = Listener::new();
    l.s.sys.volume = 60;
    let page = l.open(Id::SettingsPage, SOUND);
    println!("{page}");
    assert!(page.starts_with("Sound | Volume | 60 % | Silent | Off | Alarms"), "{page}");
    assert!(page.contains("60 %") && page.contains("Alarm sound | Bell"), "{page}");
    // Nothing changed.
    assert_eq!(l.hear(), "");
    let down = l.keys(&[Key::Down]);
    assert_eq!(down, "Silent | Off | Alarms still sound");
    // A slider has its name beside it, which is said once.
    assert_eq!(l.keys(&[Key::Up]), "Volume | 60 %");
    assert_eq!(l.keys(&[Key::Right]), "70 %");
    l.keys(&[Key::Down]);
    // Only the switch is said, not its name again.
    assert_eq!(l.keys(&[Key::Enter]), "On");
    assert!(l.s.sys.flag(Flag::Silent));
    assert_eq!(l.keys(&[Key::Enter]), "Off");
}

#[test]
fn a_menu_is_read_and_the_way_back_is_short() {
    let mut l = Listener::new();
    l.open(Id::Notes, 0);
    let first = l.keys(&[Key::Down]);
    let menu = l.keys(&[Key::Menu]);
    println!("{first}\n{menu}");
    assert!(menu.len() > first.len() && !menu.contains(&first), "{menu}");
    assert_eq!(l.keys(&[Key::Backspace]), first);
}

#[test]
fn typing_says_only_what_is_new() {
    let mut l = Listener::new();
    l.open(Id::Notes, 0);
    l.s.keys(&[Key::Command('N')]);
    l.s.settle();
    l.hear();
    if l.s.shell.screen() != Id::NoteEdit {
        l.open(Id::Notes, 0);
        l.keys(&[Key::Enter]);
    }
    assert_eq!(l.s.shell.screen(), Id::NoteEdit);
    l.s.type_text("bread ");
    l.hear();
    l.s.type_text("milk");
    assert_eq!(l.hear(), "milk");
    assert_eq!(l.keys(&[Key::Char('y')]), "y");
    assert_eq!(l.keys(&[Key::Backspace]), "y", "what is gone is said too");
}

#[test]
fn news_come_first_and_once() {
    let mut l = Listener::new();
    l.open(Id::Notes, 0);
    l.s.shell.notify(&mut l.s.sys, Notice::Refused("There is no room"), l.s.now);
    assert_eq!(l.hear(), "There is no room");
    assert_eq!(l.hear(), "");
    let from = "Mara".into();
    l.s.shell.notify(
        &mut l.s.sys,
        Notice::Message { from, text: "Where are you?".into(), chat: 0, stranger: false },
        l.s.now,
    );
    l.s.settle();
    let said = l.hear();
    assert!(said.contains("Mara") && said.contains("Where are you?"), "{said}");
}

#[test]
fn a_password_is_never_said() {
    let mut l = Listener::new();
    l.s.open(Id::Wifi, 0);
    l.s.tap(80, 205);
    assert_eq!(l.s.shell.sheet(), Some(Id::WifiJoin));
    l.hear();
    for b in b"boots" {
        l.s.switch(Switch::Letter(*b));
        let said = l.hear();
        assert!(!said.contains(*b as char) || said.len() > 1, "{said}");
        assert!(!said.contains("boot"), "{said}");
    }
}

/// What nobody but the owner's key may make it say: from `fake/vault.rs`.
fn has_secret(said: &str) -> bool {
    let said = said.replace("capital ", "").replace(" | ", "").replace("space", " ").to_lowercase();
    ["408", "775", "228 4", "330 5", "not-a-real", "aaaa", "k7qm", "2xrb", "a5ge"].iter().any(|s| said.contains(s))
}

fn spelled(s: &str) -> String {
    let one = |c: char| match c {
        ' ' => "space".into(),
        c if c.is_uppercase() => format!("capital {c}"),
        c => c.to_string(),
    };
    s.chars().map(one).collect::<Vec<_>>().join(" | ")
}

#[test]
fn the_vault_says_names_and_that_something_is_hidden() {
    let mut l = Listener::new();
    l.s.sys.vault.open = [true; 3];
    let page = l.open(Id::Vault, 0);
    assert!(page.contains("Forge | me@example.org | hidden") && !has_secret(&page), "{page}");
    let row = l.keys(&[Key::Down]);
    assert_eq!(row, "Mail | me@example.org | hidden");
    // By the key it is said, once.
    assert_eq!(l.speak(1), format!("Mail | me@example.org | {}", spelled("775 825")));
    assert_eq!(l.hear(), "");
    assert_eq!(l.keys(&[Key::Up]), "Forge | me@example.org | hidden");
    for tab in [1, 2] {
        let page = l.open(Id::Vault, tab);
        assert!(!has_secret(&page), "{page}");
        let one = l.keys(&[Key::Enter]);
        assert_eq!(l.s.shell.screen(), Id::Secret);
        assert!(one.contains("hidden") && !has_secret(&one), "{one}");
        let said = l.speak(1);
        assert!(has_secret(&said), "{said}");
        l.s.keys(&[Key::Command('E')]);
        l.s.settle();
        let edit = l.hear();
        assert_eq!(l.s.shell.screen(), Id::SecretEdit);
        assert!(!has_secret(&edit), "{edit}");
    }
}

#[test]
fn a_new_password_is_said_on_request_alone() {
    for name in ["a passphrase", "a recovery code", "a password"] {
        let mut l = Listener::new();
        l.s.sys.vault.open = [true; 3];
        let page = match name {
            "a password" => l.open(Id::Generate, 0),
            "a recovery code" => {
                let pin = l.s.sys.vault.pin;
                hand_apps::services::Vault::make_recovery(&mut l.s.sys, &pin);
                l.open(Id::Recovery, 0)
            }
            _ => {
                l.s.open(Id::LockSetup, 0);
                l.s.keys(&[Key::Down, Key::Enter]);
                l.s.type_text("270924");
                l.keys(&[Key::Enter])
            }
        };
        println!("{name}: {page}");
        assert_eq!(page.matches("hidden").count(), 1, "{name}: {page}");
        assert!(!has_secret(&page), "{page}");
        let said = l.speak(1);
        println!("{said}");
        assert!(said.len() > 20 && !said.contains("hidden"), "{name}: {said}");
    }
}

#[test]
fn a_locked_device_gives_nothing_away() {
    for shown in [1, 0] {
        let mut l = Listener::new();
        l.s.sys.vault.open = [true; 3];
        l.open(Id::Vault, 0);
        l.s.sys.set_pref(Pref::LockNews, shown);
        let lock = l.keys(&[Key::Lock]);
        assert_eq!(l.s.shell.screen(), Id::Lock);
        assert!(!hand_apps::services::Vault::is_open(&l.s.sys, Lock::Device));
        let from = hand_apps::services::Messages::unread_from(&l.s.sys);
        assert_eq!(lock.contains(&*from), shown != 0, "{lock}");
        // A message that comes now is not read out.
        let news = Notice::Message { from: "Mara".into(), text: "Where are you?".into(), chat: 0, stranger: false };
        l.s.shell.notify(&mut l.s.sys, news, l.s.now);
        l.s.settle();
        assert!(!l.hear().contains("Where"));
        let again = l.speak(1);
        assert!(!again.contains("Where") && !has_secret(&again), "{again}");
    }
}

#[test]
fn a_password_can_be_heard_while_it_is_typed_if_one_asks() {
    let mut l = Listener::new();
    l.s.open(Id::Wifi, 0);
    l.s.tap(80, 205);
    l.s.type_text("Boot");
    assert!(!l.hear().contains("oot"));
    let said = l.speak(1);
    assert!(said.ends_with(&spelled("Boot")), "{said}");
    l.s.type_text("s");
    assert_eq!(l.hear(), "", "asked once is not asked for ever");
    // Without a screen reader the key does nothing.
    l.s.sys.set_pref(Pref::Speech, 0);
    assert!(!l.speak(1).contains("capital"));
}

#[test]
fn the_key_says_the_focus_again_and_then_its_letters() {
    let mut l = Listener::new();
    l.open(Id::SettingsPage, SOUND);
    l.keys(&[Key::Down]);
    assert_eq!(l.speak(1), "Silent | Off | Alarms still sound");
    let said = l.speak(2);
    assert!(said.starts_with(&spelled("Silent")), "{said}");
}

#[test]
fn a_locked_device_says_the_time_once() {
    let mut l = Listener::new();
    l.s.home();
    l.hear();
    let lock = l.keys(&[Key::Lock]);
    println!("{lock}");
    assert_eq!(l.s.shell.screen(), Id::Lock);
    assert!(!lock.is_empty());
    let now = l.s.sys.now;
    l.s.sys.now = hand_apps::services::DateTime { minute: now.minute + 1, ..now };
    l.s.shell.notify(&mut l.s.sys, Notice::Minute, l.s.now);
    assert_eq!(l.hear(), "", "a clock is no news");
}

#[test]
fn nobody_is_interrupted_while_things_move() {
    let mut l = Listener::new();
    l.open(Id::Notes, 0);
    l.s.keys(&[Key::Down]);
    l.draw();
    assert_eq!(l.n.due(), Some(l.s.now + 150));
    assert_eq!(l.n.say(l.s.now + 149, &EN), None);
    // It goes on moving, but not for ever.
    let first = l.s.now;
    for _ in 0..5 {
        l.s.now += 100;
        l.draw();
        assert_eq!(l.n.say(l.s.now, &EN), None);
    }
    l.s.now += 100;
    l.draw();
    assert_eq!(l.n.due(), Some(first + 600));
    assert!(l.n.say(l.s.now, &EN).is_some());
    assert_eq!(l.n.due(), None);
}

#[test]
fn after_forgetting_everything_is_new() {
    let mut l = Listener::new();
    let page = l.open(Id::SettingsPage, SOUND);
    l.n.forget();
    assert_eq!(l.hear(), page);
}

/// Every scene of the packet, and far more than there is room for.
#[test]
fn it_survives_whatever_is_drawn() {
    for name in hand_apps::scenes::SCENES.map(|s| s.0) {
        let mut l = Listener::new();
        l.hear();
        assert!(l.s.play(name));
        let said = l.hear();
        assert!(said.len() <= 3 * 1536);
        assert!(!has_secret(&said), "{name}: {said}");
        println!("{name}: {said}");
    }
    let mut n = Box::new(Narrator::new());
    let mut frame = [0; WORDS];
    let mut panel = Panel(&mut frame);
    let mut heard = n.listen(&mut panel, 0);
    let at = hand_ui::Rect::new(-7, 319, 100_000, 9);
    for i in 0..4000u32 {
        heard.tell(Told::Text { at, text: "ä€𝄞 and more", goes_on: i % 3 == 0 });
        heard.tell(Told::Level { at, percent: 255 });
        if i % 500 == 0 {
            heard.tell(Told::Layer(u64::from(i)));
            heard.tell(Told::Field(at));
            heard.tell(Told::News);
        }
    }
    _ = n.say(1000, &EN);
}

/// A card that comes or goes is shown, and said to whoever does not see it.
#[test]
fn a_card_that_comes_or_goes_is_told() {
    let mut l = Listener::new();
    for (slot, words) in [
        (Slot::Gone, "Card removed"),
        (Slot::Ready, "Card ready"),
        (Slot::Locked, "read only"),
        (Slot::Unreadable, "cannot be read"),
        (Slot::Stuck, "Take it out"),
    ] {
        l.s.home();
        l.hear();
        l.s.shell.notify(&mut l.s.sys, Notice::Card(slot), l.s.now);
        let said = l.hear();
        assert!(said.contains(words), "{slot:?}: {said}");
    }
}

/// Whoever hears the code could pair as well. The question of a computer is
/// read out with what it is about.
#[test]
fn a_code_for_pairing_is_not_said() {
    let mut l = Listener::new();
    l.s.sys.vault.open = [true; 3];
    let page = l.open(Id::Pair, 0);
    let Pairing::Code(code) = l.s.sys.pairing() else { panic!("no code") };
    let (a, b) = code.split_at(3);
    assert!(page.contains("type this code") && !page.contains(a) && !page.contains(b), "{page}");
    assert!(page.contains("hidden"), "{page}");
    assert_eq!(l.speak(1), spelled(&code), "but its owner may ask");
    l.s.home();
    l.hear();
    l.s.sys.sync.ask(Wants::ToSync);
    l.s.shell.notify(&mut l.s.sys, Notice::Changed, l.s.now);
    let asks = l.hear();
    assert!(asks.contains("workbench") && asks.contains("Private entries too"), "{asks}");
}

/// The name of an entry that is deleted, and a letter of a secret, are for the
/// eye only. Whoever listens still hears what is asked and what is wrong.
#[test]
fn news_of_the_vault_name_nothing() {
    let mut l = Listener::new();
    l.s.sys.vault.open = [true; 3];
    let entry = l.s.sys.secret(1, 0).unwrap();
    l.open(Id::Vault, 0);
    l.s.open(Id::Secret, entry.id);
    l.hear();
    let asks = l.keys(&[Key::Command('T')]);
    assert!(asks.contains("Delete entry") && asks.contains("Undo is possible"), "{asks}");
    assert!(!asks.contains(entry.title.as_str()), "{asks}");
    let gone = l.keys(&[Key::Right, Key::Enter]);
    assert!(gone.starts_with("Entry deleted"), "{gone}");

    // A new code whose secret has a letter that none can have.
    l.open(Id::SecretEdit, 1 << 31 | SecretKind::Code as u32);
    l.s.keys(&"Depot".chars().map(Key::Char).collect::<Vec<_>>());
    l.s.keys(&[Key::Down, Key::Down]);
    l.hear();
    let typed = l.keys(&"JBSW1".chars().map(Key::Char).collect::<Vec<_>>());
    assert!(!typed.contains("JBSW"), "{typed}");
    let wrong = l.keys(&[Key::Enter]);
    assert!(wrong.contains("One of its letters") && !wrong.contains("“"), "{wrong}");
}

/// The time of a version of today stood there twice.
#[test]
fn a_version_says_its_time_once() {
    let mut l = Listener::new();
    let mut seen = 0;
    for i in 0..l.s.sys.programs() {
        let id = l.s.sys.program(i).unwrap().id;
        let heard = l.open(Id::Versions, id);
        println!("{heard}");
        for part in heard.split(" | ") {
            let times = part.split(' ').filter(|w| w.len() == 5 && w.as_bytes()[2] == b':').count();
            assert!(times <= 1, "{part}");
            seen += times;
        }
    }
    assert!(seen > 0);
}

/// Whoever leaves before the end of the recovery code was typed hears that
/// the new PIN does not count.
#[test]
fn a_lock_that_was_not_finished_says_so() {
    for made in [false, true] {
        let mut l = Listener::new();
        l.s.open(Id::LockSetup, 0);
        l.s.keys(&[Key::Enter]);
        for pin in ["270924", "2222", "2222"] {
            l.s.type_text(pin);
            l.s.keys(&[Key::Enter]);
        }
        if made {
            l.s.keys(&[Key::Enter]);
        }
        let said = l.keys(&[Key::Leave]);
        assert!(said.contains(EN.lock_as_before), "{made}: {said}");
    }
}

/// The way out for whoever forgot the PIN is a button, and names its key.
#[test]
fn the_recovery_code_is_offered_by_a_button() {
    for touch in [false, true] {
        let mut l = Listener::new();
        l.s.sys.make_recovery("270924");
        l.s.sys.end_check();
        assert!(l.s.sys.confirm_recovery());
        l.s.open(Id::Pin, 1);
        l.s.type_text("1111");
        l.s.keys(&[Key::Enter]);
        l.s.settle();
        l.hear();
        if touch {
            l.s.tap(157, 302);
        } else {
            // From Unlock to the button beside it.
            let said = l.keys(&[Key::Right]);
            assert!(said.contains(EN.recovery_key), "{said}");
            l.s.keys(&[Key::Enter]);
        }
        assert_eq!(l.s.shell.screen(), Id::Recover, "{touch}");
    }
}

fn desk() -> Option<&'static mut Desk> {
    Desk::new(Box::leak(Box::new(Memory::new()))).map(|d| Box::leak(Box::new(d)))
}

/// Hears where the focus is, and where something is said.
#[derive(Default)]
struct Places {
    /// Of the uppermost layer that keys act on.
    focus: Option<Rect>,
    said: Vec<Rect>,
    typing: bool,
    is_news: bool,
    /// Buttons with neither a word nor a name.
    nameless: Vec<Rect>,
}

impl Surface for Places {
    fn size(&self) -> (i32, i32) {
        (240, 320)
    }
    fn write(&mut self, _: i32, _: i32, _: u32, _: u32) {}
    fn read(&self, _: i32, _: i32) -> u32 {
        0
    }
    fn tell(&mut self, what: Told<'_>) {
        match what {
            Told::Layer(_) => *self = Self::default(),
            Told::News => self.is_news = true,
            _ if self.is_news => {}
            Told::Focus(at) => (self.focus, self.typing) = (Some(at), false),
            Told::Field(at) => (self.focus, self.typing) = (Some(at), true),
            Told::Text { at, text: "", .. } => self.nameless.push(at),
            Told::Text { text, .. } if text.trim().is_empty() => {}
            Told::Text { at, .. }
            | Told::Line { at, .. }
            | Told::Hidden { at, .. }
            | Told::Switch { at, .. }
            | Told::Level { at, .. } => self.said.push(at),
            Told::Speak { .. } | Told::View { .. } => {}
        }
    }
}

/// A button with only a picture has a name, and so has whatever else the focus
/// can stand on. A text that is typed may be empty.
#[test]
fn nothing_with_the_focus_is_without_a_name() {
    let (mut silent, mut stops) = (std::collections::BTreeSet::new(), 0);
    // Pages with such a button that are in no scene.
    let more = [("a new password", Id::Generate, 0), ("an entry", Id::SecretEdit, 0), ("a host", Id::HostEdit, 1)];
    let scenes = hand_apps::scenes::SCENES.iter().map(|s| (s.0, None));
    for (name, page) in scenes.chain(more.map(|m| (m.0, Some((m.1, m.2))))) {
        for way in [Key::Down, Key::Right] {
            let mut s = Stage::new();
            s.sys.rune.desk = desk();
            if let Some((id, arg)) = page {
                s.sys.vault.open = [true; 3];
                s.open(id, arg);
            } else {
                assert!(s.play(name));
            }
            let mut last = None;
            for _ in 0..20 {
                let mut p = Places::default();
                s.shell.draw(&mut s.sys, &mut p, s.now);
                if let Some(at) = p.focus.filter(|at| !p.typing && last != Some(*at)) {
                    stops += 1;
                    if !p.said.iter().any(|q| at.contains(q.centre())) {
                        silent.insert(format!("{name}: {:?} {at:?}", s.shell.screen()));
                    }
                }
                silent.extend(p.nameless.iter().map(|at| format!("{name}: {:?} {at:?}", s.shell.screen())));
                last = p.focus;
                s.keys(&[way]);
                s.now += 300;
                s.shell.tick(&mut s.sys, s.now);
            }
        }
    }
    assert!(silent.is_empty(), "{silent:#?}");
    assert!(stops > 500, "{stops}");
}

#[test]
fn buttons_with_a_picture_are_said_by_name() {
    let mut l = Listener::new();
    l.s.sys.media.play();
    l.open(Id::Music, 0);
    assert_eq!(l.speak(1), "Pause");
    assert_eq!(l.keys(&[Key::Right]), "Next");
    assert_eq!(l.keys(&[Key::Left, Key::Left]), "Previous");
}

/// Of a program, the line with the caret is said, not the others; and of what
/// is typed only that.
#[test]
fn a_program_is_said_line_by_line() {
    let mut l = Listener::new();
    l.s.sys.rune.desk = desk();
    let page = l.open(Id::Code, 3);
    println!("{page}");
    let mut buf = String::new();
    l.s.sys.workshop(&mut |w| {
        w.ed.clear();
        w.ed.load("fn one() {\n    let two = 2;\n\n}\n").unwrap();
        w.opened();
    });
    l.hear();
    assert_eq!(l.keys(&[Key::Down]), "let two = 2;");
    assert_eq!(l.keys(&[Key::Down]), "empty line");
    assert_eq!(l.speak(1), "empty line");
    assert_eq!(l.keys(&[Key::Up]), "let two = 2;");
    assert_eq!(l.speak(1), "    let two = 2;");
    assert!(l.speak(2).ends_with("t | w | o | space | = | space | 2 | ;"));
    l.keys(&[Key::Down]);
    assert_eq!(l.keys(&[Key::Char('9')]), "9");
    assert_eq!(l.keys(&[Key::Char('8')]), "8");
    assert_eq!(l.keys(&[Key::Backspace]), "8");
    // The same place on the screen, but another line.
    l.s.sys.workshop(&mut |w| buf = w.ed.text().parts(0..999).concat());
    assert!(buf.contains("2;\n9\n}"), "{buf}");
    let long: String = (0..60).map(|i| format!("let a{i} = {i};\n")).collect();
    l.s.sys.workshop(&mut |w| {
        w.ed.clear();
        w.ed.load(&long).unwrap();
        w.opened();
    });
    l.keys(&[Key::Down; 40]);
    assert_eq!(l.keys(&[Key::Down]), "let a41 = 41;");
}

const UP: [(i32, i32); 2] = [(100, 230), (100, 90)];
const DOWN: [(i32, i32); 2] = [(100, 90), (100, 230)];

/// Who moves a list with a finger hears where it is now, not every row.
#[test]
fn a_finger_hears_what_it_brings_into_sight() {
    let mut l = Listener::new();
    l.open(Id::Launcher, 0);
    assert_eq!(l.swipe(UP[0], UP[1]), "Messages to Habits | end");
    // It was the end already, and nothing has changed since.
    assert_eq!(l.swipe(UP[0], UP[1]), "");
    assert_eq!(l.hear(), "");
    assert_eq!(l.swipe(DOWN[0], DOWN[1]), "Calendar to Settings | top");
    // To the next kind of apps, and with the keys as ever: only the focus.
    let apps = l.swipe((200, 150), (60, 150));
    assert!(apps.contains(" to ") && !apps.contains("Calendar to Settings"), "{apps}");
    assert!(!l.keys(&[Key::Down]).contains(" to "));
    for (id, list, end, top) in [
        (Id::Settings, 0, "Security to About | end", "Radios to Storage | top"),
        (Id::Contacts, 0, "Costa, Marina to Young, Leo | end", "Amsel, Jonas to Tanaka, Yui | top"),
        (Id::Pictures, 0, "boat.jpg to lamp.png | end", "ridge.jpg to tide.png | top"),
    ] {
        l.open(id, list);
        assert_eq!(l.swipe(UP[0], UP[1]), end);
        assert_eq!(l.swipe(DOWN[0], DOWN[1]), top);
    }
}

/// Of a text it is what was not there before, to read on.
#[test]
fn a_finger_reads_on_in_a_text() {
    let mut l = Listener::new();
    let first = l.open(Id::Licence, 0);
    let second = l.swipe(UP[0], UP[1]);
    assert!(second.len() > 200 && !second.contains("Page 2"), "{second}");
    assert!(second.split(" | ").all(|line| !first.contains(line)), "{second}");
    let back = l.swipe(DOWN[0], DOWN[1]);
    assert!(back.starts_with("MIT License") && back.ends_with(" | top"), "{back}");

    l.open(Id::Conversation, 1);
    for i in 0..12 {
        l.s.type_text(&format!("number {i}"));
        l.s.sys.send(1);
    }
    l.hear();
    let older = l.swipe(DOWN[0], DOWN[1]);
    assert!(older.contains("number 4") && !older.contains("number 11"), "{older}");
    let newer = l.swipe(UP[0], UP[1]);
    assert!(newer.contains("number 11") && newer.ends_with(" | end"), "{newer}");
    // What arrives meanwhile moves the others, but nobody moved them.
    l.s.type_text("one more");
    l.s.sys.send(1);
    let sent = l.hear();
    assert!(!sent.contains("number"), "{sent}");
}
