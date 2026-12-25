//! The packet's screens as states of a running shell.
//!
//! Each scene is reached the way its owner would reach it, by keys and
//! touches, so drawing one also tests the way there. Used by the golden
//! tests, by `hand-sim --screen`, and to show screens on the panel. A
//! [`Stage`] drives real services in the same way.

use crate::fake::Fake;
use crate::screen::Notice;
use crate::services::{Delivery, Maps, System, Trip};
use crate::{Id, Shell};
use hand_ui::{Key, Panel, Point, Switch, WORDS};

/// A shell, its system and a clock that the scene advances.
pub struct Stage<S = Fake> {
    pub shell: Shell,
    pub sys: S,
    pub now: u64,
    frame: [u32; WORDS],
}

/// The event of the packet's editing screens.
const LUNCH: u32 = 9;

type Scene = fn(&mut Stage);

/// Every scene, by the name of its picture in `design/screens`.
pub static SCENES: [(&str, Scene); 84] = [
    ("01-boot", |_| {}),
    ("02-launcher", |s| {
        s.home();
        s.keys(&[Key::Right, Key::Right, Key::Right, Key::Down]);
    }),
    ("03-lock", |s| {
        s.home();
        s.keys(&[Key::Lock]);
    }),
    ("04-quick-panel", |s| {
        s.home();
        s.swipe(Point::new(100, 10), Point::new(100, 150));
    }),
    ("05-menu", |s| {
        s.open(Id::NoteEdit, 0);
        s.keys(&[Key::Menu, Key::Down, Key::Down, Key::Down, Key::Down]);
    }),
    ("06-dialog", |s| {
        s.open(Id::Notes, 0);
        s.keys(&[Key::Command('T')]);
    }),
    ("07-find", |s| {
        s.open(Id::Find, 0);
        s.type_text("ridge");
    }),
    ("08-symbols", |s| {
        s.terminal();
        s.switch(Switch::Sym);
        s.switch(Switch::Sym);
        s.keys(&[Key::Right; 9]);
    }),
    ("09-settings", |s| {
        s.open(Id::Settings, 0);
    }),
    ("10-radios", |s| {
        s.home();
        s.open(Id::Settings, 0);
        s.tap(100, 40);
    }),
    ("11-setup", |s| {
        s.open(Id::Setup, 2);
        s.keys(&[Key::Enter]);
    }),
    ("11b-setup-name", |s| s.open(Id::Setup, 3)),
    ("12-battery", |s| {
        s.open(Id::Settings, 0);
        s.tap(100, 170);
    }),
    ("13-usb", |s| {
        s.home();
        s.touch_mode();
        s.sys.battery.charging = true;
        s.shell.notify(&mut s.sys, Notice::UsbConnected, s.now);
    }),
    ("14-crash", |s| {
        s.home();
        s.sys.fail();
        s.shell.notify(&mut s.sys, Notice::Crashed, s.now);
    }),
    ("15-night", |s| {
        s.sys.flags[0] = true;
        s.open(Id::Settings, 0);
    }),
    ("16-notification", |s| {
        s.open(Id::Calendar, 0);
        let (from, text) = ("Ridge group".into(), "Sam: at the hut, 2 °C and clear".into());
        s.shell.notify(&mut s.sys, Notice::Message { from, text, chat: 0 }, s.now);
    }),
    ("17-wifi", |s| {
        s.open(Id::Wifi, 0);
        s.tap(80, 205);
        s.type_text("cold-boots-7");
    }),
    ("18-alarm", |s| {
        s.home();
        // Two days later.
        (s.sys.now, s.sys.battery.percent) = (s.sys.alarm, 45);
        s.shell.notify(&mut s.sys, Notice::Alarm, s.now);
    }),
    ("19-no-card", |s| {
        s.sys.card = false;
        s.open(Id::Maps, 0);
    }),
    ("20-calendar-day", |s| {
        s.open(Id::Calendar, 0);
    }),
    ("21-calendar-month", |s| {
        s.open(Id::Calendar, 0);
        s.pick(1);
    }),
    ("22-event-edit", |s| s.open(Id::EventEdit, LUNCH)),
    ("22b-pick-day", |s| {
        s.open(Id::EventEdit, LUNCH);
        s.tap(100, 76);
        s.keys(&[Key::Left, Key::Right]);
    }),
    ("22c-pick-time", |s| {
        s.open(Id::EventEdit, LUNCH);
        s.tap(100, 104);
        s.keys(&[Key::Right]);
    }),
    ("23-contacts", |s| {
        s.open(Id::Contacts, 0);
        s.keys(&[Key::Down; 4]);
        // The caret has stopped blinking.
        s.now += 6000;
    }),
    ("24-contact", |s| s.open(Id::ContactCard, 4)),
    ("24b-contact-edit", |s| s.open(Id::ContactEdit, 4)),
    ("25-tasks", |s| {
        s.open(Id::Tasks, 0);
        s.keys(&[Key::Down]);
    }),
    ("25b-task-edit", |s| {
        s.open(Id::Tasks, 0);
        s.keys(&[Key::Down, Key::Enter]);
    }),
    ("28-agenda", |s| {
        s.open(Id::Calendar, 0);
        s.pick(2);
    }),
    ("26-notes", |s| {
        s.open(Id::Notes, 0);
    }),
    ("27-note-edit", |s| {
        s.open(Id::NoteEdit, 0);
    }),
    ("30-messages", |s| {
        s.sys.modem = true;
        s.open(Id::Messages, 0);
    }),
    ("31-conversation", |s| {
        let at = s.sys.now.moment();
        s.sys.comms.say(1, "Yes, the long one", at, Delivery::Relayed("Ridge Repeater".into()));
        s.open(Id::Conversation, 1);
        s.type_text("Back before dark?");
    }),
    ("32-nodes", |s| {
        s.open(Id::Nodes, 0);
        s.keys(&[Key::Down]);
    }),
    ("32b-channels", |s| {
        s.touch_mode();
        s.open(Id::Nodes, 2);
    }),
    ("33-phone", |s| {
        s.sys.modem = true;
        s.open(Id::Phone, 0);
        s.type_text("+44 555 0163");
    }),
    ("33b-recent", |s| {
        s.sys.modem = true;
        s.touch_mode();
        s.open(Id::Phone, 1);
    }),
    ("34-call", |s| {
        s.sys.modem = true;
        s.sys.comms.talk();
        s.open(Id::InCall, 0);
    }),
    ("35-channel", |s| s.open(Id::Channel, 1)),
    ("40-map", |s| {
        s.sys.gps = true;
        s.open(Id::Maps, 0);
    }),
    ("41-map-download", |s| {
        s.sys.set_map_place(s.sys.map_place().0, 10);
        s.touch_mode();
        s.open(Id::MapSave, 0);
    }),
    ("42-gps", |s| {
        s.sys.gps = true;
        s.open(Id::Gps, 0);
    }),
    ("43-track", |s| {
        s.sys.gps = true;
        s.sys.nav.trip = Some(Trip { paused: false, seconds: 3130, metres: 3420, climb: 148 });
        s.open(Id::Track, 0);
    }),
    ("44-map-areas", |s| s.open(Id::MapAreas, 0)),
    ("50-terminal", Stage::terminal),
    ("51-terminal-wide", |s| {
        s.terminal();
        s.keys(&[Key::Command('W')]);
    }),
    ("52-ssh-hosts", |s| s.open(Id::Hosts, 0)),
    ("53-host-key", |s| {
        s.open(Id::Hosts, 0);
        s.keys(&[Key::Down, Key::Down, Key::Down, Key::Enter]);
    }),
    ("60-calculator", |s| {
        s.open(Id::Calculator, 0);
        s.type_text("299792458/868E3=ANS/4=ANS*0.97=");
    }),
    ("61-clock", |s| {
        s.touch_mode();
        s.open(Id::Clock, 0);
    }),
    ("61b-alarms", |s| {
        s.touch_mode();
        s.open(Id::Clock, 1);
    }),
    ("61c-timer", |s| {
        s.touch_mode();
        s.open(Id::Clock, 2);
    }),
    ("61d-watch", |s| {
        s.touch_mode();
        s.open(Id::Clock, 3);
    }),
    ("62-files", |s| {
        s.open(Id::Files, 0);
        s.keys(&[Key::Down, Key::Down]);
    }),
    ("63-vault", |s| s.vault(0)),
    ("63b-logins", |s| s.vault(1)),
    ("63c-keys", |s| s.vault(2)),
    ("65-sensors", |s| {
        s.touch_mode();
        s.open(Id::Sensors, 0);
    }),
    ("70-music", |s| {
        s.touch_mode();
        s.sys.media.play();
        s.open(Id::Music, 0);
    }),
    ("70b-library", |s| s.open(Id::Library, 0)),
    ("70c-queue", |s| {
        s.sys.media.play();
        s.open(Id::Queue, 0);
    }),
    ("71-recorder", |s| {
        s.sys.media.record();
        s.open(Id::Recorder, 0);
    }),
    ("71b-recordings", |s| s.open(Id::Recorder, 0)),
    ("72-reader", |s| s.open(Id::Page, 0)),
    ("72b-books", |s| s.open(Id::Books, 0)),
    ("73-pictures", |s| s.open(Id::Picture, 0)),
    ("73b-pictures", |s| s.open(Id::Pictures, 0)),
    ("80-switcher", |s| {
        for (id, arg) in [
            (Id::Terminal, 0),
            (Id::Files, 0),
            (Id::Radios, 0),
            (Id::Page, 0),
            (Id::NoteEdit, 0),
            (Id::Conversation, 1),
            (Id::Calendar, 0),
        ] {
            s.open(id, arg);
        }
        s.hold(30, 10);
        s.keys(&[Key::Down, Key::Up]);
    }),
    ("81-pin", |s| {
        s.open(Id::Pin, 1);
        s.type_text("1111");
        s.keys(&[Key::Enter]);
        s.type_text("270");
    }),
    ("81b-pin-wait", |s| {
        s.open(Id::Pin, 1);
        for _ in 0..6 {
            s.type_text("1111");
            s.keys(&[Key::Enter]);
            let wait = s.sys.vault.tries.wait;
            s.sys.pass(if wait == 300 { 480 } else { wait * 10 });
        }
    }),
    ("82-power-menu", |s| {
        s.home();
        s.touch_mode();
        s.keys(&[Key::PowerMenu]);
    }),
    ("83-text-menu", |s| {
        s.open(Id::NoteEdit, 0);
        s.hold(44, 207);
    }),
    ("84-display", |s| s.settings(1)),
    ("85-sound", |s| s.settings(2)),
    ("86-keys", |s| s.settings(3)),
    ("87-security", |s| s.settings(5)),
    ("88-storage", |s| s.settings(6)),
    ("89-time", |s| s.settings(7)),
    ("90-language", |s| s.settings(8)),
    ("91-access", |s| s.settings(9)),
    ("92-updates", |s| s.settings(10)),
    ("93-about", |s| s.settings(11)),
];

impl Stage {
    #[must_use]
    pub fn new() -> Self {
        Self::with(Fake::new())
    }

    /// Plays the scene `name`; false if there is none.
    pub fn play(&mut self, name: &str) -> bool {
        let Some((_, scene)) = SCENES.iter().find(|s| s.0 == name) else { return false };
        scene(self);
        self.settle();
        true
    }

    /// Takes entry `i` of the choice at the right of the command bar, which
    /// stands on its first one.
    fn pick(&mut self, i: usize) {
        self.tap(205, 303);
        self.keys(&[Key::Down; 3][..i]);
        self.keys(&[Key::Enter]);
        self.settle();
    }

    fn vault(&mut self, tab: u32) {
        self.sys.vault.open = [true; 3];
        if tab == 0 {
            self.touch_mode();
        }
        self.open(Id::Vault, tab);
    }

    fn settings(&mut self, page: u32) {
        self.sys.vault.open = [true; 3];
        self.touch_mode();
        self.open(Id::SettingsPage, page);
    }

    /// A touch that does nothing but show that touch is in use.
    fn touch_mode(&mut self) {
        self.swipe(Point::new(100, 200), Point::new(106, 209));
    }

    fn terminal(&mut self) {
        self.open(Id::Terminal, 0);
    }
}

impl<S: System> Stage<S> {
    #[must_use]
    pub fn with(mut sys: S) -> Self {
        let shell = Shell::new(&mut sys, 0);
        let mut s = Self { shell, sys, now: 0, frame: [0; WORDS] };
        s.settle();
        s
    }

    /// Draws the present state.
    pub fn frame(&mut self) -> &[u32; WORDS] {
        self.shell.draw(&mut self.sys, &mut Panel(&mut self.frame), self.now);
        &self.frame
    }

    /// Lets every movement end.
    pub fn settle(&mut self) {
        for _ in 0..6 {
            self.now += 40;
            self.shell.tick(&mut self.sys, self.now);
            self.frame();
        }
    }

    pub fn home(&mut self) {
        self.shell.notify(&mut self.sys, Notice::Started, self.now);
        self.settle();
    }

    /// Opens a screen as if from the launcher.
    pub fn open(&mut self, id: Id, arg: u32) {
        self.home();
        self.shell.go(&mut self.sys, id, arg, self.now);
        self.settle();
    }

    /// Presses keys, after the keyboard's own rules.
    pub fn keys(&mut self, keys: &[Key]) {
        for k in keys {
            self.now += 50;
            self.shell.press(&mut self.sys, (*k).into(), self.now);
            self.frame();
        }
    }

    pub fn type_text(&mut self, s: &str) {
        for c in s.chars() {
            self.keys(&[Key::Char(c)]);
        }
    }

    /// Taps a key switch.
    pub fn switch(&mut self, k: Switch) {
        for down in [true, false] {
            self.now += 40;
            self.shell.switch(&mut self.sys, k, down, self.now);
            self.frame();
        }
    }

    /// Moves a finger from `a` to `b` in a tenth of a second.
    pub fn swipe(&mut self, a: Point, b: Point) {
        for i in 0..=8 {
            let at = Point::new(a.x + (b.x - a.x) * i / 8, a.y + (b.y - a.y) * i / 8);
            self.now += 12;
            self.shell.touch(&mut self.sys, &[at], self.now);
            self.frame();
        }
        self.now += 12;
        self.shell.touch(&mut self.sys, &[], self.now);
        self.settle();
    }

    pub fn tap(&mut self, x: i32, y: i32) {
        for fingers in [&[Point::new(x, y)][..], &[]] {
            self.now += 40;
            self.shell.touch(&mut self.sys, fingers, self.now);
            self.frame();
        }
        self.settle();
    }

    /// Holds a finger still, then lifts it.
    pub fn hold(&mut self, x: i32, y: i32) {
        for _ in 0..20 {
            self.now += 40;
            self.shell.touch(&mut self.sys, &[Point::new(x, y)], self.now);
            self.shell.tick(&mut self.sys, self.now);
            self.frame();
        }
        self.now += 40;
        self.shell.touch(&mut self.sys, &[], self.now);
        self.settle();
    }
}

impl Default for Stage {
    fn default() -> Self {
        Self::new()
    }
}
