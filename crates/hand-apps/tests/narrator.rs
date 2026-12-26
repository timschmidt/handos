//! What the screen reader says while somebody uses the device.

use hand_apps::scenes::Stage;
use hand_apps::services::{Computers as _, Device, Flag, Pairing, Programs as _, SecretKind, Vault as _};
use hand_apps::strings::EN;
use hand_apps::{Id, Narrator, Notice};
use hand_ui::{Key, Panel, Surface, Switch, Told, WORDS};

struct Listener {
    s: Stage,
    n: Box<Narrator>,
}

impl Listener {
    fn new() -> Self {
        Self { s: Stage::new(), n: Box::new(Narrator::new()) }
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
    l.s.shell.notify(&mut l.s.sys, Notice::Message { from, text: "Where are you?".into(), chat: 0 }, l.s.now);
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
    l.s.home();
    l.hear();
    l.s.sys.sync.ask(false, None);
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
